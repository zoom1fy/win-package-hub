//! Live read-only smoke test against the installed winget COM server.
//!
//! Ignored by default because it needs Desktop App Installer (winget) on the machine.
//! Run with:
//! `cargo test -p wingui-winget --test live -- --ignored --nocapture`

use std::fs;
use std::path::PathBuf;
use wingui_winget::WingetClient;

const WINMD_NAME: &str = "Microsoft.Management.Deployment.winmd";
const WINMD_REL: &str = "third_party/microsoft.windowspackagemanager.cominterop.1.29.380/Microsoft.Management.Deployment.winmd";

/// COM needs the WinMD next to the executable for Metadata-Based Marshaling.
fn ensure_winmd_next_to_test_exe() -> Result<(), Box<dyn std::error::Error>> {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(WINMD_REL);
    let exe = std::env::current_exe()?;
    let exe_dir = exe
        .parent()
        .ok_or("test executable has no parent directory")?;
    let destination = exe_dir.join(WINMD_NAME);
    let source_bytes = fs::read(&source)?;
    let up_to_date = fs::read(&destination)
        .map(|existing| existing == source_bytes)
        .unwrap_or(false);
    if !up_to_date {
        fs::copy(&source, &destination)?;
    }
    Ok(())
}

#[test]
#[ignore = "requires installed winget; copies WinMD next to the test executable"]
fn live_read_smoke() {
    ensure_winmd_next_to_test_exe().expect("copy WinMD next to test exe");

    let client = WingetClient::new().expect("activate winget COM server");

    let version = client.version().expect("version");
    assert!(!version.is_empty(), "version must not be empty");
    println!("winget version: {version}");

    let sources = client.list_sources().expect("list sources");
    assert!(!sources.is_empty(), "at least one source expected");
    println!("sources: {}", sources.len());
    for source in &sources {
        println!(
            "  {} ({}): kind={}, trusted={}, explicit={}, agreements={} accepted={}",
            source.name,
            source.id,
            source.kind,
            source.trusted,
            source.explicit,
            source.agreements.len(),
            source.agreements_accepted
        );
    }

    let search = client.search("git", 5).expect("search git");
    assert!(!search.items.is_empty(), "search git must return hits");
    assert!(search.items.len() <= 5, "search must respect the limit");
    println!(
        "search git: {} hits, limit_exceeded={}",
        search.items.len(),
        search.limit_exceeded
    );

    let installed = client.installed(5).expect("installed");
    assert!(!installed.items.is_empty(), "installed must not be empty");
    assert!(
        installed.items.len() <= 5,
        "installed must respect the limit"
    );
    println!(
        "installed: {} hits, limit_exceeded={}",
        installed.items.len(),
        installed.limit_exceeded
    );

    let upgrades = client.upgrades().expect("upgrades");
    println!("upgrades: {}", upgrades.items.len());
}
