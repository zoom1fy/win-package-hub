//! Gated live tests for the T3.1 provider surface that are safe to run on a real machine
//! without changing installed packages: `export` (read-only `winget export`) and the
//! `set_pin` argument/CLI plumbing is covered only by unit tests with a fake CLI runner
//! (actually pinning changes winget state and is deferred to T5.2/T3.4).
//!
//! Ignored by default. Run from the repository root:
//!
//! ```powershell
//! $env:WINGUI_TEST_WINGET = '1'
//! cargo test -p wingui-winget --test live_mutations -- --ignored --nocapture
//! ```
//!
//! Without `WINGUI_TEST_WINGET=1` every test skips itself even when `--ignored` is passed.
//! `export` only needs `winget.exe` (it does not touch COM, so the WinMD is not needed).

use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use wingui_core::{JobId, LogSink, LogStream, MemoryLog, OpCtx, PackageProvider, ProviderId};
use wingui_winget::WingetProvider;

fn live_enabled() -> bool {
    match std::env::var("WINGUI_TEST_WINGET") {
        Ok(value) if value == "1" => true,
        _ => {
            eprintln!("skipping live winget mutation test: set WINGUI_TEST_WINGET=1 to run it");
            false
        }
    }
}

fn export_ctx() -> (
    OpCtx,
    mpsc::Receiver<wingui_core::ProgressEvent>,
    Arc<MemoryLog>,
) {
    let (tx, rx) = mpsc::channel(64);
    let log = Arc::new(MemoryLog::new(20_000));
    let ctx = OpCtx::new(
        JobId::new_v7(),
        CancellationToken::new(),
        tx,
        LogSink::from_writer(log.clone()),
    );
    (ctx, rx, log)
}

fn export_output_path(log: &MemoryLog) -> Option<PathBuf> {
    let prefix = "winget export started: output=";
    log.lines().into_iter().find_map(|line| {
        if line.stream != LogStream::System {
            return None;
        }
        let rest = line.text.strip_prefix(prefix)?;
        let path = rest.split(" job_id=").next()?;
        Some(PathBuf::from(path))
    })
}

#[tokio::test]
#[ignore = "requires installed winget CLI and WINGUI_TEST_WINGET=1"]
async fn live_export_returns_sources_and_packages() {
    if !live_enabled() {
        return;
    }
    let provider = WingetProvider::new();
    assert_eq!(provider.id(), &ProviderId::new("winget").unwrap());
    let (ctx, _rx, log) = export_ctx();
    let doc = provider
        .export(ctx)
        .await
        .expect("winget export via provider");

    assert_eq!(doc.provider, ProviderId::new("winget").unwrap());
    assert_eq!(doc.format, "winget-export");

    let sources = doc
        .raw_json
        .get("Sources")
        .and_then(|value| value.as_array())
        .expect("export JSON has a Sources array");
    let mut package_count = 0usize;
    let mut sources_with_packages = 0usize;
    for source in sources {
        if let Some(packages) = source.get("Packages").and_then(|value| value.as_array()) {
            if !packages.is_empty() {
                sources_with_packages += 1;
            }
            package_count += packages.len();
        }
    }
    // Some winget export schemas also carry a top-level Packages array; accept it too.
    let top_level_packages = doc
        .raw_json
        .get("Packages")
        .and_then(|value| value.as_array())
        .map(|packages| packages.len())
        .unwrap_or(0);
    let total_packages = package_count + top_level_packages;
    println!(
        "export: {} sources ({} with packages), {} packages, log lines={}",
        sources.len(),
        sources_with_packages,
        total_packages,
        log.len()
    );
    assert!(
        !sources.is_empty(),
        "export must contain at least one source"
    );
    assert!(
        total_packages > 0,
        "export must contain at least one package on this machine"
    );

    let lines = log.lines();
    assert!(
        lines
            .iter()
            .any(|line| line.stream == LogStream::System
                && line.text.contains("winget export started")),
        "start line must be logged"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.stream == LogStream::System
                && line.text.contains("winget export finished")),
        "finish line must be logged; log tail: {:?}",
        lines
            .iter()
            .rev()
            .take(5)
            .map(|line| &line.text)
            .collect::<Vec<_>>()
    );
    let output_path =
        export_output_path(&log).expect("start log contains the temporary export path");
    assert!(
        !output_path.exists(),
        "temporary export file must be deleted: {}",
        output_path.display()
    );
    println!("export temp file removed: {}", output_path.display());
    if let Some(schema) = doc.raw_json.get("$schema").and_then(|value| value.as_str()) {
        println!("export schema: {schema}");
    }
    if let Some(version) = doc
        .raw_json
        .get("WinGetVersion")
        .and_then(|value| value.as_str())
    {
        println!("export WinGetVersion: {version}");
    }
}
