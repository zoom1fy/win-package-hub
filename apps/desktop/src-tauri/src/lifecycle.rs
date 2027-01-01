//! Window lifecycle: system tray icon and menu, close-to-tray, exit confirmation,
//! single-instance activation and the main-window visibility helpers shared by them.
//!
//! # Behaviour
//!
//! * **Single instance** — `tauri-plugin-single-instance` forwards a second launch to the
//!   running process, which then shows, restores and focuses the `main` window (also when it is
//!   hidden in the tray); the second process exits immediately ([`on_second_instance`]).
//! * **Tray** — a tray icon (`main-tray`) with the menu items «Открыть win-package-hub» and «Выход».
//!   A single left click toggles the main window (visible → hide to tray, hidden → show and
//!   focus); a double click always shows and focuses it. If the tray cannot be created the
//!   application keeps working in window-only mode: close-to-tray is ignored and the window is
//!   never hidden without a tray icon to restore it.
//! * **Close-to-tray** — with `settings.ui.close_to_tray == true` (the default) and a tray icon
//!   present, closing the main window hides it and the application keeps running: the runtime,
//!   jobs, logs and notifications stay alive and no shutdown happens. With
//!   `close_to_tray == false` the window closes normally; if active jobs exist, the close is
//!   prevented and a native dialog asks whether to stop them and exit.
//! * **Exit** — «Выход» in the tray menu exits immediately when no jobs are active and asks for
//!   confirmation otherwise. A confirmed exit marks [`DesktopState::mark_exiting`] and calls
//!   `AppHandle::exit(0)`, so `RunEvent::Exit` runs the usual graceful shutdown (active jobs
//!   become `Interrupted(AppExit)`, logs are flushed).
//!
//! All decisions are pure functions ([`close_decision`], [`exit_request_decision`],
//! [`TrayClickGate`]) covered by unit tests; the Tauri glue is deliberately thin.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Window, WindowEvent};

use crate::commands::{show_main_window, MAIN_WINDOW_LABEL};
use crate::state::DesktopState;

/// Id of the tray icon (`AppHandle::tray_by_id`).
pub const TRAY_ID: &str = "main-tray";
/// Menu id of the tray item «Открыть win-package-hub».
pub const TRAY_MENU_OPEN: &str = "open";
/// Menu id of the tray item «Выход».
pub const TRAY_MENU_EXIT: &str = "exit";
/// Tooltip of the tray icon.
pub const TRAY_TOOLTIP: &str = "win-package-hub";
/// Delay before a single left click on the tray icon toggles the window.
///
/// Windows reports a double click as `Click(Up)`, `DoubleClick`, `Click(Up)`. Waiting briefly
/// lets [`TrayClickGate`] cancel the pending single-click toggle when the double click arrives,
/// so a double click only shows the window instead of toggling it twice.
pub const TRAY_SINGLE_CLICK_DELAY: Duration = Duration::from_millis(250);
/// Title of the native exit confirmation dialog.
pub const EXIT_CONFIRM_TITLE: &str = "Выход из win-package-hub";
/// Message of the native exit confirmation dialog.
pub const EXIT_CONFIRM_MESSAGE: &str = "Есть активные операции. Остановить их и выйти?";

// ---------------------------------------------------------------------------------------------
// Pure decisions
// ---------------------------------------------------------------------------------------------

/// What to do when the `main` window receives `CloseRequested`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseDecision {
    /// Hide the window to the tray and keep the application running (`prevent_close` + `hide`).
    HideToTray,
    /// Let the window close; as it is the last window the event loop exits and `RunEvent::Exit`
    /// performs the graceful shutdown.
    AllowClose,
    /// Prevent the close and ask the user to confirm exiting (active jobs are running).
    ConfirmExit,
}

/// Pure close-to-tray decision for a `CloseRequested` on the `main` window.
///
/// * `exiting` — an exit was already requested/confirmed: let the window close.
/// * `close_to_tray` — `settings.ui.close_to_tray`.
/// * `tray_available` — the tray icon exists; without it hiding the window would leave no way
///   to restore it, so close-to-tray falls back to the normal close behaviour.
/// * `active_jobs` — number of active jobs (`AppService::list_jobs().len()`) at the moment of
///   the request.
pub fn close_decision(
    exiting: bool,
    close_to_tray: bool,
    tray_available: bool,
    active_jobs: usize,
) -> CloseDecision {
    if exiting {
        CloseDecision::AllowClose
    } else if close_to_tray && tray_available {
        CloseDecision::HideToTray
    } else if active_jobs == 0 {
        CloseDecision::AllowClose
    } else {
        CloseDecision::ConfirmExit
    }
}

/// What to do with an explicit exit request (tray «Выход», or a close request that was turned
/// into [`CloseDecision::ConfirmExit`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitRequestDecision {
    /// Exit immediately via `AppHandle::exit(0)`.
    ExitNow,
    /// Show the native confirmation dialog (active jobs are running).
    ConfirmExit,
    /// Ignore the request: the application is already exiting or a dialog is already open.
    Ignore,
}

/// Pure exit-request decision.
///
/// * `exiting` / `dialog_open` — a request is already being handled: ignore duplicates.
/// * `active_jobs == 0` — exit immediately; otherwise ask for confirmation.
pub fn exit_request_decision(
    exiting: bool,
    dialog_open: bool,
    active_jobs: usize,
) -> ExitRequestDecision {
    if exiting || dialog_open {
        ExitRequestDecision::Ignore
    } else if active_jobs == 0 {
        ExitRequestDecision::ExitNow
    } else {
        ExitRequestDecision::ConfirmExit
    }
}

/// Action produced by [`TrayClickGate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayClickAction {
    /// Nothing to do for this raw event.
    None,
    /// Schedule the window toggle for `generation` after [`TRAY_SINGLE_CLICK_DELAY`]; the toggle
    /// must be dropped if [`TrayClickGate::is_current`] returns `false` by then (a double click
    /// or another click superseded it).
    ScheduleToggle(u64),
    /// A double click: cancel any pending toggle and show/focus the window right away.
    ShowNow,
}

/// Pure state machine that turns the raw left-button events of the tray icon into window
/// actions.
///
/// Windows reports a double click as `Click(Down)`, `Click(Up)`, `DoubleClick`, `Click(Up)`.
/// Toggling on the first `Click(Up)` would hide the window right before the double click shows
/// it, and the trailing `Click(Up)` would toggle it again. The gate therefore hands out a
/// generation token for every single-click toggle; a double click bumps the generation
/// (invalidating the pending toggle) and remembers to swallow the trailing `Click(Up)`.
#[derive(Debug, Default)]
pub struct TrayClickGate {
    generation: AtomicU64,
    suppress_next_up: AtomicBool,
}

impl TrayClickGate {
    /// Left button pressed. A fresh press always re-arms the next release.
    pub fn on_left_down(&self) -> TrayClickAction {
        self.suppress_next_up.store(false, Ordering::SeqCst);
        TrayClickAction::None
    }

    /// Left button released: schedule a window toggle unless this release is the tail of a
    /// double click.
    pub fn on_left_up(&self) -> TrayClickAction {
        if self.suppress_next_up.swap(false, Ordering::SeqCst) {
            return TrayClickAction::None;
        }
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        TrayClickAction::ScheduleToggle(generation)
    }

    /// Left button double click: cancel a pending toggle and show the window immediately.
    pub fn on_left_double_click(&self) -> TrayClickAction {
        let _ = self.generation.fetch_add(1, Ordering::SeqCst);
        self.suppress_next_up.store(true, Ordering::SeqCst);
        TrayClickAction::ShowNow
    }

    /// `true` when `generation` is still the latest issued toggle token.
    pub fn is_current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == generation
    }
}

// ---------------------------------------------------------------------------------------------
// Tauri glue
// ---------------------------------------------------------------------------------------------

/// Creates the tray icon with its menu and event handlers.
///
/// The tray icon is owned by the application's resource table, so it lives until the app exits.
/// On error the caller logs a warning and keeps [`DesktopState::is_tray_available`] `false`;
/// the application then runs in window-only mode.
pub fn create_tray(app: &AppHandle) -> Result<(), String> {
    let icon = app
        .default_window_icon()
        .cloned()
        .ok_or_else(|| "the default window icon is not available".to_owned())?;
    let open_item = MenuItem::with_id(
        app,
        TRAY_MENU_OPEN,
        "Открыть win-package-hub",
        true,
        None::<&str>,
    )
    .map_err(|error| error.to_string())?;
    let exit_item = MenuItem::with_id(app, TRAY_MENU_EXIT, "Выход", true, None::<&str>)
        .map_err(|error| error.to_string())?;
    let separator = PredefinedMenuItem::separator(app).map_err(|error| error.to_string())?;
    let menu = Menu::with_items(app, &[&open_item, &separator, &exit_item])
        .map_err(|error| error.to_string())?;
    let gate = Arc::new(TrayClickGate::default());
    let tray = TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .tooltip(TRAY_TOOLTIP)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            TRAY_MENU_OPEN => show_main_window_logged(app, "tray menu «Открыть win-package-hub»"),
            TRAY_MENU_EXIT => request_exit(app),
            _ => {}
        })
        .on_tray_icon_event(move |tray, event| {
            handle_tray_icon_event(tray.app_handle(), event, &gate);
        })
        .build(app)
        .map_err(|error| error.to_string())?;
    // The tray icon registered itself in the app's resource table; dropping this handle keeps
    // it alive for the whole process lifetime.
    drop(tray);
    Ok(())
}

/// Translates tray mouse events into window actions through [`TrayClickGate`].
fn handle_tray_icon_event(app: &AppHandle, event: TrayIconEvent, gate: &Arc<TrayClickGate>) {
    match event {
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Down,
            ..
        } => {
            gate.on_left_down();
        }
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } => {
            if let TrayClickAction::ScheduleToggle(generation) = gate.on_left_up() {
                let gate = Arc::clone(gate);
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(TRAY_SINGLE_CLICK_DELAY).await;
                    if gate.is_current(generation) {
                        toggle_main_window(&app);
                    }
                });
            }
        }
        TrayIconEvent::DoubleClick {
            button: MouseButton::Left,
            ..
        } => {
            // A double click always cancels a pending single-click toggle and shows the window.
            // The call must happen in every build profile, hence the separate binding.
            let action = gate.on_left_double_click();
            debug_assert_eq!(action, TrayClickAction::ShowNow);
            show_main_window_logged(app, "tray double click");
        }
        _ => {}
    }
}

/// Single-instance callback: a second launch of `win-package-hub.exe` forwarded its arguments to this
/// process and exited; show, restore and focus the `main` window (also when it is hidden in the
/// tray).
pub fn on_second_instance(app: &AppHandle, args: Vec<String>, cwd: String) {
    tracing::info!(
        argc = args.len(),
        cwd = %cwd,
        "second instance launch forwarded; activating the main window"
    );
    show_main_window_logged(app, "second instance");
}

/// Shows, unminimizes and focuses the `main` window, logging the outcome.
pub fn show_main_window_logged(app: &AppHandle, reason: &str) {
    match show_main_window(app) {
        Ok(()) => tracing::info!(reason, "main window shown"),
        Err(error) => tracing::warn!(
            reason,
            code = %error.code,
            message = %error.message,
            "failed to show the main window"
        ),
    }
}

/// Hides the `main` window to the tray (used by the single-click tray toggle).
fn hide_main_window_logged(app: &AppHandle, reason: &str) {
    let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        tracing::warn!(reason, "main window not found; cannot hide it to tray");
        return;
    };
    if let Some(state) = app.try_state::<DesktopState>() {
        state.mark_window_dismissed();
    }
    match window.hide() {
        Ok(()) => tracing::info!(reason, "main window hidden to tray"),
        Err(error) => tracing::warn!(reason, %error, "failed to hide the main window to tray"),
    }
}

/// Toggles the `main` window: hides it to the tray when it is visible, otherwise shows,
/// unminimizes and focuses it.
pub fn toggle_main_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        tracing::warn!("main window not found; cannot toggle it");
        return;
    };
    let visible = match window.is_visible() {
        Ok(visible) => visible,
        Err(error) => {
            tracing::warn!(%error, "failed to query main window visibility; showing the window");
            false
        }
    };
    if visible {
        hide_main_window_logged(app, "tray click");
    } else {
        show_main_window_logged(app, "tray click");
    }
}

/// Window-event hook registered with `Builder::on_window_event`.
///
/// Handles `CloseRequested` of the `main` window according to [`close_decision`]:
/// hide to tray, allow the normal close, or prevent it and ask for exit confirmation.
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    if window.label() != MAIN_WINDOW_LABEL {
        return;
    }
    let WindowEvent::CloseRequested { api, .. } = event else {
        return;
    };
    let app = window.app_handle();
    let Some(state) = app.try_state::<DesktopState>() else {
        return;
    };
    let settings = state.service().get_settings();
    let active_jobs = state.service().list_jobs().len();
    let decision = close_decision(
        state.is_exiting(),
        settings.ui.close_to_tray,
        state.is_tray_available(),
        active_jobs,
    );
    match decision {
        CloseDecision::HideToTray => {
            api.prevent_close();
            state.mark_window_dismissed();
            match window.hide() {
                Ok(()) => {
                    tracing::info!(active_jobs, "main window close requested: hidden to tray")
                }
                Err(error) => tracing::warn!(
                    active_jobs,
                    %error,
                    "main window close requested: failed to hide to tray"
                ),
            }
        }
        CloseDecision::AllowClose => {
            tracing::info!(
                active_jobs,
                exiting = state.is_exiting(),
                "main window close requested: allowing the window to close"
            );
        }
        CloseDecision::ConfirmExit => {
            api.prevent_close();
            tracing::info!(
                active_jobs,
                "main window close requested with active jobs: confirming exit"
            );
            request_exit(app);
        }
    }
}

/// Handles an explicit exit request (tray «Выход», or a close request with active jobs).
///
/// * no active jobs → exits immediately (`AppHandle::exit(0)` → `RunEvent::Exit` → graceful
///   shutdown);
/// * active jobs and no dialog open → opens the native confirmation dialog on a blocking
///   thread («Да» exits, «Нет» leaves the application running);
/// * the application is already exiting or a dialog is already open → ignored.
pub fn request_exit(app: &AppHandle) {
    let (exiting, dialog_open, active_jobs) = match app.try_state::<DesktopState>() {
        Some(state) => (
            state.is_exiting(),
            state.is_exit_dialog_open(),
            state.service().list_jobs().len(),
        ),
        None => (false, false, 0),
    };
    match exit_request_decision(exiting, dialog_open, active_jobs) {
        ExitRequestDecision::ExitNow => exit_now(app, "no active jobs"),
        ExitRequestDecision::ConfirmExit => spawn_exit_confirmation(app),
        ExitRequestDecision::Ignore => {
            tracing::debug!(exiting, dialog_open, active_jobs, "exit request ignored");
        }
    }
}

/// Marks the application as exiting and asks Tauri to leave the event loop with code 0.
///
/// `RunEvent::Exit` then runs [`crate::bootstrap::shutdown_runtime`]: active jobs become
/// `Interrupted(AppExit)`, the runtime is shut down and the logs are flushed.
fn exit_now(app: &AppHandle, reason: &str) {
    if let Some(state) = app.try_state::<DesktopState>() {
        state.mark_exiting();
    }
    tracing::info!(reason, "application exit requested; leaving the event loop");
    app.exit(0);
}

/// Shows the native exit confirmation dialog on a blocking thread so the event loop keeps
/// running. Repeated requests while the dialog is open are ignored
/// ([`DesktopState::begin_exit_dialog`]).
fn spawn_exit_confirmation(app: &AppHandle) {
    let Some(state) = app.try_state::<DesktopState>() else {
        exit_now(app, "no runtime state");
        return;
    };
    if !state.begin_exit_dialog() {
        return;
    }
    tracing::info!("active jobs present; showing the exit confirmation dialog");
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let result = rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Warning)
            .set_title(EXIT_CONFIRM_TITLE)
            .set_description(EXIT_CONFIRM_MESSAGE)
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        let confirmed = matches!(
            result,
            rfd::MessageDialogResult::Yes | rfd::MessageDialogResult::Ok
        );
        if confirmed {
            if let Some(state) = app.try_state::<DesktopState>() {
                state.mark_exiting();
                state.end_exit_dialog();
            }
            tracing::info!(?result, "exit confirmed by user; leaving the event loop");
            app.exit(0);
        } else {
            if let Some(state) = app.try_state::<DesktopState>() {
                state.end_exit_dialog();
            }
            tracing::info!(
                ?result,
                "exit cancelled by user; keeping the application running"
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_decision_covers_all_combinations() {
        use CloseDecision::{AllowClose, ConfirmExit, HideToTray};
        let cases = [
            // exiting=true: once an exit is in progress the window may close.
            (true, true, true, 0, AllowClose),
            (true, true, true, 3, AllowClose),
            (true, true, false, 2, AllowClose),
            (true, false, true, 1, AllowClose),
            (true, false, false, 0, AllowClose),
            // close_to_tray + tray: always hide (jobs keep running in the tray).
            (false, true, true, 0, HideToTray),
            (false, true, true, 1, HideToTray),
            (false, true, true, 7, HideToTray),
            // close_to_tray requested but no tray: never hide the window without a tray.
            (false, true, false, 0, AllowClose),
            (false, true, false, 1, ConfirmExit),
            (false, true, false, 4, ConfirmExit),
            // close_to_tray=false: plain close when idle, confirmation with active jobs.
            (false, false, true, 0, AllowClose),
            (false, false, true, 1, ConfirmExit),
            (false, false, true, 5, ConfirmExit),
            (false, false, false, 0, AllowClose),
            (false, false, false, 2, ConfirmExit),
        ];
        for (exiting, close_to_tray, tray_available, active_jobs, expected) in cases {
            assert_eq!(
                close_decision(exiting, close_to_tray, tray_available, active_jobs),
                expected,
                "exiting={exiting} close_to_tray={close_to_tray} tray={tray_available} jobs={active_jobs}"
            );
        }
    }

    #[test]
    fn close_without_tray_falls_back_to_plain_close_semantics() {
        for active_jobs in [0usize, 1, 3] {
            for exiting in [false, true] {
                assert_eq!(
                    close_decision(exiting, true, false, active_jobs),
                    close_decision(exiting, false, false, active_jobs),
                    "missing tray must behave like close_to_tray=false (jobs={active_jobs}, exiting={exiting})"
                );
            }
        }
    }

    #[test]
    fn exit_request_decision_covers_all_combinations() {
        use ExitRequestDecision::{ConfirmExit, ExitNow, Ignore};
        let cases = [
            (false, false, 0, ExitNow),
            (false, false, 1, ConfirmExit),
            (false, false, 3, ConfirmExit),
            (false, true, 0, Ignore),
            (false, true, 2, Ignore),
            (true, false, 0, Ignore),
            (true, false, 2, Ignore),
            (true, true, 0, Ignore),
            (true, true, 2, Ignore),
        ];
        for (exiting, dialog_open, active_jobs, expected) in cases {
            assert_eq!(
                exit_request_decision(exiting, dialog_open, active_jobs),
                expected,
                "exiting={exiting} dialog_open={dialog_open} jobs={active_jobs}"
            );
        }
    }

    #[test]
    fn tray_single_click_schedules_toggle_and_stays_current() {
        let gate = TrayClickGate::default();
        assert_eq!(gate.on_left_down(), TrayClickAction::None);
        assert_eq!(
            gate.on_left_up(),
            TrayClickAction::ScheduleToggle(1),
            "a single click schedules the delayed toggle"
        );
        assert!(gate.is_current(1));
    }

    #[test]
    fn tray_second_click_supersedes_the_pending_toggle() {
        let gate = TrayClickGate::default();
        gate.on_left_down();
        assert_eq!(gate.on_left_up(), TrayClickAction::ScheduleToggle(1));
        gate.on_left_down();
        assert_eq!(gate.on_left_up(), TrayClickAction::ScheduleToggle(2));
        assert!(
            !gate.is_current(1),
            "the first pending toggle must be dropped"
        );
        assert!(gate.is_current(2));
    }

    #[test]
    fn tray_double_click_shows_now_and_swallows_trailing_release() {
        let gate = TrayClickGate::default();
        // Windows sequence: Down, Up, DoubleClick, Up.
        assert_eq!(gate.on_left_down(), TrayClickAction::None);
        let pending = gate.on_left_up();
        assert_eq!(pending, TrayClickAction::ScheduleToggle(1));
        assert_eq!(gate.on_left_double_click(), TrayClickAction::ShowNow);
        let TrayClickAction::ScheduleToggle(generation) = pending else {
            unreachable!("single click schedules a toggle");
        };
        assert!(
            !gate.is_current(generation),
            "the double click cancels the pending single-click toggle"
        );
        assert_eq!(
            gate.on_left_up(),
            TrayClickAction::None,
            "the release after the double click must not toggle the window again"
        );
        // The next normal click works again.
        assert_eq!(gate.on_left_down(), TrayClickAction::None);
        assert_eq!(gate.on_left_up(), TrayClickAction::ScheduleToggle(3));
        assert!(gate.is_current(3));
    }

    #[test]
    fn tray_double_click_without_prior_click_still_suppresses_one_release() {
        let gate = TrayClickGate::default();
        assert_eq!(gate.on_left_double_click(), TrayClickAction::ShowNow);
        assert_eq!(gate.on_left_up(), TrayClickAction::None);
        assert_eq!(gate.on_left_down(), TrayClickAction::None);
        assert_eq!(gate.on_left_up(), TrayClickAction::ScheduleToggle(2));
    }

    #[test]
    fn tray_fresh_press_rearms_a_suppressed_release() {
        let gate = TrayClickGate::default();
        assert_eq!(gate.on_left_double_click(), TrayClickAction::ShowNow);
        // A new press arrives before the suppressed release: the old suppression is dropped.
        assert_eq!(gate.on_left_down(), TrayClickAction::None);
        assert_eq!(gate.on_left_up(), TrayClickAction::ScheduleToggle(2));
    }

    #[test]
    fn lifecycle_constants_are_stable() {
        assert_eq!(TRAY_ID, "main-tray");
        assert_eq!(TRAY_MENU_OPEN, "open");
        assert_eq!(TRAY_MENU_EXIT, "exit");
        assert_eq!(TRAY_TOOLTIP, "win-package-hub");
        assert!(TRAY_SINGLE_CLICK_DELAY >= Duration::from_millis(100));
        assert!(TRAY_SINGLE_CLICK_DELAY <= Duration::from_millis(500));
    }
}
