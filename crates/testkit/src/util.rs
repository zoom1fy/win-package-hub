//! Small async test helpers: temporary directories, condition polling with a timeout and
//! generic broadcast receivers (usable with any `tokio::sync::broadcast` payload, so the
//! testkit does not depend on the runtime's event types).

use std::future::Future;
use std::time::Duration;

use tokio::sync::broadcast;
use tokio::time::Instant;

/// Default timeout used by [`wait_until`] examples and tests.
pub const DEFAULT_WAIT_TIMEOUT: Duration = Duration::from_secs(5);
/// Polling interval of [`wait_until`].
pub const WAIT_POLL_INTERVAL: Duration = Duration::from_millis(5);

/// Creates a unique temporary directory that is removed when the returned guard is
/// dropped.
///
/// # Panics
///
/// Panics if the OS cannot create a temporary directory (test-only helper).
pub fn tempdir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("win-package-hub-test-")
        .tempdir()
        .expect("failed to create temporary test directory")
}

/// Polls `predicate` every 5 ms until it returns `true` or `timeout` elapses.
///
/// Returns `true` if the predicate became true, `false` on timeout. Never panics and
/// never sleeps longer than `timeout` (plus one poll interval).
pub async fn wait_until<F, Fut>(timeout: Duration, mut predicate: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = Instant::now() + timeout;
    loop {
        if predicate().await {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(WAIT_POLL_INTERVAL).await;
    }
}

/// Waits until an item satisfying `predicate` arrives on a broadcast receiver.
///
/// Items that do not match are skipped; `Lagged` errors are skipped as well. Returns the
/// matching item, or `None` if `timeout` elapses or the channel closes.
pub async fn wait_for_broadcast<T: Clone>(
    rx: &mut broadcast::Receiver<T>,
    timeout: Duration,
    mut predicate: impl FnMut(&T) -> bool,
) -> Option<T> {
    let deadline = Instant::now() + timeout;
    loop {
        if Instant::now() >= deadline {
            return None;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Ok(item)) => {
                if predicate(&item) {
                    return Some(item);
                }
            }
            Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
            Ok(Err(broadcast::error::RecvError::Closed)) | Err(_) => return None,
        }
    }
}

/// Collects items from a broadcast receiver until `predicate` returns `true` for an item
/// (that item is included in the result) or `timeout` elapses / the channel closes.
///
/// `Lagged` errors are skipped.
pub async fn collect_broadcast<T: Clone>(
    rx: &mut broadcast::Receiver<T>,
    timeout: Duration,
    mut predicate: impl FnMut(&T) -> bool,
) -> Vec<T> {
    let deadline = Instant::now() + timeout;
    let mut items = Vec::new();
    loop {
        if Instant::now() >= deadline {
            return items;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Ok(item)) => {
                let done = predicate(&item);
                items.push(item);
                if done {
                    return items;
                }
            }
            Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
            Ok(Err(broadcast::error::RecvError::Closed)) | Err(_) => return items,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn wait_until_observes_condition_and_times_out() {
        let flag = std::sync::atomic::AtomicBool::new(false);
        assert!(
            !wait_until(Duration::from_millis(20), || async {
                flag.load(std::sync::atomic::Ordering::SeqCst)
            })
            .await
        );
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(
            wait_until(Duration::from_millis(50), || async {
                flag.load(std::sync::atomic::Ordering::SeqCst)
            })
            .await
        );
    }

    #[tokio::test]
    async fn broadcast_helpers_filter_and_collect() {
        let (tx, mut rx) = broadcast::channel::<u32>(8);
        for value in 1..=5 {
            let _ = tx.send(value);
        }
        let found =
            wait_for_broadcast(&mut rx, Duration::from_millis(100), |value| *value == 3).await;
        assert_eq!(found, Some(3));
        let rest = collect_broadcast(&mut rx, Duration::from_millis(50), |value| *value == 5).await;
        assert_eq!(rest, vec![4, 5]);
        let none = wait_for_broadcast(&mut rx, Duration::from_millis(10), |_| true).await;
        assert_eq!(none, None);
    }

    #[test]
    fn tempdir_is_removed_on_drop() {
        let dir = tempdir();
        let path = dir.path().to_path_buf();
        assert!(path.exists());
        drop(dir);
        assert!(!path.exists());
    }
}
