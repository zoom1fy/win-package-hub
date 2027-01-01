//! Scripted in-memory [`HelperTransport`] for elevation broker tests.
//!
//! No `win-package-hub-helper.exe` is started and no UAC prompt is shown: every launch creates two
//! in-memory channels (client → server frames and server → client frames) and a fake
//! process state, then runs the scripted helper behaviour on a Tokio task.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use helper_proto::{
    ClientMsg, HelloAck, HelperError, OpOutcome as WireOpOutcome, OpSpec, ProgressEvent, ServerMsg,
    PROTOCOL_VERSION,
};
use tokio::sync::{mpsc, oneshot, Notify};
use uuid::Uuid;
use wingui_runtime::{
    HelperConnection, HelperLaunchError, HelperLaunchRequest, HelperProcess, HelperReader,
    HelperTransport, HelperTransportError, HelperWriter,
};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Scripted transport failure or handshake answer for one launch.
#[derive(Debug, Clone)]
pub enum HandshakeMode {
    /// Correct `HelloAck` matching the request protocol/version.
    Normal,
    /// `HelloAck` with a different `helper_version`.
    WrongVersion,
    /// `HelloAck` with a different `protocol`.
    WrongProtocol,
    /// `Error { job_id: None }` frame before any `HelloAck`.
    Error(HelperError),
}

/// Behaviour of the fake helper for one job request.
#[derive(Debug, Clone)]
pub enum JobBehavior {
    /// Send `Accepted`, then progress/log frames, wait `delay` (cancellable), send
    /// `Finished`. A `Cancel` during the delay produces `Error(cancelled)`.
    Success {
        progress: Vec<ProgressEvent>,
        logs: Vec<String>,
        delay: Duration,
        outcome: WireOpOutcome,
    },
    /// Send `Accepted`, then progress/log frames, then `Error { job_id: Some, error }`.
    Error {
        progress: Vec<ProgressEvent>,
        logs: Vec<String>,
        error: HelperError,
    },
    /// Reject the request before `Accepted` with `Error { job_id: Some, error }`
    /// (for example `busy` or `invalid_request`).
    Reject { error: HelperError },
    /// Do not send `Accepted` at all (only `Cancel` yields `Error(cancelled)`).
    HangAccepted,
    /// Send `Accepted`, wait `delay`, then drop the connection (helper lost).
    LostAfterAccepted { delay: Duration },
    /// Send `Accepted`, then ignore `Cancel` and never send a terminal frame (simulates a
    /// wedged provider; only killing the helper ends the job).
    StuckAfterAccept,
}

impl JobBehavior {
    /// Plain success with an empty outcome.
    pub fn success() -> Self {
        Self::Success {
            progress: Vec::new(),
            logs: Vec::new(),
            delay: Duration::ZERO,
            outcome: WireOpOutcome {
                installed_version: None,
                reboot_required: false,
                already_satisfied: false,
                message: None,
            },
        }
    }

    /// Success after `delay` (cancellable while waiting).
    pub fn success_with_delay(delay: Duration) -> Self {
        Self::Success {
            progress: Vec::new(),
            logs: Vec::new(),
            delay,
            outcome: WireOpOutcome {
                installed_version: None,
                reboot_required: false,
                already_satisfied: false,
                message: None,
            },
        }
    }

    /// Terminal helper error after `Accepted`.
    pub fn error(error: HelperError) -> Self {
        Self::Error {
            progress: Vec::new(),
            logs: Vec::new(),
            error,
        }
    }

    /// Rejection before `Accepted`.
    pub fn reject(error: HelperError) -> Self {
        Self::Reject { error }
    }

    /// Never sends `Accepted`.
    pub fn hang_accepted() -> Self {
        Self::HangAccepted
    }

    /// `Accepted` followed by a lost connection after `delay`.
    pub fn lost_after(delay: Duration) -> Self {
        Self::LostAfterAccepted { delay }
    }

    /// `Accepted`, then ignores `Cancel` and never finishes.
    pub fn stuck_after_accept() -> Self {
        Self::StuckAfterAccept
    }

    /// Replaces the progress frames (for `Success` / `Error`).
    pub fn with_progress(mut self, frames: Vec<ProgressEvent>) -> Self {
        match &mut self {
            Self::Success { progress, .. } | Self::Error { progress, .. } => *progress = frames,
            _ => {}
        }
        self
    }

    /// Replaces the log lines (helper wire format `"[<stream>] text"`).
    pub fn with_logs(mut self, lines: &[&str]) -> Self {
        let lines: Vec<String> = lines.iter().map(|line| (*line).to_owned()).collect();
        match &mut self {
            Self::Success { logs, .. } | Self::Error { logs, .. } => *logs = lines,
            _ => {}
        }
        self
    }

    /// Sets the delay before `Finished` (only for `Success`).
    pub fn with_delay(mut self, delay: Duration) -> Self {
        if let Self::Success { delay: slot, .. } = &mut self {
            *slot = delay;
        }
        self
    }

    /// Sets the outcome (only for `Success`).
    pub fn with_outcome(mut self, outcome: WireOpOutcome) -> Self {
        if let Self::Success { outcome: slot, .. } = &mut self {
            *slot = outcome;
        }
        self
    }
}

/// Script for one transport launch.
#[derive(Debug, Clone)]
pub struct FakeLaunch {
    pub delay: Duration,
    pub error: Option<HelperLaunchError>,
    pub handshake: HandshakeMode,
    pub winget_version: Option<String>,
    pub jobs: VecDeque<JobBehavior>,
}

impl Default for FakeLaunch {
    fn default() -> Self {
        Self {
            delay: Duration::ZERO,
            error: None,
            handshake: HandshakeMode::Normal,
            winget_version: Some("1.9.25200".to_owned()),
            jobs: VecDeque::new(),
        }
    }
}

impl FakeLaunch {
    /// Normal launch with a default successful jobs queue.
    pub fn success() -> Self {
        Self::default()
    }

    /// Launch that fails with `error`.
    pub fn launch_error(error: HelperLaunchError) -> Self {
        Self {
            error: Some(error),
            ..Self::default()
        }
    }

    /// Delays the successful launch result (simulates a slow UAC/connect).
    pub fn launch_delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// Sets the handshake behaviour.
    pub fn handshake(mut self, mode: HandshakeMode) -> Self {
        self.handshake = mode;
        self
    }

    /// Sets `HelloAck.winget_version`.
    pub fn winget_version(mut self, version: Option<&str>) -> Self {
        self.winget_version = version.map(str::to_owned);
        self
    }

    /// Appends one job behaviour (consumed in FIFO order; defaults to `Success` when
    /// exhausted).
    pub fn job(mut self, behavior: JobBehavior) -> Self {
        self.jobs.push_back(behavior);
        self
    }
}

/// Observable state of a fake helper process.
#[derive(Debug)]
pub struct FakeProcessState {
    pub pid: u32,
    exited: AtomicBool,
    terminated: AtomicBool,
    terminate_count: AtomicUsize,
}

impl FakeProcessState {
    pub fn exited(&self) -> bool {
        self.exited.load(Ordering::SeqCst)
    }

    pub fn terminated(&self) -> bool {
        self.terminated.load(Ordering::SeqCst)
    }

    pub fn terminate_count(&self) -> usize {
        self.terminate_count.load(Ordering::SeqCst)
    }
}

pub struct FakeProcess {
    state: Arc<FakeProcessState>,
}

impl HelperProcess for FakeProcess {
    fn pid(&self) -> u32 {
        self.state.pid
    }

    fn terminate(&self) {
        self.state.terminated.store(true, Ordering::SeqCst);
        self.state.terminate_count.fetch_add(1, Ordering::SeqCst);
        self.state.exited.store(true, Ordering::SeqCst);
    }

    fn wait(&self, timeout: Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if self.state.exited.load(Ordering::SeqCst) {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[derive(Default)]
struct FakeInner {
    launches: Vec<HelperLaunchRequest>,
    launch_plan: VecDeque<FakeLaunch>,
    requests: Vec<(String, Uuid, OpSpec)>,
    pings: usize,
    cancels: Vec<Uuid>,
    shutdowns: usize,
    processes: Vec<Arc<FakeProcessState>>,
    next_pid: u32,
}

/// Scripted [`HelperTransport`] shared with tests for inspection.
pub struct FakeTransport {
    inner: Arc<Mutex<FakeInner>>,
}

#[allow(clippy::new_without_default)]
impl FakeTransport {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(FakeInner {
                next_pid: 1000,
                ..FakeInner::default()
            })),
        }
    }

    pub fn with_launches(plan: impl IntoIterator<Item = FakeLaunch>) -> Self {
        let transport = Self::new();
        {
            let mut inner = lock(&transport.inner);
            inner.launch_plan.extend(plan);
        }
        transport
    }

    pub fn launch_count(&self) -> usize {
        lock(&self.inner).launches.len()
    }

    pub fn launches(&self) -> Vec<HelperLaunchRequest> {
        lock(&self.inner).launches.clone()
    }

    pub fn requests(&self) -> Vec<(String, Uuid, OpSpec)> {
        lock(&self.inner).requests.clone()
    }

    pub fn pings(&self) -> usize {
        lock(&self.inner).pings
    }

    pub fn cancels(&self) -> Vec<Uuid> {
        lock(&self.inner).cancels.clone()
    }

    pub fn shutdowns(&self) -> usize {
        lock(&self.inner).shutdowns
    }

    pub fn process_count(&self) -> usize {
        lock(&self.inner).processes.len()
    }

    pub fn process(&self, index: usize) -> Arc<FakeProcessState> {
        Arc::clone(&lock(&self.inner).processes[index])
    }

    pub fn terminated_count(&self) -> usize {
        lock(&self.inner)
            .processes
            .iter()
            .filter(|process| process.terminated())
            .count()
    }
}

struct FakeReader {
    rx: mpsc::UnboundedReceiver<ServerMsg>,
}

#[async_trait]
impl HelperReader for FakeReader {
    async fn recv(&mut self) -> Result<ServerMsg, HelperTransportError> {
        self.rx.recv().await.ok_or_else(|| {
            HelperTransportError::Closed("fake helper closed the connection".to_owned())
        })
    }
}

struct FakeWriter {
    tx: mpsc::UnboundedSender<ClientMsg>,
}

#[async_trait]
impl HelperWriter for FakeWriter {
    async fn send(&mut self, msg: ClientMsg) -> Result<(), HelperTransportError> {
        self.tx.send(msg).map_err(|_| {
            HelperTransportError::Closed("fake client closed the connection".to_owned())
        })
    }
}

#[async_trait]
impl HelperTransport for FakeTransport {
    async fn launch(
        &self,
        request: HelperLaunchRequest,
    ) -> Result<HelperConnection, HelperLaunchError> {
        let plan = {
            let mut inner = lock(&self.inner);
            inner.launches.push(request.clone());
            inner
                .launch_plan
                .pop_front()
                .unwrap_or_else(FakeLaunch::success)
        };
        if !plan.delay.is_zero() {
            tokio::time::sleep(plan.delay).await;
        }
        if let Some(error) = plan.error {
            return Err(error);
        }
        let (pid, process_state) = {
            let mut inner = lock(&self.inner);
            inner.next_pid += 1;
            let pid = inner.next_pid;
            let state = Arc::new(FakeProcessState {
                pid,
                exited: AtomicBool::new(false),
                terminated: AtomicBool::new(false),
                terminate_count: AtomicUsize::new(0),
            });
            inner.processes.push(Arc::clone(&state));
            (pid, state)
        };
        let (client_tx, client_rx) = mpsc::unbounded_channel::<ClientMsg>();
        let (server_tx, server_rx) = mpsc::unbounded_channel::<ServerMsg>();
        let shared = Arc::clone(&self.inner);
        let task_process = Arc::clone(&process_state);
        let task_request = request.clone();
        tokio::spawn(async move {
            connection_loop(
                shared,
                client_rx,
                server_tx,
                plan,
                task_request,
                task_process,
            )
            .await;
        });
        Ok(HelperConnection {
            reader: Box::new(FakeReader { rx: server_rx }),
            writer: Box::new(FakeWriter { tx: client_tx }),
            pid: Some(pid),
            process: Some(Box::new(FakeProcess {
                state: process_state,
            })),
        })
    }
}

#[derive(Default)]
struct ActiveSlot {
    job_id: Option<Uuid>,
    cancel: Option<oneshot::Sender<()>>,
}

struct JobDriver {
    job_id: Uuid,
    behavior: JobBehavior,
    server_tx: mpsc::UnboundedSender<ServerMsg>,
    active: Arc<Mutex<ActiveSlot>>,
    close: Arc<Notify>,
}

impl JobDriver {
    async fn run(self, mut cancel_rx: oneshot::Receiver<()>) {
        let job_id = self.job_id;
        match &self.behavior {
            JobBehavior::Success {
                progress,
                logs,
                delay,
                outcome,
            } => {
                for event in progress {
                    let _ = self.server_tx.send(ServerMsg::Progress {
                        job_id,
                        event: event.clone(),
                    });
                }
                for (seq, line) in logs.iter().enumerate() {
                    let _ = self.server_tx.send(ServerMsg::LogChunk {
                        job_id,
                        seq: seq as u64,
                        lines: vec![line.clone()],
                    });
                }
                if !delay.is_zero() {
                    let cancelled = tokio::select! {
                        _ = tokio::time::sleep(*delay) => false,
                        _ = &mut cancel_rx => true,
                    };
                    if cancelled {
                        let _ = self.server_tx.send(ServerMsg::Error {
                            job_id: Some(job_id),
                            error: HelperError::new("cancelled", "job was cancelled", false),
                        });
                        self.finish();
                        return;
                    }
                }
                let _ = self.server_tx.send(ServerMsg::Finished {
                    job_id,
                    outcome: outcome.clone(),
                });
            }
            JobBehavior::Error {
                progress,
                logs,
                error,
            } => {
                for event in progress {
                    let _ = self.server_tx.send(ServerMsg::Progress {
                        job_id,
                        event: event.clone(),
                    });
                }
                for (seq, line) in logs.iter().enumerate() {
                    let _ = self.server_tx.send(ServerMsg::LogChunk {
                        job_id,
                        seq: seq as u64,
                        lines: vec![line.clone()],
                    });
                }
                let _ = self.server_tx.send(ServerMsg::Error {
                    job_id: Some(job_id),
                    error: error.clone(),
                });
            }
            JobBehavior::LostAfterAccepted { delay } => {
                if !delay.is_zero() {
                    tokio::time::sleep(*delay).await;
                }
                self.finish();
                self.close.notify_one();
                return;
            }
            JobBehavior::Reject { .. }
            | JobBehavior::HangAccepted
            | JobBehavior::StuckAfterAccept => {}
        }
        self.finish();
    }

    fn finish(&self) {
        let mut slot = lock(&self.active);
        if slot.job_id == Some(self.job_id) {
            slot.job_id = None;
            slot.cancel = None;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_job_request(
    shared: &Arc<Mutex<FakeInner>>,
    active: &Arc<Mutex<ActiveSlot>>,
    server_tx: &mpsc::UnboundedSender<ServerMsg>,
    jobs: &mut VecDeque<JobBehavior>,
    handshaken: bool,
    close: &Arc<Notify>,
    action: &str,
    job_id: Uuid,
    spec: OpSpec,
) {
    lock(shared)
        .requests
        .push((action.to_owned(), job_id, spec));
    if !handshaken {
        let _ = server_tx.send(ServerMsg::Error {
            job_id: Some(job_id),
            error: HelperError::new("handshake_required", "Hello is required first", false),
        });
        return;
    }
    if lock(active).job_id.is_some() {
        let _ = server_tx.send(ServerMsg::Error {
            job_id: Some(job_id),
            error: HelperError::new("busy", "another job is already active", true),
        });
        return;
    }
    let behavior = jobs.pop_front().unwrap_or_else(JobBehavior::success);
    match behavior {
        JobBehavior::Reject { error } => {
            let _ = server_tx.send(ServerMsg::Error {
                job_id: Some(job_id),
                error,
            });
        }
        JobBehavior::HangAccepted => {
            let mut slot = lock(active);
            slot.job_id = Some(job_id);
            slot.cancel = None;
        }
        JobBehavior::StuckAfterAccept => {
            let _ = server_tx.send(ServerMsg::Accepted { job_id });
            let (cancel_tx, cancel_rx) = oneshot::channel();
            {
                let mut slot = lock(active);
                slot.job_id = Some(job_id);
                slot.cancel = Some(cancel_tx);
            }
            // Hold the receiver without ever reading it: `Cancel` is delivered but ignored.
            tokio::spawn(async move {
                let _keep = cancel_rx;
                std::future::pending::<()>().await;
            });
        }
        other => {
            let _ = server_tx.send(ServerMsg::Accepted { job_id });
            let (cancel_tx, cancel_rx) = oneshot::channel();
            {
                let mut slot = lock(active);
                slot.job_id = Some(job_id);
                slot.cancel = Some(cancel_tx);
            }
            let driver = JobDriver {
                job_id,
                behavior: other,
                server_tx: server_tx.clone(),
                active: Arc::clone(active),
                close: Arc::clone(close),
            };
            tokio::spawn(driver.run(cancel_rx));
        }
    }
}

async fn connection_loop(
    shared: Arc<Mutex<FakeInner>>,
    mut client_rx: mpsc::UnboundedReceiver<ClientMsg>,
    server_tx: mpsc::UnboundedSender<ServerMsg>,
    plan: FakeLaunch,
    request: HelperLaunchRequest,
    process: Arc<FakeProcessState>,
) {
    let active: Arc<Mutex<ActiveSlot>> = Arc::new(Mutex::new(ActiveSlot::default()));
    let close = Arc::new(Notify::new());
    let mut jobs = plan.jobs.clone();
    let mut handshaken = false;

    loop {
        tokio::select! {
            maybe = client_rx.recv() => {
                let Some(msg) = maybe else { break; };
                match msg {
                    ClientMsg::Hello(hello) => {
                        if handshaken {
                            continue;
                        }
                        match &plan.handshake {
                            HandshakeMode::Normal => {
                                if hello.protocol == PROTOCOL_VERSION
                                    && hello.nonce == request.nonce
                                    && hello.app_version == request.app_version
                                {
                                    handshaken = true;
                                    let _ = server_tx.send(ServerMsg::HelloAck(HelloAck {
                                        protocol: PROTOCOL_VERSION,
                                        helper_version: request.app_version.clone(),
                                        winget_version: plan.winget_version.clone(),
                                    }));
                                } else {
                                    let _ = server_tx.send(ServerMsg::Error {
                                        job_id: None,
                                        error: HelperError::new(
                                            "bad_nonce",
                                            format!(
                                                "handshake mismatch: protocol={} app_version={}",
                                                hello.protocol, hello.app_version
                                            ),
                                            false,
                                        ),
                                    });
                                    break;
                                }
                            }
                            HandshakeMode::WrongVersion => {
                                let _ = server_tx.send(ServerMsg::HelloAck(HelloAck {
                                    protocol: PROTOCOL_VERSION,
                                    helper_version: "9.9.9".to_owned(),
                                    winget_version: None,
                                }));
                            }
                            HandshakeMode::WrongProtocol => {
                                let _ = server_tx.send(ServerMsg::HelloAck(HelloAck {
                                    protocol: PROTOCOL_VERSION + 1,
                                    helper_version: request.app_version.clone(),
                                    winget_version: None,
                                }));
                            }
                            HandshakeMode::Error(error) => {
                                let _ = server_tx.send(ServerMsg::Error {
                                    job_id: None,
                                    error: error.clone(),
                                });
                                break;
                            }
                        }
                    }
                    ClientMsg::Ping => {
                        lock(&shared).pings += 1;
                        let _ = server_tx.send(ServerMsg::Pong);
                    }
                    ClientMsg::Shutdown => {
                        lock(&shared).shutdowns += 1;
                        let job_id = {
                            let mut slot = lock(&active);
                            slot.cancel.take();
                            slot.job_id.take()
                        };
                        if let Some(job_id) = job_id {
                            let _ = server_tx.send(ServerMsg::Error {
                                job_id: Some(job_id),
                                error: HelperError::new("cancelled", "helper is shutting down", false),
                            });
                        }
                        break;
                    }
                    ClientMsg::Cancel { job_id } => {
                        lock(&shared).cancels.push(job_id);
                        let mut slot = lock(&active);
                        if slot.job_id == Some(job_id) {
                            if let Some(tx) = slot.cancel.take() {
                                drop(slot);
                                let _ = tx.send(());
                            } else {
                                slot.job_id = None;
                                drop(slot);
                                let _ = server_tx.send(ServerMsg::Error {
                                    job_id: Some(job_id),
                                    error: HelperError::new("cancelled", "job was cancelled", false),
                                });
                            }
                        } else {
                            drop(slot);
                            let _ = server_tx.send(ServerMsg::Error {
                                job_id: Some(job_id),
                                error: HelperError::new("unknown_job", "unknown or finished job", false),
                            });
                        }
                    }
                    ClientMsg::Install { job_id, spec } => {
                        handle_job_request(
                            &shared, &active, &server_tx, &mut jobs, handshaken, &close,
                            "install", job_id, spec,
                        );
                    }
                    ClientMsg::Uninstall { job_id, spec } => {
                        handle_job_request(
                            &shared, &active, &server_tx, &mut jobs, handshaken, &close,
                            "uninstall", job_id, spec,
                        );
                    }
                    ClientMsg::Upgrade { job_id, spec } => {
                        handle_job_request(
                            &shared, &active, &server_tx, &mut jobs, handshaken, &close,
                            "upgrade", job_id, spec,
                        );
                    }
                }
            }
            _ = close.notified() => break,
        }
    }
    process.exited.store(true, Ordering::SeqCst);
}
