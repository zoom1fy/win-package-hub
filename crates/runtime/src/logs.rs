//! Per-job log files (`<log_dir>/<job_id>.log`).
//!
//! Providers receive a [`wingui_core::LogSink`] backed by a [`JobLogHandle`] inside
//! their [`wingui_core::OpCtx`]. Every line is written as
//! `<RFC 3339 UTC millis> [<stream>] <text>` and flushed immediately, so the UI can poll
//! `get_job_log` while a job is still running. Logs are not sent through the event bus.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use wingui_core::{JobId, LogSink, LogStream, LogWriter, Timestamp};

use crate::error::AppError;

/// Directory-backed store of job log files.
///
/// Cloning is cheap (the directory path is shared); methods are synchronous and
/// thread-safe.
#[derive(Debug, Clone)]
pub struct LogStore {
    dir: PathBuf,
}

impl LogStore {
    /// Opens (creating if necessary) the directory that holds job log files.
    pub fn new(dir: impl Into<PathBuf>) -> Result<Self, AppError> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    /// Directory that holds job log files.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Path of the log file of `job_id` (whether or not the file exists yet).
    pub fn job_log_path(&self, job_id: &JobId) -> PathBuf {
        self.dir.join(format!("{job_id}.log"))
    }

    /// Creates (or truncates) the log file for `job_id` and returns a cloneable writer
    /// handle suitable for [`wingui_core::LogSink::new`].
    pub fn create_job_log(&self, job_id: &JobId) -> Result<JobLogHandle, AppError> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.job_log_path(job_id);
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)?;
        Ok(JobLogHandle {
            inner: Arc::new(JobLogInner {
                file: Mutex::new(file),
                path,
            }),
        })
    }

    /// Reads the log of `job_id`.
    ///
    /// * missing file → `Ok("")` (a job that never started has no log; not an error);
    /// * `max_bytes = None` → the whole file;
    /// * `max_bytes = Some(n)` → the last `n` bytes only (reads just that tail from disk,
    ///   never the whole file). If the cut lands inside a multi-byte UTF-8 character,
    ///   leading continuation bytes are skipped and the remainder is decoded lossily, so
    ///   the result is always valid UTF-8 and never panics.
    pub fn read_tail(&self, job_id: &JobId, max_bytes: Option<usize>) -> Result<String, AppError> {
        let path = self.job_log_path(job_id);
        let mut file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(String::new()),
            Err(error) => return Err(AppError::Io(error)),
        };
        let Some(max) = max_bytes else {
            let mut data = Vec::new();
            file.read_to_end(&mut data)?;
            return Ok(String::from_utf8_lossy(&data).into_owned());
        };
        if max == 0 {
            return Ok(String::new());
        }
        // Seek to `len - max` and read only that tail, never the whole file.
        let len = file.metadata()?.len();
        let want = max as u64;
        let start = len.saturating_sub(want);
        file.seek(SeekFrom::Start(start))?;
        let mut data = Vec::new();
        file.take(want).read_to_end(&mut data)?;
        Ok(decode_tail_from_boundary(&data))
    }

    /// Deletes job log files whose last modification time is older than
    /// `retention_days` days. Returns the number of deleted files.
    ///
    /// This method has no knowledge of active jobs; callers that prune while jobs can be
    /// running (the application facade) must use [`LogStore::prune_excluding`] and pass the
    /// ids of active jobs so their logs are never touched.
    pub fn prune(&self, retention_days: u32) -> Result<usize, AppError> {
        self.prune_excluding(retention_days, &HashSet::new())
    }

    /// Like [`LogStore::prune`], but never deletes log files whose job id is in `excluded`
    /// (active/unfinished jobs). Returns the number of deleted files.
    pub fn prune_excluding(
        &self,
        retention_days: u32,
        excluded: &HashSet<JobId>,
    ) -> Result<usize, AppError> {
        let days = i64::from(retention_days.max(1));
        let cutoff = Utc::now() - chrono::Duration::days(days);
        self.prune_before_excluding(cutoff, excluded)
    }

    /// Deletes job log files last modified before `cutoff`. Returns the number of
    /// deleted files. Non-`.log` entries and subdirectories are ignored; a missing log
    /// directory counts as zero files.
    ///
    /// Callers that prune while jobs can be active should prefer
    /// [`LogStore::prune_before_excluding`] so active job logs are preserved.
    pub fn prune_before(&self, cutoff: Timestamp) -> Result<usize, AppError> {
        self.prune_before_excluding(cutoff, &HashSet::new())
    }

    /// Like [`LogStore::prune_before`], but never deletes the log file of a job whose id
    /// is in `excluded`. Returns the number of deleted files.
    pub fn prune_before_excluding(
        &self,
        cutoff: Timestamp,
        excluded: &HashSet<JobId>,
    ) -> Result<usize, AppError> {
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(AppError::Io(error)),
        };
        let mut removed = 0usize;
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("log") {
                continue;
            }
            if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) {
                if let Ok(job_id) = stem.parse::<JobId>() {
                    if excluded.contains(&job_id) {
                        continue;
                    }
                }
            }
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(AppError::Io(error)),
            };
            if !metadata.is_file() {
                continue;
            }
            let modified: DateTime<Utc> = metadata.modified()?.into();
            if modified < cutoff {
                match std::fs::remove_file(&path) {
                    Ok(()) => removed += 1,
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    Err(error) => return Err(AppError::Io(error)),
                }
            }
        }
        Ok(removed)
    }

    /// Removes the log file of `job_id` if it exists. Returns `true` when a file was
    /// deleted, `false` when there was nothing to delete.
    pub fn remove_job_log(&self, job_id: &JobId) -> Result<bool, AppError> {
        match std::fs::remove_file(self.job_log_path(job_id)) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(AppError::Io(error)),
        }
    }
}

/// Decodes bytes that may start in the middle of a multi-byte UTF-8 character: leading
/// continuation bytes (`10xxxxxx`) are skipped so decoding starts on a character
/// boundary, and any remaining invalid sequences are replaced lossily.
fn decode_tail_from_boundary(data: &[u8]) -> String {
    let mut start = 0;
    while start < data.len() && (data[start] & 0b1100_0000) == 0b1000_0000 {
        start += 1;
    }
    String::from_utf8_lossy(&data[start..]).into_owned()
}

struct JobLogInner {
    file: Mutex<File>,
    path: PathBuf,
}

/// Cloneable, thread-safe [`LogWriter`] that appends timestamped lines to one job log
/// file. Clones share the same underlying file handle.
#[derive(Clone)]
pub struct JobLogHandle {
    inner: Arc<JobLogInner>,
}

impl JobLogHandle {
    /// Path of the underlying log file.
    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    /// Wraps the handle into a [`LogSink`] (shares the same file).
    pub fn sink(&self) -> LogSink {
        LogSink::new(self.clone())
    }
}

impl std::fmt::Debug for JobLogHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobLogHandle")
            .field("path", &self.inner.path)
            .finish()
    }
}

impl LogWriter for JobLogHandle {
    fn write_line(&self, stream: LogStream, line: &str) {
        let mut file = self
            .inner
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let timestamp = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let result =
            writeln!(file, "{timestamp} [{}] {line}", stream.as_str()).and_then(|()| file.flush());
        if let Err(error) = result {
            tracing::warn!(
                path = %self.inner.path.display(),
                error = %error,
                "failed to write job log line"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_tail_from_boundary_handles_utf8_boundaries() {
        let text = "первый\nвторой\nтретий\n";
        let bytes = text.as_bytes();
        // Every byte suffix, when decoded from a character boundary, is a suffix of the text.
        for cut in 1..=bytes.len() {
            let decoded = decode_tail_from_boundary(&bytes[bytes.len() - cut..]);
            assert!(decoded.len() <= cut);
            assert!(text.ends_with(&decoded), "cut={cut} decoded={decoded:?}");
            assert!(!decoded.contains('\u{FFFD}'));
        }
        assert_eq!(decode_tail_from_boundary(bytes), text);
        assert_eq!(decode_tail_from_boundary(&[]), "");
        // Invalid bytes in the middle are replaced, not fatal.
        assert!(decode_tail_from_boundary(&[0xff, 0xfe, b'a']).contains('a'));
    }
}
