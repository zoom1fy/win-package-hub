//! `LogStore` / `JobLogHandle`: timestamped lines, tail reads across UTF-8 boundaries and
//! retention pruning.

use std::fs;

use chrono::Utc;
use wingui_core::{JobId, LogSink, LogStream};
use wingui_runtime::LogStore;
use wingui_testkit::tempdir;

fn store_in_temp() -> (LogStore, tempfile::TempDir) {
    let dir = tempdir();
    let store = LogStore::new(dir.path().join("logs").join("jobs")).unwrap();
    (store, dir)
}

#[test]
fn log_lines_are_timestamped_flushed_and_tagged_with_stream() {
    let (store, _dir) = store_in_temp();
    let job = JobId::new_v7();

    // No file yet → empty string, not an error.
    assert!(!store.job_log_path(&job).exists());
    assert_eq!(store.read_tail(&job, None).unwrap(), "");

    let handle = store.create_job_log(&job).unwrap();
    assert_eq!(handle.path(), store.job_log_path(&job));
    assert!(handle.path().exists());
    let sink = handle.sink();
    sink.line(LogStream::Stdout, "first line");
    sink.line(LogStream::Stderr, "error line\r\n");
    sink.line(LogStream::System, "system note");

    // Lines are flushed immediately: readable while the handle is still open.
    let content = store.read_tail(&job, None).unwrap();
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(lines.len(), 3, "{content:?}");
    assert!(lines[0].contains("[stdout] first line"), "{content}");
    assert!(lines[1].ends_with("[stderr] error line"), "{content}");
    assert!(lines[2].ends_with("[system] system note"), "{content}");
    assert!(!content.contains('\r'));

    for line in &lines {
        let timestamp = line.split(' ').next().unwrap();
        let parsed = chrono::DateTime::parse_from_rfc3339(timestamp)
            .unwrap_or_else(|error| panic!("bad timestamp {timestamp:?}: {error}"));
        assert_eq!(parsed.offset().local_minus_utc(), 0, "timestamps are UTC");
    }
    let first_stamp: chrono::DateTime<chrono::Utc> = lines[0]
        .split(' ')
        .next()
        .unwrap()
        .parse()
        .expect("parse first timestamp");
    let last_stamp: chrono::DateTime<chrono::Utc> = lines[2]
        .split(' ')
        .next()
        .unwrap()
        .parse()
        .expect("parse last timestamp");
    assert!(last_stamp >= first_stamp);

    // The handle is thread-safe and cloneable: writes from another thread land in the file.
    let threaded = handle.clone();
    std::thread::spawn(move || {
        LogSink::new(threaded).line(LogStream::System, "from another thread");
    })
    .join()
    .unwrap();
    let content = store.read_tail(&job, None).unwrap();
    assert!(
        content.contains("[system] from another thread"),
        "{content}"
    );
    assert_eq!(content.lines().count(), 4);

    // Recreating the log truncates the previous content.
    let fresh = store.create_job_log(&job).unwrap();
    LogSink::new(fresh).line(LogStream::Stdout, "after truncate");
    let content = store.read_tail(&job, None).unwrap();
    assert_eq!(content.lines().count(), 1);
    assert!(content.contains("after truncate"));
}

#[test]
fn read_tail_returns_a_valid_utf8_suffix_without_reading_whole_file() {
    let (store, _dir) = store_in_temp();
    let job = JobId::new_v7();
    let handle = store.create_job_log(&job).unwrap();
    let sink = handle.sink();
    for index in 0..20 {
        sink.line(
            LogStream::Stdout,
            &format!("строка номер {index}: привет, мир! 🚀"),
        );
    }
    let full = store.read_tail(&job, None).unwrap();
    assert!(full.contains("строка номер 0"));
    assert!(full.contains("строка номер 19"));

    // Cut at every possible byte offset: the result is always valid UTF-8, never longer
    // than the requested limit, never contains replacement characters, and is a suffix of
    // the full log.
    for max in [
        1usize, 2, 3, 4, 5, 7, 16, 31, 40, 64, 100, 256, 1024, 4096, 70_000,
    ] {
        let tail = store.read_tail(&job, Some(max)).unwrap();
        assert!(
            tail.len() <= max,
            "tail of {max} bytes had {} bytes",
            tail.len()
        );
        assert!(full.ends_with(&tail), "tail must be a suffix for max={max}");
        assert!(
            !tail.contains('\u{FFFD}'),
            "no replacement chars for max={max}"
        );
    }
    // Exhaustive sweep across the first 200 byte lengths.
    for max in 1..200usize {
        let tail = store.read_tail(&job, Some(max)).unwrap();
        assert!(tail.len() <= max);
        assert!(full.ends_with(&tail), "suffix broken at max={max}");
        assert!(!tail.contains('\u{FFFD}'));
    }
    assert_eq!(store.read_tail(&job, Some(0)).unwrap(), "");
    assert_eq!(store.read_tail(&job, Some(full.len())).unwrap(), full);
    assert_eq!(store.read_tail(&job, Some(full.len() + 100)).unwrap(), full);
}

#[test]
fn prune_before_deletes_only_old_log_files() {
    let (store, _dir) = store_in_temp();
    let mut jobs = Vec::new();
    for _ in 0..3 {
        let job = JobId::new_v7();
        let handle = store.create_job_log(&job).unwrap();
        handle.sink().line(LogStream::System, "hello");
        jobs.push(job);
    }
    // An unrelated file in the log directory must never be touched.
    let notes = store.dir().join("notes.txt");
    fs::write(&notes, "keep me").unwrap();

    // Cutoff in the past: nothing is old enough.
    assert_eq!(
        store
            .prune_before(Utc::now() - chrono::Duration::days(1))
            .unwrap(),
        0
    );
    // Default retention (30 days) keeps fresh logs.
    assert_eq!(store.prune(30).unwrap(), 0);
    assert!(store.job_log_path(&jobs[0]).exists());

    // Cutoff in the future: every job log is older than the cutoff.
    let removed = store
        .prune_before(Utc::now() + chrono::Duration::seconds(60))
        .unwrap();
    assert_eq!(removed, 3);
    for job in &jobs {
        assert!(!store.job_log_path(job).exists());
        assert_eq!(store.read_tail(job, None).unwrap(), "");
    }
    assert!(notes.exists(), "non-log files must be ignored");
    assert_eq!(
        store
            .prune_before(Utc::now() + chrono::Duration::seconds(60))
            .unwrap(),
        0
    );
}

#[test]
fn prune_excluding_preserves_active_job_logs_and_remove_job_log_deletes_one() {
    let (store, _dir) = store_in_temp();
    let active = JobId::new_v7();
    let terminal = JobId::new_v7();
    for job in [&active, &terminal] {
        let handle = store.create_job_log(job).unwrap();
        handle.sink().line(LogStream::System, "hello");
    }
    let mut excluded = std::collections::HashSet::new();
    excluded.insert(active);
    // Cutoff in the future: every log is old enough, but the active job is excluded.
    let removed = store
        .prune_before_excluding(Utc::now() + chrono::Duration::seconds(60), &excluded)
        .unwrap();
    assert_eq!(removed, 1);
    assert!(store.job_log_path(&active).exists());
    assert!(!store.job_log_path(&terminal).exists());
    assert_eq!(store.prune_excluding(30, &excluded).unwrap(), 0);

    assert!(store.remove_job_log(&active).unwrap());
    assert!(!store.remove_job_log(&active).unwrap());
    assert_eq!(store.read_tail(&active, None).unwrap(), "");
}

#[test]
fn missing_log_directory_is_tolerated_by_prune() {
    let dir = tempdir();
    let store = LogStore::new(dir.path().join("logs")).unwrap();
    // Remove the directory behind the store's back.
    fs::remove_dir_all(dir.path().join("logs")).unwrap();
    assert_eq!(store.prune(30).unwrap(), 0);
    assert_eq!(
        store
            .prune_before(Utc::now() + chrono::Duration::seconds(60))
            .unwrap(),
        0
    );
    assert_eq!(store.read_tail(&JobId::new_v7(), None).unwrap(), "");
    // Creating a job log recreates the directory.
    let job = JobId::new_v7();
    let handle = store.create_job_log(&job).unwrap();
    handle.sink().line(LogStream::System, "recreated");
    assert!(store.read_tail(&job, None).unwrap().contains("recreated"));
}
