//! Operation context, progress events, logging and outcomes.

use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::ids::{JobId, Version};

/// Channel sender used by providers to report [`ProgressEvent`]s to the runtime.
pub type ProgressSender = mpsc::Sender<ProgressEvent>;

/// Context passed by value to every mutating provider operation.
///
/// * `job_id` — job that owns the operation (also used by providers as correlation data);
/// * `cancel` — cancelled by the runtime to request cooperative cancellation; providers
///   must check it between steps and return [`crate::ProviderError::Cancelled`];
/// * `progress` — bounded channel of raw progress events (the runtime coalesces them to
///   roughly 10 Hz, providers should send events without artificial throttling);
/// * `log` — structured log sink (job log file, memory buffer, etc.).
#[derive(Clone)]
pub struct OpCtx {
    /// Job that owns the operation.
    pub job_id: JobId,
    /// Cooperative cancellation token.
    pub cancel: CancellationToken,
    /// Progress event channel. A closed receiver must not fail the operation.
    pub progress: ProgressSender,
    /// Log sink for stdout/stderr/system lines.
    pub log: LogSink,
}

impl OpCtx {
    /// Creates an operation context from its parts.
    pub fn new(
        job_id: JobId,
        cancel: CancellationToken,
        progress: ProgressSender,
        log: LogSink,
    ) -> Self {
        Self {
            job_id,
            cancel,
            progress,
            log,
        }
    }

    /// Returns `true` once cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Sends a progress event, ignoring a closed receiver (the job may already be gone).
    ///
    /// Returns `true` if the event was delivered to the channel. The send awaits channel
    /// capacity, so callers that need to react to cancellation while blocked should
    /// `tokio::select!` on [`OpCtx::cancel`] themselves.
    pub async fn emit(&self, event: ProgressEvent) -> bool {
        self.progress.send(event).await.is_ok()
    }

    /// Convenience wrapper emitting `ProgressEvent::Phase(phase)`.
    pub async fn emit_phase(&self, phase: Phase) -> bool {
        self.emit(ProgressEvent::Phase(phase)).await
    }
}

impl fmt::Debug for OpCtx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpCtx")
            .field("job_id", &self.job_id)
            .field("cancelled", &self.cancel.is_cancelled())
            .field("progress_closed", &self.progress.is_closed())
            .field("log", &self.log)
            .finish()
    }
}

/// Coarse stage of an operation, emitted as [`ProgressEvent::Phase`].
///
/// The stages are shared by install, upgrade and uninstall operations: `Installing`
/// covers running the installer/uninstaller or applying the change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Resolving the package/version and preparing the operation.
    Preparing,
    /// Downloading the installer payload (or reading export data).
    Downloading,
    /// Running the installer/uninstaller or applying the change.
    Installing,
    /// Post-install finalization (registration, cleanup, flushing logs).
    Finalizing,
}

/// Raw progress event emitted by a provider through [`OpCtx::progress`].
///
/// Serialized adjacently tagged: `kind` is the event name (`phase`, `download`,
/// `install`, `message`) and `data` is its payload. For example:
/// `{"kind":"phase","data":"downloading"}`,
/// `{"kind":"download","data":{"bytes":1024,"total":4096,"fraction":0.25}}`,
/// `{"kind":"install","data":{"fraction":0.5}}`,
/// `{"kind":"message","data":"Waiting for installer"}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum ProgressEvent {
    /// Operation moved to a new coarse phase.
    Phase(Phase),
    /// Download progress: bytes downloaded, optional total and normalized fraction `0.0..=1.0`.
    Download {
        /// Bytes downloaded so far.
        bytes: u64,
        /// Total bytes to download, when known.
        total: Option<u64>,
        /// Normalized progress `0.0..=1.0`, when known.
        fraction: Option<f32>,
    },
    /// Installation progress: normalized fraction `0.0..=1.0`, when known.
    Install {
        /// Normalized progress `0.0..=1.0`, when known.
        fraction: Option<f32>,
    },
    /// Verbose status message suitable for the UI activity card.
    Message(String),
}

impl ProgressEvent {
    /// Builds a `Download` event, deriving a clamped fraction when `total` is known and positive.
    pub fn download(bytes: u64, total: Option<u64>) -> Self {
        let fraction = total
            .filter(|total| *total > 0)
            .map(|total| (bytes as f32 / total as f32).clamp(0.0, 1.0));
        Self::Download {
            bytes,
            total,
            fraction,
        }
    }

    /// Builds an `Install` event with a clamped fraction (if any).
    pub fn install(fraction: Option<f32>) -> Self {
        Self::Install {
            fraction: fraction.map(|value| value.clamp(0.0, 1.0)),
        }
    }

    /// Builds a `Message` event.
    pub fn message(text: impl Into<String>) -> Self {
        Self::Message(text.into())
    }
}

/// Stream a log line belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogStream {
    /// Standard output of a backend process (e.g. winget CLI).
    Stdout,
    /// Standard error of a backend process.
    Stderr,
    /// Messages generated by the provider/runtime itself.
    System,
}

impl LogStream {
    /// Stable lowercase name (`"stdout"`, `"stderr"`, `"system"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
            Self::System => "system",
        }
    }
}

impl fmt::Display for LogStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Backend trait for log destinations. Implementations must be cheap to call from
/// provider tasks and safe to share across threads.
///
/// Core does not write files or emit events; the runtime supplies a file/stream-backed
/// writer, while [`NoopLog`] and [`MemoryLog`] are provided for tests and diagnostics.
pub trait LogWriter: Send + Sync + 'static {
    /// Writes one logical log line (without trailing line terminator).
    fn write_line(&self, stream: LogStream, line: &str);
}

/// Cloneable, type-erased log handle passed to providers inside [`OpCtx`].
///
/// Cloning shares the same underlying writer. Trailing `\r`/`\n` characters passed to
/// [`LogSink::line`] are stripped, so sinks control line formatting.
#[derive(Clone)]
pub struct LogSink {
    writer: Arc<dyn LogWriter>,
}

impl LogSink {
    /// Wraps a concrete writer into a shared sink.
    pub fn new(writer: impl LogWriter) -> Self {
        Self {
            writer: Arc::new(writer),
        }
    }

    /// Wraps an already shared writer (for example a `MemoryLog` kept by a test).
    pub fn from_writer(writer: Arc<dyn LogWriter>) -> Self {
        Self { writer }
    }

    /// Creates a sink that discards everything.
    pub fn noop() -> Self {
        Self::new(NoopLog)
    }

    /// Writes one logical line. Trailing `\r`/`\n` characters are stripped; embedded
    /// newlines are passed through unchanged (use [`str::lines`] with [`LogSink::lines`]
    /// to split multi-line text).
    pub fn line(&self, stream: LogStream, line: &str) {
        self.writer
            .write_line(stream, line.trim_end_matches(['\r', '\n']));
    }

    /// Writes several lines to one stream.
    pub fn lines<I, S>(&self, stream: LogStream, lines: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for line in lines {
            self.line(stream, line.as_ref());
        }
    }
}

impl Default for LogSink {
    fn default() -> Self {
        Self::noop()
    }
}

impl fmt::Debug for LogSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LogSink").finish_non_exhaustive()
    }
}

/// A [`LogWriter`] that discards all lines.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopLog;

impl LogWriter for NoopLog {
    fn write_line(&self, _stream: LogStream, _line: &str) {}
}

/// Default number of lines kept by [`MemoryLog::default`] (oldest lines are evicted).
pub const DEFAULT_LOG_LINES: usize = 10_000;

/// One captured log line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogLine {
    /// Stream the line came from.
    pub stream: LogStream,
    /// Line text without trailing line terminator.
    pub text: String,
}

#[derive(Debug, Default)]
struct MemoryLogState {
    lines: VecDeque<LogLine>,
    dropped: usize,
}

/// In-memory [`LogWriter`] with a bounded number of lines (default [`DEFAULT_LOG_LINES`]).
///
/// When the capacity is exceeded the oldest line is evicted and counted in
/// [`MemoryLog::dropped`]. Intended for tests and lightweight diagnostics; the runtime's
/// real job logs live in files.
#[derive(Debug)]
pub struct MemoryLog {
    inner: Mutex<MemoryLogState>,
    max_lines: usize,
}

impl MemoryLog {
    /// Creates a log that keeps at most `max_lines` most recent lines (`0` keeps none).
    pub fn new(max_lines: usize) -> Self {
        Self {
            inner: Mutex::new(MemoryLogState::default()),
            max_lines,
        }
    }

    /// Maximum number of lines kept.
    pub fn capacity(&self) -> usize {
        self.max_lines
    }

    /// Number of lines currently stored.
    pub fn len(&self) -> usize {
        self.lock().lines.len()
    }

    /// `true` when no lines are stored.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Number of lines evicted (or skipped because capacity is `0`) since creation or
    /// the last [`MemoryLog::clear`].
    pub fn dropped(&self) -> usize {
        self.lock().dropped
    }

    /// Returns a snapshot of the stored lines, oldest first.
    pub fn lines(&self) -> Vec<LogLine> {
        self.lock().lines.iter().cloned().collect()
    }

    /// Removes all stored lines and resets the dropped counter.
    pub fn clear(&self) {
        let mut state = self.lock();
        state.lines.clear();
        state.dropped = 0;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, MemoryLogState> {
        // A panic while holding the lock only affects the log buffer; recover the guard.
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Default for MemoryLog {
    fn default() -> Self {
        Self::new(DEFAULT_LOG_LINES)
    }
}

impl LogWriter for MemoryLog {
    fn write_line(&self, stream: LogStream, line: &str) {
        let mut state = self.lock();
        if self.max_lines == 0 {
            state.dropped += 1;
            return;
        }
        if state.lines.len() >= self.max_lines {
            state.lines.pop_front();
            state.dropped += 1;
        }
        state.lines.push_back(LogLine {
            stream,
            text: line.to_owned(),
        });
    }
}

/// Result of a successful mutating provider operation (install, uninstall, upgrade, pin,
/// export/import).
///
/// One shape covers all operations:
/// * install/upgrade — `installed_version` is the version present after the operation;
///   `already_satisfied` is `true` when nothing had to be changed (requested version was
///   already installed, or the package was already absent for uninstall);
/// * uninstall — `installed_version` is `None`;
/// * pin/export/import — typically only `message` is set (for example `"pinned to 2.47.1"`);
/// * `reboot_required` is set when the backend reports that a reboot is needed to finish.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpOutcome {
    /// Version installed after the operation, when applicable and known.
    pub installed_version: Option<Version>,
    /// Backend reports that a system reboot is required to complete the operation.
    pub reboot_required: bool,
    /// Operation succeeded without changing anything because the goal was already met.
    pub already_satisfied: bool,
    /// Optional human-readable note (pin target, export summary, etc.).
    pub message: Option<String>,
}

impl OpOutcome {
    /// Successful outcome with no extra information.
    pub fn success() -> Self {
        Self::default()
    }

    /// Successful install/upgrade that left `version` installed.
    pub fn installed(version: Version) -> Self {
        Self {
            installed_version: Some(version),
            ..Self::default()
        }
    }

    /// Successful no-op because the desired state already holds.
    pub fn already_satisfied() -> Self {
        Self {
            already_satisfied: true,
            ..Self::default()
        }
    }

    /// Sets `installed_version` (builder style).
    pub fn with_installed_version(mut self, version: Version) -> Self {
        self.installed_version = Some(version);
        self
    }

    /// Sets `reboot_required` (builder style).
    pub fn with_reboot_required(mut self, reboot_required: bool) -> Self {
        self.reboot_required = reboot_required;
        self
    }

    /// Sets `message` (builder style).
    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_and_progress_event_serde() {
        assert_eq!(
            serde_json::to_string(&Phase::Downloading).unwrap(),
            "\"downloading\""
        );
        assert_eq!(
            serde_json::to_string(&Phase::Preparing).unwrap(),
            "\"preparing\""
        );
        assert_eq!(
            serde_json::to_string(&Phase::Installing).unwrap(),
            "\"installing\""
        );
        assert_eq!(
            serde_json::to_string(&Phase::Finalizing).unwrap(),
            "\"finalizing\""
        );

        let events = [
            (
                ProgressEvent::Phase(Phase::Downloading),
                serde_json::json!({"kind": "phase", "data": "downloading"}),
            ),
            (
                ProgressEvent::Download {
                    bytes: 1024,
                    total: Some(4096),
                    fraction: Some(0.25),
                },
                serde_json::json!({
                    "kind": "download",
                    "data": {"bytes": 1024, "total": 4096, "fraction": 0.25}
                }),
            ),
            (
                ProgressEvent::Install { fraction: None },
                serde_json::json!({"kind": "install", "data": {"fraction": null}}),
            ),
            (
                ProgressEvent::message("Waiting for installer"),
                serde_json::json!({"kind": "message", "data": "Waiting for installer"}),
            ),
        ];
        for (event, expected) in events {
            let json = serde_json::to_value(&event).unwrap();
            assert_eq!(json, expected);
            let back: ProgressEvent = serde_json::from_value(json).unwrap();
            assert_eq!(back, event);
        }
    }

    #[test]
    fn progress_event_constructors() {
        assert_eq!(
            ProgressEvent::download(512, Some(2048)),
            ProgressEvent::Download {
                bytes: 512,
                total: Some(2048),
                fraction: Some(0.25),
            }
        );
        assert_eq!(
            ProgressEvent::download(10, None),
            ProgressEvent::Download {
                bytes: 10,
                total: None,
                fraction: None,
            }
        );
        // Zero total does not produce NaN/inf fractions.
        assert_eq!(
            ProgressEvent::download(10, Some(0)),
            ProgressEvent::Download {
                bytes: 10,
                total: Some(0),
                fraction: None,
            }
        );
        // Fraction is clamped to 0..=1.
        let over = ProgressEvent::download(300, Some(100));
        assert!(matches!(
            over,
            ProgressEvent::Download {
                fraction: Some(fraction),
                ..
            } if fraction == 1.0
        ));
        assert_eq!(
            ProgressEvent::install(Some(1.5)),
            ProgressEvent::Install {
                fraction: Some(1.0)
            }
        );
        assert_eq!(
            ProgressEvent::install(Some(-0.5)),
            ProgressEvent::Install {
                fraction: Some(0.0)
            }
        );
        assert_eq!(
            ProgressEvent::install(None),
            ProgressEvent::Install { fraction: None }
        );
        assert_eq!(
            ProgressEvent::message(String::from("hi")),
            ProgressEvent::Message("hi".into())
        );
    }

    #[test]
    fn log_stream_display_and_serde() {
        for (stream, name) in [
            (LogStream::Stdout, "stdout"),
            (LogStream::Stderr, "stderr"),
            (LogStream::System, "system"),
        ] {
            assert_eq!(stream.to_string(), name);
            assert_eq!(stream.as_str(), name);
            let json = serde_json::to_string(&stream).unwrap();
            assert_eq!(json, format!("\"{name}\""));
            let back: LogStream = serde_json::from_str(&json).unwrap();
            assert_eq!(back, stream);
        }
    }

    #[test]
    fn noop_and_default_sink_discard() {
        let sink = LogSink::noop();
        sink.line(LogStream::Stdout, "ignored");
        sink.lines(LogStream::Stderr, ["a", "b"]);
        let default = LogSink::default();
        default.line(LogStream::System, "ignored too");
        assert!(!format!("{sink:?}").is_empty());

        let memory = MemoryLog::default();
        assert_eq!(memory.capacity(), DEFAULT_LOG_LINES);
        assert_eq!(memory.capacity(), 10_000);
        assert_eq!(memory.len(), 0);
        assert!(memory.is_empty());
        assert_eq!(memory.dropped(), 0);
        assert!(memory.lines().is_empty());
        memory.clear();
    }

    #[test]
    fn memory_log_captures_streams_and_strips_line_endings() {
        let log = Arc::new(MemoryLog::new(10));
        let sink = LogSink::from_writer(log.clone());
        let cloned = sink.clone();

        sink.line(LogStream::Stdout, "first\r\n");
        cloned.lines(LogStream::Stderr, ["second\n", "third"]);
        sink.line(LogStream::System, "fourth\r");

        let lines = log.lines();
        assert_eq!(lines.len(), 4);
        assert_eq!(
            lines[0],
            LogLine {
                stream: LogStream::Stdout,
                text: "first".into(),
            }
        );
        assert_eq!(
            lines[1],
            LogLine {
                stream: LogStream::Stderr,
                text: "second".into(),
            }
        );
        assert_eq!(lines[2].stream, LogStream::Stderr);
        assert_eq!(lines[2].text, "third");
        assert_eq!(lines[3].stream, LogStream::System);
        assert_eq!(lines[3].text, "fourth");
        assert_eq!(log.len(), 4);
        assert!(!log.is_empty());
        assert_eq!(log.dropped(), 0);

        let json = serde_json::to_string(&lines[0]).unwrap();
        let back: LogLine = serde_json::from_str(&json).unwrap();
        assert_eq!(back, lines[0]);
    }

    #[test]
    fn memory_log_evicts_oldest_lines_and_counts_drops() {
        let shared = Arc::new(MemoryLog::new(3));
        let sink = LogSink::from_writer(shared.clone());
        sink.lines(LogStream::System, ["1", "2", "3", "4", "5"]);
        assert_eq!(shared.len(), 3);
        assert_eq!(shared.dropped(), 2);
        let texts: Vec<String> = shared.lines().into_iter().map(|line| line.text).collect();
        assert_eq!(texts, ["3", "4", "5"]);

        shared.clear();
        assert!(shared.is_empty());
        assert_eq!(shared.dropped(), 0);

        // Zero capacity keeps nothing and counts every line as dropped.
        let zero = Arc::new(MemoryLog::new(0));
        let sink = LogSink::from_writer(zero.clone());
        sink.lines(LogStream::Stdout, ["a", "b"]);
        assert!(zero.is_empty());
        assert_eq!(zero.dropped(), 2);
        assert_eq!(zero.capacity(), 0);
    }

    #[tokio::test]
    async fn op_ctx_emits_progress_and_observes_cancellation() {
        let (tx, mut rx) = mpsc::channel(4);
        let cancel = CancellationToken::new();
        let ctx = OpCtx::new(JobId::new_v7(), cancel.clone(), tx, LogSink::noop());
        assert!(!ctx.is_cancelled());
        assert!(!format!("{ctx:?}").is_empty());

        assert!(ctx.emit_phase(Phase::Preparing).await);
        assert!(ctx.emit(ProgressEvent::install(Some(0.5))).await);
        assert_eq!(
            rx.recv().await,
            Some(ProgressEvent::Phase(Phase::Preparing))
        );
        assert_eq!(
            rx.recv().await,
            Some(ProgressEvent::Install {
                fraction: Some(0.5)
            })
        );

        cancel.cancel();
        assert!(ctx.is_cancelled());
        assert!(ctx.cancel.is_cancelled());

        // Dropping the receiver makes emit a harmless `false`.
        drop(rx);
        assert!(
            !ctx.emit(ProgressEvent::Message("nobody listens".into()))
                .await
        );
        assert!(!ctx.emit_phase(Phase::Finalizing).await);
    }

    #[test]
    fn op_outcome_helpers_and_serde() {
        assert_eq!(OpOutcome::success(), OpOutcome::default());
        assert_eq!(OpOutcome::success().installed_version, None);

        let installed = OpOutcome::installed(Version::new("2.47.1"));
        assert_eq!(installed.installed_version, Some(Version::new("2.47.1")));
        assert!(!installed.already_satisfied);
        assert!(!installed.reboot_required);

        let satisfied = OpOutcome::already_satisfied();
        assert!(satisfied.already_satisfied);
        assert_eq!(satisfied.installed_version, None);

        let full = OpOutcome::success()
            .with_installed_version(Version::new("1.0"))
            .with_reboot_required(true)
            .with_message("installed");
        assert_eq!(full.installed_version, Some(Version::new("1.0")));
        assert!(full.reboot_required);
        assert_eq!(full.message.as_deref(), Some("installed"));

        let json = serde_json::to_value(&full).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "installed_version": "1.0",
                "reboot_required": true,
                "already_satisfied": false,
                "message": "installed"
            })
        );
        let back: OpOutcome = serde_json::from_value(json).unwrap();
        assert_eq!(back, full);
    }
}
