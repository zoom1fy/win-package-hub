//! `win-package-hub-helper.exe`: thin entry point around the library server loop.
//!
//! Exit codes: 0 — clean shutdown, idle timeout, external shutdown or client
//! lost during a job; 1 — fatal server error; 2 — invalid command line.

use std::process::ExitCode;
use std::sync::Arc;

use wingui_core::PackageProvider;
use wingui_helper::{parse_args, run_server, ConfigError, USAGE};
use wingui_winget::WingetProvider;

fn main() -> ExitCode {
    let config = match parse_args(std::env::args().skip(1)) {
        Ok(config) => config,
        Err(ConfigError::HelpRequested) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(err) => {
            eprintln!("[win-package-hub-helper] {err}");
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("[win-package-hub-helper] failed to start Tokio runtime: {err}");
            return ExitCode::FAILURE;
        }
    };

    runtime.block_on(async move {
        // `WingetProvider::new()` is lazy: it does not touch COM or the file
        // system. Provider initialization errors surface as job errors in
        // `Finished`/`Error` frames, never at startup.
        let provider: Arc<dyn PackageProvider> = Arc::new(WingetProvider::new());
        match run_server(config, provider, shutdown_signal()).await {
            Ok(exit) => {
                eprintln!("[win-package-hub-helper] stopped ({exit:?})");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("[win-package-hub-helper] fatal: {err}");
                ExitCode::FAILURE
            }
        }
    })
}

/// Ctrl+C in an attached console stops the helper. When the helper is
/// launched through `ShellExecuteExW runas` with a hidden window there is no
/// console; `ClientMsg::Shutdown`, the idle timeout and the external
/// shutdown future still terminate the server. If the handler cannot be
/// installed, wait forever: the other stop conditions remain active.
async fn shutdown_signal() {
    if let Err(err) = tokio::signal::ctrl_c().await {
        eprintln!("[win-package-hub-helper] failed to listen for Ctrl+C: {err}");
        std::future::pending::<()>().await;
    }
}
