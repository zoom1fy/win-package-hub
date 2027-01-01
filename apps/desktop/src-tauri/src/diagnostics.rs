//! Diagnostics collection and report rendering (`get_diagnostics`, `export_diagnostics`).
//!
//! Collection is best-effort: every step records a warning on failure and the command still
//! returns the partial snapshot. The human-readable report is UTF-8 text built from the
//! structured [`DiagnosticsDto`]; it contains no credentials (settings have none), masks
//! obvious token/password assignments in the application log tail, and limits the tail to
//! the last ~16 KiB / 200 lines.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use chrono::Utc;
use wingui_runtime::{AppService, HistoryQuery, JobStateFilter};

use crate::bootstrap::{app_logs_dir, RuntimeMode};
use crate::ipc::{
    DiagnosticsDto, DiagnosticsFailureDto, HelperStateDto, ProviderSnapshotDto, SettingsDto,
};

/// Maximum number of bytes taken from the newest application log file.
pub const APP_LOG_TAIL_BYTES: usize = 16 * 1024;
/// Maximum number of trailing lines taken from the application log tail.
pub const APP_LOG_TAIL_LINES: usize = 200;
/// Maximum number of recent failed/interrupted history entries included.
pub const RECENT_FAILURES_LIMIT: u32 = 20;

/// Collects the complete diagnostics snapshot. Never fails: partial collection problems are
/// appended to `warnings`.
pub async fn collect_diagnostics(
    svc: &AppService,
    data_dir: &Path,
    runtime_mode: RuntimeMode,
) -> DiagnosticsDto {
    let mut warnings = Vec::new();
    let snapshot = svc.snapshot();
    let active_jobs = snapshot.active_jobs.len();
    let settings = snapshot.settings;
    let settings_dto: SettingsDto = settings.into();
    let providers: Vec<ProviderSnapshotDto> =
        snapshot.providers.into_iter().map(Into::into).collect();
    let helper_state: HelperStateDto = snapshot.helper_state.into();
    let settings_load_warning = svc.settings_load_warning();

    let db_schema_version = match svc.history_schema_version() {
        Ok(version) => Some(version),
        Err(error) => {
            warnings.push(format!("history schema version: {error}"));
            None
        }
    };

    let log_dir = app_logs_dir(data_dir);
    let job_log_dir = svc.config().log_dir.clone();
    let log_paths = match list_app_log_files(&log_dir) {
        Ok(paths) => paths,
        Err(error) => {
            warnings.push(format!("list application logs: {error}"));
            Vec::new()
        }
    };
    let log_files: Vec<String> = log_paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    let app_log_tail = match log_paths.first() {
        Some(path) => match read_utf8_tail(path, APP_LOG_TAIL_BYTES) {
            Ok(text) => {
                let text = last_lines(&text, APP_LOG_TAIL_LINES);
                redact_sensitive_text(&text)
            }
            Err(error) => {
                warnings.push(format!("read application log tail: {error}"));
                String::new()
            }
        },
        None => String::new(),
    };

    let recent_failures = collect_recent_failures(svc, &mut warnings).await;

    let mut diagnostics = DiagnosticsDto {
        generated_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
        os: os_description(),
        runtime_mode: runtime_mode.as_str().to_owned(),
        data_dir: data_dir.to_string_lossy().into_owned(),
        log_dir: log_dir.to_string_lossy().into_owned(),
        job_log_dir: job_log_dir.to_string_lossy().into_owned(),
        log_files,
        db_schema_version,
        settings: settings_dto,
        providers,
        helper_state,
        settings_load_warning,
        active_jobs,
        recent_failures,
        warnings,
        app_log_tail,
        text: String::new(),
    };
    diagnostics.text = render_diagnostics_text(&diagnostics);
    diagnostics
}

async fn collect_recent_failures(
    svc: &AppService,
    warnings: &mut Vec<String>,
) -> Vec<DiagnosticsFailureDto> {
    let mut items = Vec::new();
    for (label, state) in [
        ("failed", JobStateFilter::Failed),
        ("interrupted", JobStateFilter::Interrupted),
    ] {
        let query = HistoryQuery {
            limit: RECENT_FAILURES_LIMIT,
            state: Some(state),
            ..HistoryQuery::default()
        };
        match svc.list_history(query).await {
            Ok(page) => items.extend(page.items),
            Err(error) => warnings.push(format!("history ({label}): {error}")),
        }
    }
    items.sort_by(|left, right| {
        right
            .created_at
            .cmp(&left.created_at)
            .then_with(|| right.id.to_string().cmp(&left.id.to_string()))
    });
    items.truncate(RECENT_FAILURES_LIMIT as usize);
    items.iter().map(DiagnosticsFailureDto::from).collect()
}

/// Lists application log files in `log_dir` (`win-package-hub.log*`), newest modification first.
pub fn list_app_log_files(log_dir: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(log_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let is_app_log = name == crate::bootstrap::APP_LOG_FILE_PREFIX
            || name
                .strip_prefix(crate::bootstrap::APP_LOG_FILE_PREFIX)
                .is_some_and(|rest| rest.starts_with('.'));
        if !is_app_log {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if !metadata.is_file() {
            continue;
        }
        let modified = metadata.modified().unwrap_or(std::time::UNIX_EPOCH);
        files.push((modified, path));
    }
    files.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    Ok(files.into_iter().map(|(_, path)| path).collect())
}

/// Reads at most the last `max_bytes` of a UTF-8 text file, starting on a character boundary
/// and dropping a partially cut first line when the file was truncated.
pub fn read_utf8_tail(path: &Path, max_bytes: usize) -> io::Result<String> {
    let mut file = File::open(path)?;
    if max_bytes == 0 {
        return Ok(String::new());
    }
    let len = file.metadata()?.len();
    let start = len.saturating_sub(max_bytes as u64);
    file.seek(SeekFrom::Start(start))?;
    let mut data = Vec::new();
    file.take(max_bytes as u64).read_to_end(&mut data)?;
    let mut begin = 0;
    while begin < data.len() && (data[begin] & 0b1100_0000) == 0b1000_0000 {
        begin += 1;
    }
    let mut text = String::from_utf8_lossy(&data[begin..]).into_owned();
    if start > 0 {
        if let Some(newline) = text.find('\n') {
            text.drain(..=newline);
        }
    }
    Ok(text)
}

fn last_lines(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

/// Masks simple `token=...`, `password: ...`, `secret=...`, `api_key=...` and
/// `authorization: ...` assignments in a log tail. Best-effort only; application logs never
/// intentionally log credentials.
pub fn redact_sensitive_text(text: &str) -> String {
    text.lines()
        .map(redact_sensitive_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn redact_sensitive_line(line: &str) -> String {
    const MARKERS: [&str; 9] = [
        "token=",
        "token:",
        "password=",
        "password:",
        "secret=",
        "secret:",
        "api_key=",
        "api_key:",
        "authorization:",
    ];
    let mut out = String::new();
    let mut rest = line;
    loop {
        let lower = rest.to_ascii_lowercase();
        let mut found: Option<(usize, &str)> = None;
        for marker in MARKERS {
            if let Some(position) = lower.find(marker) {
                if found.is_none_or(|(earliest, _)| position < earliest) {
                    found = Some((position, marker));
                }
            }
        }
        let Some((position, marker)) = found else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..position + marker.len()]);
        let after = &rest[position + marker.len()..];
        let trimmed = after.trim_start_matches([' ', '\t']);
        out.push_str(&after[..after.len() - trimmed.len()]);
        if trimmed.is_empty() {
            break;
        }
        let value_end = if marker == "authorization:" {
            // Header values like `Bearer <token>` span spaces; mask the rest of the line.
            trimmed.len()
        } else {
            trimmed
                .char_indices()
                .find(|(_, ch)| {
                    ch.is_whitespace() || matches!(ch, ',' | ';' | '"' | '\'' | '}' | ')')
                })
                .map(|(index, _)| index)
                .unwrap_or(trimmed.len())
        };
        if value_end == 0 {
            out.push_str(trimmed);
            break;
        }
        out.push_str("***");
        rest = &trimmed[value_end..];
    }
    out
}

/// Operating system description for diagnostics.
pub fn os_description() -> String {
    #[cfg(windows)]
    {
        let version = windows_version::OsVersion::current();
        let revision = windows_version::revision();
        let name = if windows_version::is_server() {
            "Windows Server"
        } else if version.major == 10 && version.build >= 22_000 {
            "Windows 11"
        } else if version.major == 10 {
            "Windows 10"
        } else {
            "Windows"
        };
        if revision > 0 {
            format!(
                "{name} (build {}.{}.{} rev {})",
                version.major, version.minor, version.build, revision
            )
        } else {
            format!(
                "{name} (build {}.{}.{})",
                version.major, version.minor, version.build
            )
        }
    }
    #[cfg(not(windows))]
    {
        std::env::consts::OS.to_owned()
    }
}

/// Renders the human-readable UTF-8 report stored in [`DiagnosticsDto::text`].
pub fn render_diagnostics_text(dto: &DiagnosticsDto) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "win-package-hub diagnostics");
    let _ = writeln!(out, "generated_at: {}", dto.generated_at);
    let _ = writeln!(out, "app_version: {}", dto.app_version);
    let _ = writeln!(out, "os: {}", dto.os);
    let _ = writeln!(out, "runtime_mode: {}", dto.runtime_mode);
    let _ = writeln!(out, "data_dir: {}", dto.data_dir);
    let _ = writeln!(out, "log_dir: {}", dto.log_dir);
    let _ = writeln!(out, "job_log_dir: {}", dto.job_log_dir);
    let _ = writeln!(
        out,
        "db_schema_version: {}",
        dto.db_schema_version
            .map(|version| version.to_string())
            .unwrap_or_else(|| "<unavailable>".to_owned())
    );
    let _ = writeln!(out, "active_jobs: {}", dto.active_jobs);
    if let Some(warning) = &dto.settings_load_warning {
        let _ = writeln!(out, "settings_load_warning: {warning}");
    }
    let _ = writeln!(out, "log_files:");
    if dto.log_files.is_empty() {
        let _ = writeln!(out, "  (none)");
    } else {
        for file in &dto.log_files {
            let _ = writeln!(out, "  - {file}");
        }
    }

    let _ = writeln!(out, "\n[settings]");
    let _ = writeln!(
        out,
        "{}",
        serde_json::to_string_pretty(&dto.settings).unwrap_or_else(|_| "<unavailable>".to_owned())
    );

    let _ = writeln!(out, "\n[providers]");
    if dto.providers.is_empty() {
        let _ = writeln!(out, "  (none)");
    } else {
        for provider in &dto.providers {
            let status = serde_json::to_string(&provider.status)
                .unwrap_or_else(|_| "<unavailable>".to_owned());
            let capabilities = serde_json::to_string(&provider.capabilities)
                .unwrap_or_else(|_| "<unavailable>".to_owned());
            let _ = writeln!(
                out,
                "  - {}: status={} capabilities={}",
                provider.id, status, capabilities
            );
        }
    }

    let _ = writeln!(out, "\n[helper_state]");
    let _ = writeln!(
        out,
        "{}",
        serde_json::to_string(&dto.helper_state).unwrap_or_else(|_| "<unavailable>".to_owned())
    );

    let _ = writeln!(
        out,
        "\n[recent_failures] (last {})",
        dto.recent_failures.len()
    );
    if dto.recent_failures.is_empty() {
        let _ = writeln!(out, "  (none)");
    } else {
        for failure in &dto.recent_failures {
            let action = serde_json::to_string(&failure.action).unwrap_or_else(|_| "?".to_owned());
            let state = serde_json::to_string(&failure.state).unwrap_or_else(|_| "?".to_owned());
            let target = failure
                .target
                .as_ref()
                .map(|target| format!("{}:{}", target.provider, target.id))
                .unwrap_or_else(|| "-".to_owned());
            let _ = writeln!(
                out,
                "  - id={} action={} provider={} target={} state={} error_code={} error_message={} created_at={} finished_at={}",
                failure.id,
                action,
                failure.provider,
                target,
                state,
                failure.error_code.as_deref().unwrap_or("-"),
                failure.error_message.as_deref().unwrap_or("-"),
                failure.created_at.to_rfc3339(),
                failure
                    .finished_at
                    .map(|time| time.to_rfc3339())
                    .unwrap_or_else(|| "-".to_owned()),
            );
        }
    }

    if !dto.warnings.is_empty() {
        let _ = writeln!(out, "\n[warnings]");
        for warning in &dto.warnings {
            let _ = writeln!(out, "  - {warning}");
        }
    }

    let _ = writeln!(out, "\n[app_log_tail]");
    if dto.app_log_tail.is_empty() {
        let _ = writeln!(out, "  (empty)");
    } else {
        let _ = writeln!(out, "{}", dto.app_log_tail);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_sensitive_text_masks_common_assignments_only() {
        let text = "info provider ready\npassword=hunter2 token=abc next\nAuthorization: Bearer abc.def\nplain text";
        let redacted = redact_sensitive_text(text);
        assert!(!redacted.contains("hunter2"), "{redacted}");
        assert!(!redacted.contains("abc.def"), "{redacted}");
        assert!(!redacted.contains("token=abc"), "{redacted}");
        assert!(redacted.contains("password=***"), "{redacted}");
        assert!(redacted.contains("token=***"), "{redacted}");
        assert!(redacted.contains("Authorization: ***"), "{redacted}");
        assert!(redacted.contains("plain text"), "{redacted}");
        assert!(redacted.contains("info provider ready"), "{redacted}");
    }

    #[test]
    fn read_utf8_tail_returns_valid_suffix() {
        let dir = wingui_testkit::tempdir();
        let path = dir.path().join("app.log");
        std::fs::write(&path, "first line\nвторой\nтретий\n").unwrap();
        let full = read_utf8_tail(&path, 1024).unwrap();
        assert_eq!(full, "first line\nвторой\nтретий\n");
        let tail = read_utf8_tail(&path, 5).unwrap();
        assert!(tail.len() <= 5);
        assert!(!tail.contains('\u{FFFD}'), "{tail:?}");
        assert_eq!(read_utf8_tail(&path, 0).unwrap(), "");
        assert_eq!(last_lines("a\nb\nc", 2), "b\nc");
    }

    #[test]
    fn os_description_is_not_empty() {
        let description = os_description();
        assert!(!description.trim().is_empty());
        assert!(description.contains("Windows") || description.contains(std::env::consts::OS));
    }
}
