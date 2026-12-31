//! Windows desktop notifications for finished jobs and batches (`tauri-plugin-notification`).
//!
//! A background task listens to its own subscription of the runtime event stream (separate from
//! the `app://event` pump) and turns transitions of jobs and batches into terminal states into
//! native notifications. Notifications are sent from Rust only: the WebView keeps the
//! `core:default` capability and never talks to the notification plugin.
//!
//! # Rules
//!
//! * Only when `settings.ui.notifications == true` **and** the `main` window is hidden or not
//!   focused (for example minimized or hidden in the tray). While the user is looking at the
//!   active window the in-app toasts are enough.
//! * Only on a transition into a terminal state: the tracker remembers the last state of every
//!   job and batch, so repeated revisions of an already finished job/batch are ignored. A job or
//!   batch seen for the first time that is already terminal (the subscriber lagged and missed
//!   the active states) still notifies — the same convention as the frontend toasts.
//! * Single jobs (`batch_id == None`): `succeeded`, `failed` (with the human-readable error
//!   message and code) and `cancelled`. Jobs that belong to a batch never notify individually —
//!   the batch sends one aggregated notification (`completed`, `completed_with_errors`,
//!   `cancelled`).
//! * `interrupted` (application exit/restart, `helper_lost`) never notifies: an exit is user
//!   initiated, and a lost helper already shows the in-app banner; a toast would duplicate it.
//!
//! The pure decision is [`notification_for_event`] (covered by unit tests);
//! [`NotificationTracker::observe`] adds the previous-state bookkeeping and
//! [`spawn_notification_task`] is the thin Tauri/plugin glue.

use std::collections::HashMap;

use tauri::{AppHandle, Manager};
use tokio::sync::broadcast;
use wingui_core::{BatchId, JobId};
use wingui_runtime::{
    AppEvent, AppService, BatchSnapshot, BatchState, JobAction, JobSnapshot, JobState,
};

use crate::commands::MAIN_WINDOW_LABEL;
use crate::state::DesktopState;

/// Body text used when a succeeded job requires a system reboot.
pub const REBOOT_REQUIRED_TEXT: &str = "Требуется перезагрузка";

/// English verbs used by the runtime's persisted `JobSnapshot::title` (`Install <id>` etc.).
const ENGLISH_TITLE_PREFIXES: [&str; 7] = [
    "Refresh sources",
    "Install",
    "Uninstall",
    "Upgrade",
    "Pin",
    "Export",
    "Import",
];

/// Strips a leading English runtime verb (`Install `, `Uninstall `, `Upgrade `, `Pin `,
/// `Export `, `Import `, `Refresh sources `) from a persisted job title.
fn strip_english_title_prefix(title: &str) -> Option<&str> {
    let trimmed = title.trim();
    for prefix in ENGLISH_TITLE_PREFIXES {
        let Some(head) = trimmed.get(..prefix.len()) else {
            continue;
        };
        if !head.eq_ignore_ascii_case(prefix) {
            continue;
        }
        let Some(rest) = trimmed[prefix.len()..].strip_prefix(' ') else {
            continue;
        };
        let tail = rest.trim();
        if !tail.is_empty() {
            return Some(tail);
        }
    }
    None
}

fn action_title_verb(action: JobAction) -> &'static str {
    match action {
        JobAction::Install => "Установка",
        JobAction::Uninstall => "Удаление",
        JobAction::Upgrade => "Обновление",
        JobAction::Pin => "Закрепление",
        JobAction::Export => "Экспорт пакетов",
        JobAction::Import => "Импорт пакетов",
        JobAction::RefreshSources => "Обновление источников",
    }
}

/// Russian display title of a job for OS notifications: «Установка Git.Git»,
/// «Удаление 7zip.7zip», «Экспорт пакетов», «Обновление источников», ...
///
/// Display layer only: the persisted `JobSnapshot::title` stays unchanged (`Install ...`).
/// Prefers `target.id`, then the tail of an English `title`; a custom title without a known
/// English prefix is returned as-is; an empty title falls back to the action verb.
pub fn display_job_title(job: &JobSnapshot) -> String {
    match job.action {
        JobAction::Export | JobAction::Import | JobAction::RefreshSources => {
            action_title_verb(job.action).to_owned()
        }
        JobAction::Install | JobAction::Uninstall | JobAction::Upgrade | JobAction::Pin => {
            let action = action_title_verb(job.action);
            let raw = job.title.trim();
            let target = job
                .target
                .as_ref()
                .map(|target| target.id.trim())
                .filter(|id| !id.is_empty());
            if let Some(id) = target {
                return format!("{action} {id}");
            }
            if let Some(tail) = strip_english_title_prefix(raw) {
                return format!("{action} {tail}");
            }
            if raw.is_empty() {
                action.to_owned()
            } else {
                raw.to_owned()
            }
        }
    }
}

/// Short subject for success notifications: `target.id`, the tail of an English title, or
/// the Russian display title as a fallback.
fn display_job_subject(job: &JobSnapshot) -> String {
    if let Some(id) = job
        .target
        .as_ref()
        .map(|target| target.id.trim())
        .filter(|id| !id.is_empty())
    {
        return id.to_owned();
    }
    if let Some(tail) = strip_english_title_prefix(&job.title) {
        return tail.to_owned();
    }
    display_job_title(job)
}

/// Text of one desktop notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationSpec {
    /// Bold first line of the toast.
    pub title: String,
    /// Second line of the toast.
    pub body: String,
}

/// Runtime conditions for desktop notifications, captured when the event is handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotificationContext {
    /// `settings.ui.notifications`.
    pub enabled: bool,
    /// `main` window is visible.
    pub window_visible: bool,
    /// `main` window is focused.
    pub window_focused: bool,
}

impl NotificationContext {
    /// `true` when notifications are enabled and the main window is hidden or in the
    /// background (visible but not focused, including minimized).
    pub fn should_notify(self) -> bool {
        self.enabled && (!self.window_visible || !self.window_focused)
    }
}

/// Pure decision: the desktop notification for one runtime event, if any.
///
/// * `previous_job_state` — state of the job tracked before this event (`None` if the job was
///   not seen before, which counts as "was active").
/// * `previous_batch_state` — state of the batch tracked before this event (`None` if unseen).
/// * `context` — settings flag and main-window visibility/focus at event time.
///
/// Returns `None` for non-job events, active (non-terminal) states, repeated revisions of an
/// already terminal job/batch, jobs that belong to a batch, `interrupted` jobs, and whenever
/// [`NotificationContext::should_notify`] is `false`.
pub fn notification_for_event(
    event: &AppEvent,
    previous_job_state: Option<&JobState>,
    previous_batch_state: Option<&BatchState>,
    context: NotificationContext,
) -> Option<NotificationSpec> {
    if !context.should_notify() {
        return None;
    }
    match event {
        AppEvent::JobUpdated(job) => job_notification(job, previous_job_state),
        AppEvent::BatchUpdated(batch) => batch_notification(batch, previous_batch_state),
        _ => None,
    }
}

/// Notification for a single job that just reached a terminal state.
fn job_notification(job: &JobSnapshot, previous: Option<&JobState>) -> Option<NotificationSpec> {
    // Jobs of an `upgrade_all` batch are summarized by one aggregated batch notification.
    if job.batch_id.is_some() {
        return None;
    }
    // Repeated revision of a job that was already terminal: do not notify again.
    if previous.is_some_and(JobState::is_terminal) {
        return None;
    }
    match &job.state {
        JobState::Succeeded => Some(succeeded_notification(job)),
        JobState::Failed => Some(failed_notification(job)),
        JobState::Cancelled => Some(NotificationSpec {
            title: format!("Отменено: {}", display_job_title(job)),
            body: "Операция отменена".to_owned(),
        }),
        // `Interrupted` (app exit/restart, helper loss) never notifies; active states are not
        // finished yet.
        JobState::Interrupted { .. }
        | JobState::Queued
        | JobState::WaitingForElevation
        | JobState::Running
        | JobState::Cancelling => None,
    }
}

/// «Установлено/Удалено/Обновлено: <title>» plus version and reboot hint from the outcome.
fn succeeded_notification(job: &JobSnapshot) -> NotificationSpec {
    let verb = match job.action {
        JobAction::Install => "Установлено",
        JobAction::Uninstall => "Удалено",
        JobAction::Upgrade => "Обновлено",
        JobAction::Pin | JobAction::Export | JobAction::Import | JobAction::RefreshSources => {
            "Готово"
        }
    };
    let outcome = job.outcome.as_ref();
    let mut parts: Vec<String> = Vec::new();
    if let Some(version) = outcome.and_then(|outcome| outcome.installed_version.as_ref()) {
        parts.push(format!("Версия {version}"));
    }
    if outcome.is_some_and(|outcome| outcome.reboot_required) {
        parts.push(REBOOT_REQUIRED_TEXT.to_owned());
    }
    let body = if parts.is_empty() {
        "Операция выполнена успешно".to_owned()
    } else {
        parts.join(" · ")
    };
    NotificationSpec {
        title: format!("{verb}: {}", display_job_subject(job)),
        body,
    }
}

/// «Не удалось выполнить: <title>» with the human-readable message and machine code.
fn failed_notification(job: &JobSnapshot) -> NotificationSpec {
    let body = match &job.error {
        Some(error) if !error.message.trim().is_empty() => {
            format!("{} (код: {})", error.message.trim(), error.code)
        }
        Some(error) => format!("Код ошибки: {}", error.code),
        None => "Не удалось выполнить операцию".to_owned(),
    };
    NotificationSpec {
        title: format!("Не удалось выполнить: {}", display_job_title(job)),
        body,
    }
}

/// One aggregated notification for a batch that just reached a terminal state.
fn batch_notification(
    batch: &BatchSnapshot,
    previous: Option<&BatchState>,
) -> Option<NotificationSpec> {
    // Already terminal before this event: repeated revision, do not notify again.
    if previous.is_some_and(|state| !state.is_active()) {
        return None;
    }
    match batch.state {
        BatchState::Completed => Some(NotificationSpec {
            title: "Обновление завершено".to_owned(),
            body: format!("Обновлено {} из {}", batch.succeeded, batch.total),
        }),
        BatchState::CompletedWithErrors => {
            let mut body = format!("Успешно: {} · Ошибок: {}", batch.succeeded, batch.failed);
            if batch.cancelled > 0 {
                body.push_str(&format!(" · Отменено: {}", batch.cancelled));
            }
            Some(NotificationSpec {
                title: "Обновление завершено с ошибками".to_owned(),
                body,
            })
        }
        BatchState::Cancelled => Some(NotificationSpec {
            title: "Обновление отменено".to_owned(),
            body: format!("Выполнено {} из {}", batch.done, batch.total),
        }),
        BatchState::Queued | BatchState::Running => None,
    }
}

/// Remembers the last seen state of every job and batch between events, so only transitions
/// into a terminal state produce a notification.
#[derive(Debug, Default)]
pub struct NotificationTracker {
    jobs: HashMap<JobId, JobState>,
    batches: HashMap<BatchId, BatchState>,
}

impl NotificationTracker {
    /// Records the state carried by `event` and returns the notification to show, if any.
    ///
    /// The tracked state is updated for every event, even when no notification is produced
    /// (settings disabled, window active): a later repeated revision of an already terminal job
    /// must stay silent after notifications are enabled or the window is hidden.
    pub fn observe(
        &mut self,
        event: &AppEvent,
        context: NotificationContext,
    ) -> Option<NotificationSpec> {
        match event {
            AppEvent::JobUpdated(job) => {
                let previous = self.jobs.insert(job.id, job.state.clone());
                notification_for_event(event, previous.as_ref(), None, context)
            }
            AppEvent::BatchUpdated(batch) => {
                let previous = self.batches.insert(batch.id, batch.state);
                notification_for_event(event, None, previous.as_ref(), context)
            }
            _ => notification_for_event(event, None, None, context),
        }
    }
}

/// Subscribes to the service event stream and spawns the notification task on Tauri's async
/// runtime.
///
/// The subscription is created synchronously (before this function returns), so call it before
/// `AppService::start()` to observe every event from the very first one. The task stops when the
/// event bus closes at shutdown.
pub fn spawn_notification_task(
    app: AppHandle,
    svc: &AppService,
) -> tauri::async_runtime::JoinHandle<()> {
    let mut rx = svc.subscribe();
    tauri::async_runtime::spawn(async move {
        let mut tracker = NotificationTracker::default();
        loop {
            match rx.recv().await {
                Ok(envelope) => handle_envelope(&app, &mut tracker, &envelope.event),
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(
                        skipped,
                        "notification subscriber lagged behind the event stream"
                    );
                }
                Err(broadcast::error::RecvError::Closed) => {
                    tracing::debug!("event bus closed; notification task stopped");
                    break;
                }
            }
        }
    })
}

/// Handles one runtime event inside the notification task.
fn handle_envelope(app: &AppHandle, tracker: &mut NotificationTracker, event: &AppEvent) {
    let Some(state) = app.try_state::<DesktopState>() else {
        return;
    };
    let enabled = state.service().get_settings().ui.notifications;
    // Querying the window is only needed for job/batch events with notifications enabled;
    // everything else just updates the tracker (with notifications suppressed).
    let context = if enabled && matches!(event, AppEvent::JobUpdated(_) | AppEvent::BatchUpdated(_))
    {
        let (window_visible, window_focused) = main_window_visibility(app);
        NotificationContext {
            enabled,
            window_visible,
            window_focused,
        }
    } else {
        NotificationContext {
            enabled: false,
            window_visible: true,
            window_focused: true,
        }
    };
    if let Some(spec) = tracker.observe(event, context) {
        show_notification(app, &spec);
    }
}

/// Visibility and focus of the `main` window. A missing window counts as hidden.
fn main_window_visibility(app: &AppHandle) -> (bool, bool) {
    let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        return (false, false);
    };
    let visible = match window.is_visible() {
        Ok(visible) => visible,
        Err(error) => {
            tracing::warn!(%error, "failed to query main window visibility for a notification");
            false
        }
    };
    let focused = visible && window.is_focused().unwrap_or(false);
    (visible, focused)
}

/// Sends one notification through `tauri-plugin-notification`. Errors are logged as warnings
/// and never abort the notification task.
fn show_notification(app: &AppHandle, spec: &NotificationSpec) {
    use tauri_plugin_notification::NotificationExt;

    match app
        .notification()
        .builder()
        .title(spec.title.clone())
        .body(spec.body.clone())
        .show()
    {
        Ok(()) => tracing::info!(title = %spec.title, body = %spec.body, "notification shown"),
        Err(error) => tracing::warn!(
            title = %spec.title,
            body = %spec.body,
            %error,
            "failed to show desktop notification"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use wingui_core::{OpOutcome, PackageRef, ProviderId, Version};
    use wingui_runtime::{
        BatchKind, ExecutionLane, InterruptReason, JobError, JobProgress, Settings,
    };

    const HIDDEN: NotificationContext = NotificationContext {
        enabled: true,
        window_visible: false,
        window_focused: false,
    };
    const UNFOCUSED: NotificationContext = NotificationContext {
        enabled: true,
        window_visible: true,
        window_focused: false,
    };
    const ACTIVE: NotificationContext = NotificationContext {
        enabled: true,
        window_visible: true,
        window_focused: true,
    };
    const DISABLED: NotificationContext = NotificationContext {
        enabled: false,
        window_visible: false,
        window_focused: false,
    };

    fn provider() -> ProviderId {
        ProviderId::new("fake").expect("valid provider id")
    }

    fn job(action: JobAction, title: &str, state: JobState) -> JobSnapshot {
        JobSnapshot {
            id: JobId::new_v7(),
            batch_id: None,
            provider: provider(),
            action,
            target: None,
            title: title.to_owned(),
            state,
            progress: JobProgress::default(),
            execution: ExecutionLane::Local,
            revision: 1,
            created_at: Utc::now(),
            started_at: None,
            finished_at: None,
            error: None,
            outcome: None,
        }
    }

    fn batch(
        state: BatchState,
        total: u32,
        done: u32,
        succeeded: u32,
        failed: u32,
        cancelled: u32,
    ) -> BatchSnapshot {
        BatchSnapshot {
            id: BatchId::new_v7(),
            kind: BatchKind::UpgradeAll,
            provider: provider(),
            job_ids: Vec::new(),
            state,
            total,
            done,
            succeeded,
            failed,
            cancelled,
            created_at: Utc::now(),
            finished_at: None,
            revision: 1,
        }
    }

    fn job_event(job: &JobSnapshot) -> AppEvent {
        AppEvent::JobUpdated(job.clone())
    }

    fn batch_event(batch: &BatchSnapshot) -> AppEvent {
        AppEvent::BatchUpdated(batch.clone())
    }

    #[test]
    fn context_requires_enabled_setting_and_inactive_window() {
        assert!(!ACTIVE.should_notify(), "focused visible window: no toast");
        assert!(UNFOCUSED.should_notify(), "visible but not focused: toast");
        assert!(HIDDEN.should_notify(), "hidden in tray: toast");
        assert!(
            NotificationContext {
                enabled: true,
                window_visible: false,
                window_focused: true,
            }
            .should_notify(),
            "a hidden window counts as inactive regardless of the focus flag"
        );
        assert!(!DISABLED.should_notify(), "settings switch off");
        for visible in [true, false] {
            for focused in [true, false] {
                let context = NotificationContext {
                    enabled: false,
                    window_visible: visible,
                    window_focused: focused,
                };
                assert!(!context.should_notify());
                assert!(!context.should_notify() || context.enabled);
            }
        }
    }

    #[test]
    fn display_job_title_uses_russian_action_target_or_stripped_title() {
        let with_target = |action: JobAction, title: &str, id: &str| JobSnapshot {
            target: Some(PackageRef::new(provider(), id)),
            ..job(action, title, JobState::Succeeded)
        };
        assert_eq!(
            display_job_title(&with_target(
                JobAction::Install,
                "Install Mozilla.Firefox",
                "Mozilla.Firefox"
            )),
            "Установка Mozilla.Firefox"
        );
        // target.id wins over the persisted English title.
        assert_eq!(
            display_job_title(&with_target(
                JobAction::Uninstall,
                "Uninstall Git.Git",
                "7zip.7zip"
            )),
            "Удаление 7zip.7zip"
        );
        assert_eq!(
            display_job_title(&with_target(
                JobAction::Upgrade,
                "Upgrade Mozilla.Firefox",
                "Mozilla.Firefox"
            )),
            "Обновление Mozilla.Firefox"
        );
        assert_eq!(
            display_job_title(&with_target(JobAction::Pin, "Pin Git.Git", "Git.Git")),
            "Закрепление Git.Git"
        );

        // Without target the English prefix is stripped from the persisted title.
        assert_eq!(
            display_job_title(&job(
                JobAction::Install,
                "Install 7zip.7zip",
                JobState::Failed
            )),
            "Установка 7zip.7zip"
        );
        assert_eq!(
            display_job_title(&job(
                JobAction::Uninstall,
                "Uninstall 7zip",
                JobState::Failed
            )),
            "Удаление 7zip"
        );
        assert_eq!(
            display_job_title(&job(
                JobAction::Upgrade,
                "Upgrade Git.Git",
                JobState::Failed
            )),
            "Обновление Git.Git"
        );

        // Action-wide titles.
        assert_eq!(
            display_job_title(&job(
                JobAction::Export,
                "Export anything",
                JobState::Succeeded
            )),
            "Экспорт пакетов"
        );
        assert_eq!(
            display_job_title(&job(
                JobAction::Import,
                "Import anything",
                JobState::Succeeded
            )),
            "Импорт пакетов"
        );
        assert_eq!(
            display_job_title(&job(
                JobAction::RefreshSources,
                "Refresh sources",
                JobState::Succeeded
            )),
            "Обновление источников"
        );

        // Custom title without a known English prefix stays as-is; empty falls back to action.
        assert_eq!(
            display_job_title(&job(
                JobAction::Install,
                "My custom task",
                JobState::Succeeded
            )),
            "My custom task"
        );
        assert_eq!(
            display_job_title(&job(JobAction::Install, "   ", JobState::Succeeded)),
            "Установка"
        );

        // Success uses the short target name; failed/cancelled use the Russian display title.
        let succeeded = with_target(
            JobAction::Install,
            "Install Mozilla.Firefox",
            "Mozilla.Firefox",
        );
        let spec = notification_for_event(&job_event(&succeeded), None, None, HIDDEN).unwrap();
        assert_eq!(spec.title, "Установлено: Mozilla.Firefox");
        let failed = job(JobAction::Uninstall, "Uninstall 7zip", JobState::Failed);
        let spec = notification_for_event(&job_event(&failed), None, None, HIDDEN).unwrap();
        assert_eq!(spec.title, "Не удалось выполнить: Удаление 7zip");
        let cancelled = job(JobAction::Upgrade, "Upgrade Git.Git", JobState::Cancelled);
        let spec = notification_for_event(&job_event(&cancelled), None, None, HIDDEN).unwrap();
        assert_eq!(spec.title, "Отменено: Обновление Git.Git");
    }

    #[test]
    fn succeeded_single_job_uses_action_verb_and_title() {
        let cases = [
            (
                JobAction::Install,
                "Install Git.Git",
                "Установлено: Git.Git",
            ),
            (
                JobAction::Uninstall,
                "Uninstall Git.Git",
                "Удалено: Git.Git",
            ),
            (JobAction::Upgrade, "Upgrade Git.Git", "Обновлено: Git.Git"),
            (JobAction::Pin, "Pin Git.Git", "Готово: Git.Git"),
            (
                JobAction::RefreshSources,
                "Refresh sources",
                "Готово: Обновление источников",
            ),
        ];
        for (action, job_title, expected_title) in cases {
            let snapshot = job(action, job_title, JobState::Succeeded);
            let spec = notification_for_event(&job_event(&snapshot), None, None, HIDDEN)
                .expect("succeeded job notifies when hidden");
            assert_eq!(spec.title, expected_title);
            assert_eq!(spec.body, "Операция выполнена успешно");
        }
    }

    #[test]
    fn succeeded_job_reports_version_and_reboot_requirement() {
        let mut snapshot = job(JobAction::Install, "Install Git.Git", JobState::Succeeded);
        snapshot.outcome = Some(OpOutcome::installed(Version("2.47.0".into())));
        let spec = notification_for_event(&job_event(&snapshot), None, None, UNFOCUSED).unwrap();
        assert_eq!(spec.title, "Установлено: Git.Git");
        assert_eq!(spec.body, "Версия 2.47.0");

        snapshot.outcome = Some(
            OpOutcome::success()
                .with_installed_version(Version("2.47.0".into()))
                .with_reboot_required(true),
        );
        let spec = notification_for_event(&job_event(&snapshot), None, None, HIDDEN).unwrap();
        assert!(
            spec.body.contains(REBOOT_REQUIRED_TEXT),
            "reboot hint expected in {:?}",
            spec.body
        );
        assert!(spec.body.contains("Версия 2.47.0"));

        snapshot.outcome = Some(OpOutcome::success().with_reboot_required(true));
        let spec = notification_for_event(&job_event(&snapshot), None, None, HIDDEN).unwrap();
        assert_eq!(spec.body, "Требуется перезагрузка");

        snapshot.outcome = None;
        let spec = notification_for_event(&job_event(&snapshot), None, None, HIDDEN).unwrap();
        assert_eq!(spec.body, "Операция выполнена успешно");
    }

    #[test]
    fn failed_single_job_includes_message_and_code() {
        let mut snapshot = job(JobAction::Install, "Install Git.Git", JobState::Failed);
        snapshot.error = Some(JobError {
            code: "installer_failed".into(),
            message: "Установщик завершился с ошибкой".into(),
            retryable: false,
            details: None,
        });
        let spec = notification_for_event(&job_event(&snapshot), None, None, HIDDEN).unwrap();
        assert_eq!(spec.title, "Не удалось выполнить: Установка Git.Git");
        assert!(spec.body.contains("Установщик завершился с ошибкой"));
        assert!(spec.body.contains("installer_failed"));

        snapshot.error = Some(JobError {
            code: "network_error".into(),
            message: "   ".into(),
            retryable: true,
            details: None,
        });
        let spec = notification_for_event(&job_event(&snapshot), None, None, HIDDEN).unwrap();
        assert_eq!(spec.body, "Код ошибки: network_error");

        snapshot.error = None;
        let spec = notification_for_event(&job_event(&snapshot), None, None, HIDDEN).unwrap();
        assert_eq!(spec.body, "Не удалось выполнить операцию");
    }

    #[test]
    fn cancelled_single_job_notifies() {
        let snapshot = job(JobAction::Upgrade, "Upgrade Git.Git", JobState::Cancelled);
        let spec = notification_for_event(&job_event(&snapshot), None, None, HIDDEN).unwrap();
        assert_eq!(spec.title, "Отменено: Обновление Git.Git");
        assert_eq!(spec.body, "Операция отменена");
    }

    #[test]
    fn interrupted_jobs_never_notify() {
        for reason in [
            InterruptReason::AppExit,
            InterruptReason::AppRestart,
            InterruptReason::HelperLost,
        ] {
            let snapshot = job(
                JobAction::Install,
                "Install Git.Git",
                JobState::Interrupted { reason },
            );
            assert_eq!(
                notification_for_event(
                    &job_event(&snapshot),
                    Some(&JobState::Running),
                    None,
                    HIDDEN
                ),
                None,
                "interrupted ({reason:?}) must not notify"
            );
        }
    }

    #[test]
    fn active_job_states_and_batch_jobs_never_notify() {
        for state in [
            JobState::Queued,
            JobState::WaitingForElevation,
            JobState::Running,
            JobState::Cancelling,
        ] {
            let snapshot = job(JobAction::Install, "Install Git.Git", state);
            assert_eq!(
                notification_for_event(&job_event(&snapshot), None, None, HIDDEN),
                None
            );
        }
        let mut batched = job(JobAction::Upgrade, "Upgrade Git.Git", JobState::Succeeded);
        batched.batch_id = Some(BatchId::new_v7());
        assert_eq!(
            notification_for_event(&job_event(&batched), Some(&JobState::Running), None, HIDDEN),
            None,
            "jobs of a batch are summarized by the batch notification"
        );
        batched.state = JobState::Failed;
        batched.error = Some(JobError {
            code: "x".into(),
            message: "boom".into(),
            retryable: false,
            details: None,
        });
        assert_eq!(
            notification_for_event(&job_event(&batched), Some(&JobState::Running), None, HIDDEN),
            None
        );
    }

    #[test]
    fn repeated_terminal_revision_does_not_notify_again() {
        let succeeded = job(JobAction::Install, "Install Git.Git", JobState::Succeeded);
        assert_eq!(
            notification_for_event(
                &job_event(&succeeded),
                Some(&JobState::Succeeded),
                None,
                HIDDEN
            ),
            None
        );
        let failed = job(JobAction::Install, "Install Git.Git", JobState::Failed);
        assert_eq!(
            notification_for_event(&job_event(&failed), Some(&JobState::Failed), None, HIDDEN),
            None
        );
        let cancelled = job(JobAction::Install, "Install Git.Git", JobState::Cancelled);
        assert_eq!(
            notification_for_event(
                &job_event(&cancelled),
                Some(&JobState::Cancelled),
                None,
                HIDDEN
            ),
            None
        );
        // A transition from an active state (or an unseen job) still notifies.
        assert!(notification_for_event(
            &job_event(&succeeded),
            Some(&JobState::Running),
            None,
            HIDDEN
        )
        .is_some());
        assert!(notification_for_event(&job_event(&succeeded), None, None, HIDDEN).is_some());
    }

    #[test]
    fn settings_off_or_active_window_suppress_notifications() {
        let succeeded = job(JobAction::Install, "Install Git.Git", JobState::Succeeded);
        let completed = batch(BatchState::Completed, 2, 2, 2, 0, 0);
        for context in [ACTIVE, DISABLED] {
            assert_eq!(
                notification_for_event(
                    &job_event(&succeeded),
                    Some(&JobState::Running),
                    None,
                    context
                ),
                None,
                "context {context:?} must suppress job notifications"
            );
            assert_eq!(
                notification_for_event(
                    &batch_event(&completed),
                    None,
                    Some(&BatchState::Running),
                    context
                ),
                None,
                "context {context:?} must suppress batch notifications"
            );
        }
        for context in [HIDDEN, UNFOCUSED] {
            assert!(notification_for_event(
                &job_event(&succeeded),
                Some(&JobState::Running),
                None,
                context
            )
            .is_some());
            assert!(notification_for_event(
                &batch_event(&completed),
                None,
                Some(&BatchState::Running),
                context
            )
            .is_some());
        }
    }

    #[test]
    fn batch_terminal_notifications_are_aggregated() {
        let completed = batch(BatchState::Completed, 3, 3, 3, 0, 0);
        let spec = notification_for_event(
            &batch_event(&completed),
            None,
            Some(&BatchState::Running),
            HIDDEN,
        )
        .expect("completed batch notifies");
        assert_eq!(spec.title, "Обновление завершено");
        assert_eq!(spec.body, "Обновлено 3 из 3");

        let errors = batch(BatchState::CompletedWithErrors, 5, 5, 3, 2, 0);
        let spec = notification_for_event(
            &batch_event(&errors),
            None,
            Some(&BatchState::Running),
            HIDDEN,
        )
        .unwrap();
        assert_eq!(spec.title, "Обновление завершено с ошибками");
        assert_eq!(spec.body, "Успешно: 3 · Ошибок: 2");

        let errors_with_cancel = batch(BatchState::CompletedWithErrors, 5, 5, 3, 1, 1);
        let spec = notification_for_event(
            &batch_event(&errors_with_cancel),
            None,
            Some(&BatchState::Queued),
            HIDDEN,
        )
        .unwrap();
        assert_eq!(spec.body, "Успешно: 3 · Ошибок: 1 · Отменено: 1");

        let cancelled = batch(BatchState::Cancelled, 4, 1, 0, 0, 1);
        let spec = notification_for_event(
            &batch_event(&cancelled),
            None,
            Some(&BatchState::Running),
            HIDDEN,
        )
        .unwrap();
        assert_eq!(spec.title, "Обновление отменено");
        assert_eq!(spec.body, "Выполнено 1 из 4");
    }

    #[test]
    fn batch_active_and_repeated_terminal_revisions_do_not_notify() {
        for state in [BatchState::Queued, BatchState::Running] {
            let active = batch(state, 3, 1, 1, 0, 0);
            assert_eq!(
                notification_for_event(
                    &batch_event(&active),
                    None,
                    Some(&BatchState::Queued),
                    HIDDEN
                ),
                None
            );
        }
        for state in [
            BatchState::Completed,
            BatchState::CompletedWithErrors,
            BatchState::Cancelled,
        ] {
            let terminal = batch(state, 3, 3, 2, 1, 0);
            assert_eq!(
                notification_for_event(&batch_event(&terminal), None, Some(&state), HIDDEN),
                None,
                "repeated revision of terminal batch {state:?} must stay silent"
            );
        }
        // First sighting of a batch that is already terminal counts as a transition.
        let completed = batch(BatchState::Completed, 1, 1, 1, 0, 0);
        assert!(notification_for_event(&batch_event(&completed), None, None, HIDDEN).is_some());
    }

    #[test]
    fn non_job_events_never_notify() {
        for event in [
            AppEvent::ResyncRequired,
            AppEvent::DataChanged {
                scope: wingui_runtime::DataScope::History,
            },
            AppEvent::SettingsChanged(Settings::default()),
        ] {
            assert_eq!(
                notification_for_event(&event, None, None, HIDDEN),
                None,
                "{event:?} must not notify"
            );
        }
    }

    #[test]
    fn tracker_notifies_once_per_transition() {
        let mut tracker = NotificationTracker::default();
        let mut snapshot = job(JobAction::Install, "Install Git.Git", JobState::Queued);
        assert_eq!(tracker.observe(&job_event(&snapshot), HIDDEN), None);
        snapshot.state = JobState::Running;
        snapshot.revision = 2;
        assert_eq!(tracker.observe(&job_event(&snapshot), HIDDEN), None);
        snapshot.state = JobState::Succeeded;
        snapshot.revision = 3;
        let spec = tracker
            .observe(&job_event(&snapshot), HIDDEN)
            .expect("queued -> running -> succeeded notifies once");
        assert_eq!(spec.title, "Установлено: Git.Git");
        // A repeated/late revision of the same terminal state stays silent.
        snapshot.revision = 4;
        assert_eq!(tracker.observe(&job_event(&snapshot), HIDDEN), None);
        // The job id is tracked independently from other jobs.
        let other = job(
            JobAction::Uninstall,
            "Uninstall Git.Git",
            JobState::Cancelled,
        );
        assert!(tracker.observe(&job_event(&other), HIDDEN).is_some());
    }

    #[test]
    fn tracker_records_terminal_state_even_when_notifications_are_suppressed() {
        let mut tracker = NotificationTracker::default();
        let mut snapshot = job(JobAction::Install, "Install Git.Git", JobState::Running);
        assert_eq!(tracker.observe(&job_event(&snapshot), ACTIVE), None);
        snapshot.state = JobState::Succeeded;
        snapshot.revision = 2;
        assert_eq!(
            tracker.observe(&job_event(&snapshot), ACTIVE),
            None,
            "the window is active: no notification"
        );
        snapshot.revision = 3;
        assert_eq!(
            tracker.observe(&job_event(&snapshot), HIDDEN),
            None,
            "the job finished while the window was active; hiding the window later must not \
             replay a notification for a repeated revision"
        );
    }

    #[test]
    fn tracker_batch_transition_notifies_once_and_ignores_member_jobs() {
        let mut tracker = NotificationTracker::default();
        let batch_id = BatchId::new_v7();
        let mut queued = batch(BatchState::Queued, 2, 0, 0, 0, 0);
        queued.id = batch_id;
        assert_eq!(tracker.observe(&batch_event(&queued), HIDDEN), None);
        let mut running = queued.clone();
        running.state = BatchState::Running;
        running.revision = 2;
        assert_eq!(tracker.observe(&batch_event(&running), HIDDEN), None);

        let mut member = job(JobAction::Upgrade, "Upgrade Git.Git", JobState::Running);
        member.batch_id = Some(batch_id);
        member.revision = 2;
        assert_eq!(tracker.observe(&job_event(&member), HIDDEN), None);
        member.state = JobState::Succeeded;
        member.revision = 3;
        assert_eq!(tracker.observe(&job_event(&member), HIDDEN), None);

        let mut done = running;
        done.state = BatchState::Completed;
        done.done = 2;
        done.succeeded = 2;
        done.revision = 3;
        let spec = tracker
            .observe(&batch_event(&done), HIDDEN)
            .expect("batch completion notifies once");
        assert_eq!(spec.title, "Обновление завершено");
        assert_eq!(spec.body, "Обновлено 2 из 2");

        done.revision = 4;
        assert_eq!(tracker.observe(&batch_event(&done), HIDDEN), None);
    }
}
