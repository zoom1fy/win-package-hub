//! Public client handle that dispatches COM work to dedicated MTA worker threads.
//!
//! Read operations run on a persistent read-only worker thread. Mutations run on a separate
//! worker thread that is started lazily on the first mutation; because winget's COM server
//! is out-of-proc, the read worker keeps answering `FindPackages` calls while a mutation is
//! in flight on the mutation worker.
//!
//! Connected winget catalogs snapshot the machine state at `Connect` time (for example the
//! composite `LocalCatalogs` catalog used by `installed`/`upgrades` and the remote composite
//! catalog used for installed correlation in `search`/`details`). To make the same client
//! see the result of a mutation without restarting the process, every mutation attempt
//! (success, non-success status, error or cancellation) resets both workers: the read
//! worker drops its `ComSession` (and with it `PackageManager` and every connected catalog)
//! and the mutation worker does the same. Resets are queued as ordinary commands, so they
//! are FIFO-ordered after the mutation and before any later read; the next read lazily
//! activates a fresh `PackageManager` and reconnects catalogs on first use. A failed
//! re-activation is reported to that read and retried by the next one; reset failures never
//! panic and never hide the mutation result.

use crate::com::session::ComSession;
use crate::dto::{
    InstalledHit, ListResult, PackageDetailsHit, PackageHit, SearchOptions, SourceInfo, UpgradeHit,
};
use crate::error::WingetError;
use crate::mutation::{MutationContext, MutationOptions, MutationOutcome, UninstallOptions};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

/// `RPC_E_CHANGED_MODE`: the thread already belongs to a different COM apartment.
const RPC_E_CHANGED_MODE: i32 = 0x8001_0106u32 as i32;
/// `COINIT_MULTITHREADED`.
const COINIT_MULTITHREADED: u32 = 0x0;

type Job = Box<dyn FnOnce(&mut SessionSlot) + Send + 'static>;

/// Interactive COM worker with a busy flag so a superseding search can start on a fresh
/// worker instead of waiting behind a slow/hung `FindPackages` call.
struct SearchWorker {
    handle: WorkerHandle,
    busy: Arc<AtomicBool>,
}

/// Client for the Windows Package Manager COM API (reads and user-scope mutations).
///
/// The client owns a read-only COM worker thread (MTA apartment, `PackageManager` and
/// connected catalogs), dedicated interactive (`search`/`details`) and `installed` worker
/// threads, and a lazily created mutation worker thread, each with its own COM session.
/// Every method sends a command to the corresponding worker and waits for its reply, so
/// COM objects are only ever touched from their owning apartment. Reads never queue behind
/// a running mutation, searches/details never queue behind background `upgrades` or the
/// progressive `installed` fetch, and `installed` does not wait for `upgrades`.
///
/// The client is cheap to keep alive and can be shared between threads.
///
/// The executable must have `Microsoft.Management.Deployment.winmd` next to it (see
/// `docs/poc-winget.md`).
pub struct WingetClient {
    reader: WorkerHandle,
    search_reader: Mutex<SearchWorker>,
    installed_reader: WorkerHandle,
    mutator: Mutex<Option<WorkerHandle>>,
}

impl WingetClient {
    /// Starts the read-only COM worker threads and activates `PackageManager`.
    ///
    /// The mutation worker is started lazily on the first mutation call.
    pub fn new() -> Result<Self, WingetError> {
        Ok(Self {
            reader: WorkerHandle::spawn("winget-com-read")?,
            search_reader: Mutex::new(SearchWorker {
                handle: WorkerHandle::spawn("winget-com-search")?,
                busy: Arc::new(AtomicBool::new(false)),
            }),
            installed_reader: WorkerHandle::spawn("winget-com-installed")?,
            mutator: Mutex::new(None),
        })
    }

    /// Returns the winget version reported by `PackageManager.Version`.
    pub fn version(&self) -> Result<String, WingetError> {
        self.run(|session| session.version())
    }

    /// Returns all configured winget sources with their agreement state.
    pub fn list_sources(&self) -> Result<Vec<SourceInfo>, WingetError> {
        self.run(ComSession::list_sources)
    }

    /// Searches available packages by query.
    ///
    /// `limit == 0` requests no limit. winget has no pagination: when
    /// [`ListResult::limit_exceeded`] is `true`, narrow the query.
    pub fn search(&self, query: &str, limit: u32) -> Result<ListResult<PackageHit>, WingetError> {
        self.search_with_options(query, limit, &SearchOptions::default())
    }

    /// Searches available packages with explicit options (exact id and/or source
    /// restriction); see [`SearchOptions`].
    ///
    /// `limit == 0` requests no limit. With `options.sources = None` the behavior is
    /// identical to [`WingetClient::search`].
    pub fn search_with_options(
        &self,
        query: &str,
        limit: u32,
        options: &SearchOptions,
    ) -> Result<ListResult<PackageHit>, WingetError> {
        self.search_with_options_if(query, limit, options, || true)
    }

    /// Like [`Self::search_with_options`], but skips the queued job when `is_current`
    /// reports that a newer search has superseded it. If an older search is still running
    /// on the COM worker, a fresh worker is started for this search so the latest query is
    /// never blocked behind a slow stale one; the abandoned worker is detached.
    pub fn search_with_options_if<F>(
        &self,
        query: &str,
        limit: u32,
        options: &SearchOptions,
        is_current: F,
    ) -> Result<ListResult<PackageHit>, WingetError>
    where
        F: Fn() -> bool + Send + 'static,
    {
        let query = query.to_owned();
        let options = options.clone();
        let (sender, busy) = {
            let mut guard = match self.search_reader.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            if guard.busy.load(Ordering::SeqCst) {
                let replacement = WorkerHandle::spawn("winget-com-search")?;
                let old = std::mem::replace(&mut guard.handle, replacement);
                old.detach();
                guard.busy = Arc::new(AtomicBool::new(false));
            }
            let sender = guard.handle.sender()?;
            (sender, Arc::clone(&guard.busy))
        };
        busy.store(true, Ordering::SeqCst);
        let busy_for_job = Arc::clone(&busy);
        let (reply_tx, reply_rx) =
            mpsc::sync_channel::<Result<ListResult<PackageHit>, WingetError>>(1);
        let job: Job = Box::new(move |slot| {
            let outcome = if is_current() {
                slot.with(|session| session.search_with_options(&query, limit, &options))
            } else {
                Err(WingetError::SearchSuperseded)
            };
            busy_for_job.store(false, Ordering::SeqCst);
            let _ = reply_tx.send(outcome);
        });
        if let Err(err) = send_job(sender, job) {
            busy.store(false, Ordering::SeqCst);
            return Err(err);
        }
        reply_rx.recv().map_err(|_| {
            WingetError::WorkerUnavailable("COM worker thread stopped before replying".to_owned())
        })?
    }

    /// Returns detailed information for a package by exact id.
    ///
    /// `source` is an optional winget source id or display name (resolved like
    /// `install`/`uninstall`/`upgrade`, case-insensitively); `None` searches the default
    /// usable remote sources through the composite catalog. Returns
    /// [`WingetError::PackageNotFound`] when the package does not exist and
    /// [`WingetError::SourceNotFound`] when an explicit source is not configured.
    ///
    /// Metadata, tags, icons and installer kinds are best-effort; identifiers, name,
    /// source and versions are always filled when the package exists. No network
    /// requests are made by the client itself (winget's catalog cache is used).
    pub fn details(
        &self,
        id: &str,
        source: Option<&str>,
    ) -> Result<PackageDetailsHit, WingetError> {
        let id = id.to_owned();
        let source = source.map(str::to_owned);
        let sender = {
            let guard = match self.search_reader.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.handle.sender()?
        };
        dispatch(sender, move |session| {
            session.details(&id, source.as_deref())
        })
    }

    /// Lists installed packages, correlated with available remote packages when possible.
    ///
    /// `limit == 0` requests no limit.
    pub fn installed(&self, limit: u32) -> Result<ListResult<InstalledHit>, WingetError> {
        self.installed_reader
            .run(move |session| session.installed(limit))
    }

    /// Returns installed packages for which winget reports an available update.
    pub fn upgrades(&self) -> Result<ListResult<UpgradeHit>, WingetError> {
        self.run(ComSession::upgrades)
    }

    /// Installs a package by exact id through `IPackageManager.InstallPackageAsync`.
    ///
    /// * `source` — optional source id/name (`winget`, `msstore`, ...); `None` searches the
    ///   usable default remote sources through a composite catalog.
    /// * `options.version` — exact version resolved from `CatalogPackage.AvailableVersions`;
    ///   `None` uses winget's default install version.
    /// * Progress events are delivered to `context` while the operation is running.
    /// * Cancellation: call `context.cancel()` / `CancelToken::cancel()` from any thread; the
    ///   worker calls `Cancel()` on the running WinRT operation and returns
    ///   [`crate::MutationStatus::Cancelled`] once it reaches the canceled state.
    pub fn install(
        &self,
        id: &str,
        source: Option<&str>,
        options: &MutationOptions,
        context: &MutationContext,
    ) -> Result<MutationOutcome, WingetError> {
        let id = id.to_owned();
        let source = source.map(str::to_owned);
        let options = options.clone();
        let context = context.clone();
        self.run_mutation(move |session| {
            session.install(&id, source.as_deref(), &options, &context)
        })
    }

    /// Uninstalls an installed package by exact id through
    /// `IPackageManager3.UninstallPackageAsync`.
    ///
    /// The package is looked up in the composite installed catalog (`LocalCatalogs`),
    /// optionally restricted to one explicit `source`. Progress/cancellation semantics match
    /// [`WingetClient::install`].
    pub fn uninstall(
        &self,
        id: &str,
        source: Option<&str>,
        options: &UninstallOptions,
        context: &MutationContext,
    ) -> Result<MutationOutcome, WingetError> {
        let id = id.to_owned();
        let source = source.map(str::to_owned);
        let options = options.clone();
        let context = context.clone();
        self.run_mutation(move |session| {
            session.uninstall(&id, source.as_deref(), &options, &context)
        })
    }

    /// Upgrades an installed package by exact id through
    /// `IPackageManager3.UpgradePackageAsync`.
    ///
    /// Progress/cancellation semantics match [`WingetClient::install`].
    pub fn upgrade(
        &self,
        id: &str,
        source: Option<&str>,
        options: &MutationOptions,
        context: &MutationContext,
    ) -> Result<MutationOutcome, WingetError> {
        let id = id.to_owned();
        let source = source.map(str::to_owned);
        let options = options.clone();
        let context = context.clone();
        self.run_mutation(move |session| {
            session.upgrade(&id, source.as_deref(), &options, &context)
        })
    }

    fn run<T, F>(&self, operation: F) -> Result<T, WingetError>
    where
        T: Send + 'static,
        F: FnOnce(&mut ComSession) -> Result<T, WingetError> + Send + 'static,
    {
        self.reader.run(operation)
    }

    fn run_mutation<T, F>(&self, operation: F) -> Result<T, WingetError>
    where
        T: Send + 'static,
        F: FnOnce(&mut ComSession) -> Result<T, WingetError> + Send + 'static,
    {
        let sender = {
            let mut guard = match self.mutator.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            if guard.is_none() {
                *guard = Some(WorkerHandle::spawn("winget-com-mutate")?);
            }
            match guard.as_ref() {
                Some(worker) => worker.sender()?,
                None => {
                    return Err(WingetError::WorkerUnavailable(
                        "mutation worker was not initialized".to_owned(),
                    ))
                }
            }
        };
        let sender_for_reset = sender.clone();
        let result = dispatch(sender, operation);
        // Catalogs snapshot installed state at Connect time, and a failed/cancelled
        // mutation may still have changed the machine. Drop both cached COM sessions
        // before returning (also on error) so the next read reconnects fresh state.
        // Reset errors are logged and never replace the mutation result; the next read
        // retries activation on its own.
        self.reset_after_mutation(sender_for_reset);
        result
    }

    fn reset_after_mutation(&self, mutator_sender: Sender<Job>) {
        if let Err(err) = dispatch_reset(mutator_sender) {
            tracing::warn!(
                error = %err,
                "failed to reset mutation COM session after mutation"
            );
        }
        if let Err(err) = self.reader.reset_session() {
            tracing::warn!(
                error = %err,
                "failed to reset read COM session after mutation"
            );
        }
        let mut search = match self.search_reader.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if search.busy.load(Ordering::SeqCst) {
            match WorkerHandle::spawn("winget-com-search") {
                Ok(replacement) => {
                    let old = std::mem::replace(&mut search.handle, replacement);
                    old.detach();
                    search.busy = Arc::new(AtomicBool::new(false));
                }
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        "failed to replace busy search COM worker after mutation"
                    );
                }
            }
        } else if let Err(err) = search.handle.reset_session() {
            tracing::warn!(
                error = %err,
                "failed to reset search COM session after mutation"
            );
        }
        drop(search);
        if let Err(err) = self.installed_reader.reset_session() {
            tracing::warn!(
                error = %err,
                "failed to reset installed COM session after mutation"
            );
        }
    }
}

impl Drop for WingetClient {
    fn drop(&mut self) {
        // Dropping the senders closes the channels and lets each worker exit after the
        // current job; workers own their COM objects and uninitialize COM on exit.
        self.reader.shutdown();
        {
            let mut search = match self.search_reader.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            search.handle.shutdown();
        }
        self.installed_reader.shutdown();
        let mutator = match self.mutator.lock() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        drop(mutator);
    }
}

struct WorkerHandle {
    jobs: Mutex<Option<Sender<Job>>>,
    thread: Option<JoinHandle<()>>,
}

impl WorkerHandle {
    fn spawn(name: &'static str) -> Result<Self, WingetError> {
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), WingetError>>(1);
        let (jobs_tx, jobs_rx) = mpsc::channel::<Job>();
        let thread = thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || worker_main(&jobs_rx, ready_tx))
            .map_err(|err| {
                WingetError::WorkerUnavailable(format!("failed to spawn COM worker thread: {err}"))
            })?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                jobs: Mutex::new(Some(jobs_tx)),
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(_) => {
                let _ = thread.join();
                Err(WingetError::WorkerUnavailable(
                    "COM worker thread exited during startup".to_owned(),
                ))
            }
        }
    }

    fn sender(&self) -> Result<Sender<Job>, WingetError> {
        let guard = match self.jobs.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard
            .as_ref()
            .cloned()
            .ok_or_else(|| WingetError::WorkerUnavailable("client has been shut down".to_owned()))
    }

    fn run<T, F>(&self, operation: F) -> Result<T, WingetError>
    where
        T: Send + 'static,
        F: FnOnce(&mut ComSession) -> Result<T, WingetError> + Send + 'static,
    {
        dispatch(self.sender()?, operation)
    }

    /// Queues a session reset on this worker and waits until it has been executed.
    fn reset_session(&self) -> Result<(), WingetError> {
        dispatch_reset(self.sender()?)
    }

    fn shutdown(&mut self) {
        let sender = match self.jobs.lock() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        drop(sender);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    /// Closes the job channel and detaches the worker thread without waiting for a slow
    /// in-flight COM call; the thread exits on its own after the current job returns.
    fn detach(mut self) {
        let sender = match self.jobs.lock() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        drop(sender);
        if let Some(thread) = self.thread.take() {
            drop(thread);
        }
    }
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn dispatch<T, F>(sender: Sender<Job>, operation: F) -> Result<T, WingetError>
where
    T: Send + 'static,
    F: FnOnce(&mut ComSession) -> Result<T, WingetError> + Send + 'static,
{
    let (reply_tx, reply_rx) = mpsc::sync_channel::<Result<T, WingetError>>(1);
    let job: Job = Box::new(move |slot| {
        // The receiver may already be gone if the caller was dropped while waiting.
        let _ = reply_tx.send(slot.with(operation));
    });
    send_job(sender, job)?;
    reply_rx.recv().map_err(|_| {
        WingetError::WorkerUnavailable("COM worker thread stopped before replying".to_owned())
    })?
}

/// Queues a job that drops the worker's cached `ComSession` (and waits for it to run).
///
/// FIFO ordering on the worker channel guarantees that jobs queued after the reset see a
/// fresh session, while jobs queued before it finish on the old session first.
fn dispatch_reset(sender: Sender<Job>) -> Result<(), WingetError> {
    let (reply_tx, reply_rx) = mpsc::sync_channel::<Result<(), WingetError>>(1);
    let job: Job = Box::new(move |slot| {
        slot.reset();
        let _ = reply_tx.send(Ok(()));
    });
    send_job(sender, job)?;
    reply_rx.recv().map_err(|_| {
        WingetError::WorkerUnavailable("COM worker thread stopped before replying".to_owned())
    })?
}

fn send_job(sender: Sender<Job>, job: Job) -> Result<(), WingetError> {
    sender
        .send(job)
        .map_err(|_| WingetError::WorkerUnavailable("COM worker thread has stopped".to_owned()))
}

/// Cached `ComSession` of one COM worker thread.
///
/// The session is created eagerly on worker startup, dropped by a reset job and recreated
/// lazily by the next job. While it is `None` (or after a failed re-activation) every job
/// retries activation, so a transient failure does not poison the worker.
struct SessionSlot {
    session: Option<ComSession>,
}

impl SessionSlot {
    fn new() -> Result<Self, WingetError> {
        Ok(Self {
            session: Some(ComSession::new()?),
        })
    }

    fn with<T, F>(&mut self, operation: F) -> Result<T, WingetError>
    where
        F: FnOnce(&mut ComSession) -> Result<T, WingetError>,
    {
        if self.session.is_none() {
            self.session = Some(ComSession::new()?);
        }
        match self.session.as_mut() {
            Some(session) => operation(session),
            None => Err(WingetError::WorkerUnavailable(
                "COM session was not initialized".to_owned(),
            )),
        }
    }

    fn reset(&mut self) {
        // Dropping the session releases PackageManager and every connected catalog on the
        // owning MTA thread; the next job activates a fresh PackageManager and reconnects
        // catalogs lazily.
        self.session = None;
    }
}

/// Owns the thread's COM apartment initialization.
struct ComApartment {
    owned: bool,
}

impl ComApartment {
    fn init_mta() -> Result<Self, WingetError> {
        let hr = unsafe {
            windows_core::imp::CoInitializeEx(core::ptr::null_mut(), COINIT_MULTITHREADED)
        };
        if hr.is_ok() {
            Ok(Self { owned: true })
        } else if hr.0 == RPC_E_CHANGED_MODE {
            // The thread already belongs to an apartment; reuse it without CoUninitialize.
            Ok(Self { owned: false })
        } else {
            Err(WingetError::Com {
                operation: "CoInitializeEx(MTA)",
                code: hr.0,
                message: hr.message(),
            })
        }
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.owned {
            unsafe { windows_core::imp::CoUninitialize() };
        }
    }
}

fn worker_main(jobs: &Receiver<Job>, ready: SyncSender<Result<(), WingetError>>) {
    let apartment = match ComApartment::init_mta() {
        Ok(apartment) => apartment,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };
    let mut slot = match SessionSlot::new() {
        Ok(slot) => slot,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };
    if ready.send(Ok(())).is_err() {
        return;
    }
    while let Ok(job) = jobs.recv() {
        job(&mut slot);
    }
    drop(slot);
    drop(apartment);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_and_error_are_send_sync() {
        fn assert_send_sync<T: Send + Sync + 'static>() {}
        assert_send_sync::<WingetClient>();
        assert_send_sync::<WingetError>();
        assert_send_sync::<MutationContext>();
    }
}
