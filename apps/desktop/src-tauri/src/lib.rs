//! `win-package-hub` desktop backend library: a thin Tauri 2 shell over [`wingui_runtime`].
//!
//! * [`ipc`] — DTOs, [`ApiError`] and conversions; the single source of truth for the
//!   TypeScript contract in `apps/desktop/src/bindings.ts`.
//! * [`commands`] — `#[tauri::command]` wrappers over testable `*_impl` functions.
//! * [`events`] — the event pump that forwards runtime envelopes as the `app://event` Tauri
//!   event.
//! * [`bootstrap`] — tracing, environment resolution, `AppService` construction, Tauri `setup`
//!   and shutdown.
//! * [`lifecycle`] — system tray icon and menu, close-to-tray, exit confirmation and
//!   single-instance activation.
//! * [`notifications`] — native Windows notifications for finished jobs and batches (sent from
//!   Rust only).
//! * [`state`] — [`DesktopState`] managed by Tauri.
//!
//! See `docs/ipc.md` for the contract, initialization order and environment variables, and
//! `docs/tray-notifications.md` for the tray / close-to-tray / notifications behaviour.

pub mod bootstrap;
pub mod commands;
pub mod diagnostics;
pub mod events;
pub mod ipc;
pub mod lifecycle;
pub mod notifications;
pub mod state;

use tauri_specta::{collect_commands, collect_events, Builder, ErrorHandlingMode};

pub use bootstrap::RuntimeMode;
pub use ipc::{ApiError, EventEnvelopeDto, APP_EVENT};
pub use state::DesktopState;

/// tauri-specta builder type used by the application and by the binding export.
pub type SpectaBuilder = Builder<tauri::Wry>;

/// Path of the generated TypeScript bindings relative to `src-tauri` (`Cargo.toml`).
pub const BINDINGS_RELATIVE_PATH: &str = "../src/bindings.ts";

/// Builds the tauri-specta builder: every command plus the `app://event` stream type.
///
/// * Errors are handled in [`ErrorHandlingMode::Result`]: generated TypeScript functions return
///   `{ status: "ok", data: T } | { status: "error", error: ApiError }` instead of throwing
///   [`ApiError`] values, so the error type is part of the static contract.
/// * Serde phases are disabled (one TypeScript type per DTO) and bigint-style integers
///   (`u64`/`usize`: `seq`, `revision`, byte counters, history totals) are exported as
///   TypeScript `number`, matching the JSON wire format (all values stay far below 2^53).
pub fn build_specta_builder() -> SpectaBuilder {
    Builder::<tauri::Wry>::new()
        .commands(collect_commands![
            commands::ui_ready,
            commands::app_snapshot,
            commands::get_settings,
            commands::update_settings,
            commands::search_packages,
            commands::get_package_details,
            commands::list_installed,
            commands::list_upgrades,
            commands::list_sources,
            commands::refresh_provider_status,
            commands::helper_stop,
            commands::helper_restart,
            commands::submit_job,
            commands::cancel_job,
            commands::cancel_batch,
            commands::retry_job,
            commands::list_jobs,
            commands::get_job,
            commands::list_batches,
            commands::get_batch,
            commands::list_history,
            commands::get_job_log,
            commands::get_diagnostics,
            commands::export_diagnostics,
            commands::open_logs_folder,
            commands::report_frontend_error,
        ])
        .events(collect_events![ipc::EventEnvelopeDto])
        .error_handling(ErrorHandlingMode::Result)
        .disable_serde_phases()
        .dangerously_cast_bigints_to_number()
}

/// Absolute path of `apps/desktop/src/bindings.ts` for this checkout.
pub fn bindings_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(BINDINGS_RELATIVE_PATH)
}

/// Generates `apps/desktop/src/bindings.ts` from the IPC contract.
///
/// Run `cargo test -p wingui-desktop export_bindings` from the workspace root to regenerate the
/// file after changing any command, event or DTO.
pub fn export_bindings() -> Result<(), Box<dyn std::error::Error>> {
    build_specta_builder().export(specta_typescript::Typescript::default(), bindings_path())?;
    Ok(())
}

/// Runs the Tauri application (`win-package-hub` binary entry point).
///
/// Startup order is implemented in [`bootstrap::setup`]; `RunEvent::Exit` triggers the graceful
/// runtime shutdown (active jobs become `Interrupted(AppExit)`, history is checkpointed).
///
/// Plugins: `single-instance` is registered first so a second launch never reaches `setup` —
/// it forwards its arguments to the running instance and exits, while the running instance
/// shows/focuses the `main` window ([`lifecycle::on_second_instance`]). `notification` provides
/// the Rust-side notification API used by [`notifications`]; the WebView gets no notification
/// capability (capabilities remain `core:default` only).
pub fn run() {
    bootstrap::init_tracing();
    let specta = build_specta_builder();
    let invoke_handler = specta.invoke_handler();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            lifecycle::on_second_instance(app, args, cwd);
        }))
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(invoke_handler)
        .on_window_event(lifecycle::on_window_event)
        .setup(move |app| bootstrap::setup(app, &specta))
        .build(tauri::generate_context!());
    match app {
        Ok(app) => {
            app.run(|app_handle, event| {
                if let tauri::RunEvent::Exit = event {
                    bootstrap::shutdown_runtime(app_handle);
                }
            });
            // Ensure buffered file log lines are flushed even if `RunEvent::Exit` was not
            // delivered (for example when the event loop exits early).
            bootstrap::flush_app_logs();
        }
        Err(error) => {
            tracing::error!(%error, "failed to build the win-package-hub desktop shell");
            bootstrap::flush_app_logs();
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regenerates `apps/desktop/src/bindings.ts` and checks the core contract markers.
    ///
    /// `cargo test -p wingui-desktop export_bindings` is the canonical way to refresh the
    /// TypeScript bindings after an IPC change.
    #[test]
    fn export_bindings_file() {
        super::export_bindings().expect("failed to export TypeScript bindings");
        let bindings = std::fs::read_to_string(bindings_path()).expect("bindings file exists");
        assert!(
            bindings.contains("app://event"),
            "the app://event stream name must be present in the generated bindings"
        );
        for command in [
            "app_snapshot",
            "ui_ready",
            "get_settings",
            "update_settings",
            "search_packages",
            "get_package_details",
            "list_installed",
            "list_upgrades",
            "list_sources",
            "refresh_provider_status",
            "helper_stop",
            "helper_restart",
            "submit_job",
            "cancel_job",
            "cancel_batch",
            "retry_job",
            "list_jobs",
            "get_job",
            "list_batches",
            "get_batch",
            "list_history",
            "get_job_log",
            "get_diagnostics",
            "export_diagnostics",
            "open_logs_folder",
            "report_frontend_error",
        ] {
            assert!(
                bindings.contains(command),
                "command `{command}` must be present in the generated bindings"
            );
        }
        assert!(
            bindings.contains("ApiError"),
            "ApiError must be in the bindings"
        );
        assert!(
            bindings.contains("ProviderStatusDto"),
            "DTO types must be in the bindings"
        );
    }
}
