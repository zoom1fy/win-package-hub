//! Public client handle that dispatches COM work to a dedicated MTA worker thread.

use crate::com::session::ComSession;
use crate::dto::{InstalledHit, ListResult, PackageHit, SourceInfo, UpgradeHit};
use crate::error::WingetError;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::Mutex;
use std::thread::{self, JoinHandle};

/// `RPC_E_CHANGED_MODE`: the thread already belongs to a different COM apartment.
const RPC_E_CHANGED_MODE: i32 = 0x8001_0106u32 as i32;
/// `COINIT_MULTITHREADED`.
const COINIT_MULTITHREADED: u32 = 0x0;

type Job = Box<dyn FnOnce(&mut ComSession) + Send + 'static>;

/// Read-only client for the Windows Package Manager COM API.
///
/// The client owns one OS thread initialized as a COM multithreaded apartment. The thread
/// hosts `PackageManager` and connected catalogs; every method sends a command to that
/// thread and waits for the result, so the COM objects are only ever touched from their
/// owning apartment. The client is cheap to keep alive and can be shared between threads.
///
/// The executable must have `Microsoft.Management.Deployment.winmd` next to it (see
/// `docs/poc-winget.md`).
pub struct WingetClient {
    jobs: Mutex<Option<Sender<Job>>>,
    thread: Option<JoinHandle<()>>,
}

impl WingetClient {
    /// Starts the COM worker thread and activates `PackageManager`.
    pub fn new() -> Result<Self, WingetError> {
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), WingetError>>(1);
        let (jobs_tx, jobs_rx) = mpsc::channel::<Job>();
        let thread = thread::Builder::new()
            .name("winget-com".to_owned())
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
        let query = query.to_owned();
        self.run(move |session| session.search(&query, limit))
    }

    /// Lists installed packages, correlated with available remote packages when possible.
    ///
    /// `limit == 0` requests no limit.
    pub fn installed(&self, limit: u32) -> Result<ListResult<InstalledHit>, WingetError> {
        self.run(move |session| session.installed(limit))
    }

    /// Returns installed packages for which winget reports an available update.
    pub fn upgrades(&self) -> Result<ListResult<UpgradeHit>, WingetError> {
        self.run(ComSession::upgrades)
    }

    fn run<T, F>(&self, operation: F) -> Result<T, WingetError>
    where
        T: Send + 'static,
        F: FnOnce(&mut ComSession) -> Result<T, WingetError> + Send + 'static,
    {
        let (reply_tx, reply_rx) = mpsc::sync_channel::<Result<T, WingetError>>(1);
        let job: Job = Box::new(move |session| {
            // The receiver may already be gone if the caller was dropped while waiting.
            let _ = reply_tx.send(operation(session));
        });

        {
            let guard = match self.jobs.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            let sender = guard.as_ref().ok_or_else(|| {
                WingetError::WorkerUnavailable("client has been shut down".to_owned())
            })?;
            sender.send(job).map_err(|_| {
                WingetError::WorkerUnavailable("COM worker thread has stopped".to_owned())
            })?;
        }

        reply_rx.recv().map_err(|_| {
            WingetError::WorkerUnavailable("COM worker thread stopped before replying".to_owned())
        })?
    }
}

impl Drop for WingetClient {
    fn drop(&mut self) {
        // Dropping the sender closes the channel and lets the worker exit after the
        // current job; the worker owns all COM objects and uninitializes COM on exit.
        let sender = match self.jobs.lock() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        drop(sender);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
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
    let mut session = match ComSession::new() {
        Ok(session) => session,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };
    if ready.send(Ok(())).is_err() {
        return;
    }
    while let Ok(job) = jobs.recv() {
        job(&mut session);
    }
    drop(session);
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
    }
}
