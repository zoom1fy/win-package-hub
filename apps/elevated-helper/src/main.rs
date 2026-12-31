//! `wingui-helper.exe`: thin entry point around the library server loop.
//!
//! Exit codes: 0 — clean shutdown or idle timeout; 1 — fatal server error;
//! 2 — invalid command line.

use std::process::ExitCode;

use wingui_helper::{parse_args, run_server, ConfigError, USAGE};

fn main() -> ExitCode {
    let config = match parse_args(std::env::args().skip(1)) {
        Ok(config) => config,
        Err(ConfigError::HelpRequested) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(err) => {
            eprintln!("[wingui-helper] {err}");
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
            eprintln!("[wingui-helper] failed to start Tokio runtime: {err}");
            return ExitCode::FAILURE;
        }
    };

    runtime.block_on(async move {
        match run_server(config, shutdown_signal()).await {
            Ok(exit) => {
                eprintln!("[wingui-helper] stopped ({exit:?})");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("[wingui-helper] fatal: {err}");
                ExitCode::FAILURE
            }
        }
    })
}

/// Ctrl+C in the attached console stops the helper in the spike. If the
/// handler cannot be installed, wait forever: idle timeout and
/// `ClientMsg::Shutdown` still terminate the server.
async fn shutdown_signal() {
    if let Err(err) = tokio::signal::ctrl_c().await {
        eprintln!("[wingui-helper] failed to listen for Ctrl+C: {err}");
        std::future::pending::<()>().await;
    }
}
