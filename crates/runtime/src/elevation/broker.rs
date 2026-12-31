//! `ElevationBroker`: owns the elevated helper connection and runs elevated jobs.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use helper_proto::{
    ClientHello, ClientMsg, HelloAck, HelperError, OpSpec, ServerMsg, PROTOCOL_VERSION,
};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior};
use wingui_core::{JobId, OpCtx, OpOutcome};

use crate::elevation::{
    build_pipe_name, current_client_sid, dispose_helper_connection, map_outcome,
    map_progress_event, parse_helper_log_line, validate_hello_ack, BrokerError, ElevatedAction,
    ElevationConfig, HelperConnection, HelperLaunchError, HelperProcess, HelperState,
    HelperTransport, HelperTransportError,
};
use crate::error::AppError;
use crate::events::{AppEvent, EventBus};

/// Callback invoked once the helper acknowledges a job (`Accepted`).
pub type AcceptedCallback = Box<dyn FnOnce() + Send>;

/// State guarded by a short-lived synchronous mutex.
struct SharedState {
    state: HelperState,
    /// Connection id the broker currently considers current (`Some` while a connection is
    /// registered, even while a job executes and the `Connection` is taken out of `conn`).
    current_conn: Option<u64>,
    active_job: Option<JobId>,
    next_conn_id: u64,
    /// Process handle of the current connection so `shutdown` can terminate it even if the
    /// execute future was aborted mid-job.
    process: Option<Arc<dyn HelperProcess>>,
}

enum Inbound {
    Frame(ServerMsg),
    Closed(HelperTransportError),
}

struct Connection {
    id: u64,
    out_tx: mpsc::UnboundedSender<ClientMsg>,
    incoming: mpsc::UnboundedReceiver<Inbound>,
    closed: Arc<AtomicBool>,
    process: Option<Arc<dyn HelperProcess>>,
    reader_join: JoinHandle<()>,
    writer_join: JoinHandle<()>,
}

impl Connection {
    fn send(&self, msg: ClientMsg) -> Result<(), HelperTransportError> {
        self.out_tx.send(msg).map_err(|_| {
            HelperTransportError::Closed("helper writer task is no longer running".to_owned())
        })
    }
}

async fn dispose_connection(mut conn: Connection, terminate: bool) {
    if terminate {
        if let Some(process) = &conn.process {
            process.terminate();
        }
    }
    conn.reader_join.abort();
    conn.writer_join.abort();
    let _ = (&mut conn.reader_join).await;
    let _ = (&mut conn.writer_join).await;
}

enum JobEnd {
    Finished(OpOutcome),
    Cancelled,
    FailedKeep(HelperError),
    InvalidRequestKeep(String),
    Drop {
        error: BrokerError,
        state: HelperState,
    },
}

/// Runtime owner of the elevated helper connection.
///
/// Only one elevated job runs at a time (`execute_lock`); afterwards the connection stays
/// open (state [`HelperState::Active`]) and is reused by the next job, including a fresh
/// `Hello`-less request after a successful/cancelled/helper-error job. Failures that break
/// the connection drop it and leave the broker `Unavailable { .. }`; the next job launches
/// the helper again.
pub struct ElevationBroker {
    transport: Arc<dyn HelperTransport>,
    bus: Arc<EventBus>,
    config: ElevationConfig,
    shared: Arc<Mutex<SharedState>>,
    conn: tokio::sync::Mutex<Option<Connection>>,
    execute_lock: tokio::sync::Mutex<()>,
}

impl std::fmt::Debug for ElevationBroker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ElevationBroker")
            .field("state", &self.state())
            .field("app_version", &self.config.app_version)
            .finish_non_exhaustive()
    }
}

impl ElevationBroker {
    /// Creates a broker with the given transport and configuration. No helper is launched
    /// until the first elevated job.
    pub fn new(
        transport: Arc<dyn HelperTransport>,
        bus: Arc<EventBus>,
        config: ElevationConfig,
    ) -> Self {
        Self {
            transport,
            bus,
            config,
            shared: Arc::new(Mutex::new(SharedState {
                state: HelperState::Inactive,
                current_conn: None,
                active_job: None,
                next_conn_id: 0,
                process: None,
            })),
            conn: tokio::sync::Mutex::new(None),
            execute_lock: tokio::sync::Mutex::new(()),
        }
    }

    /// Current helper state.
    pub fn state(&self) -> HelperState {
        self.lock_shared().state.clone()
    }

    /// Effective broker configuration.
    pub fn config(&self) -> &ElevationConfig {
        &self.config
    }

    fn lock_shared(&self) -> MutexGuard<'_, SharedState> {
        self.shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn set_state(&self, state: HelperState) {
        let mut shared = self.lock_shared();
        Self::set_state_locked(&mut shared, &self.bus, state);
    }

    fn set_state_locked(shared: &mut SharedState, bus: &EventBus, state: HelperState) {
        if shared.state != state {
            match &state {
                HelperState::Inactive => {
                    tracing::info!(state = "inactive", "elevated helper state changed");
                }
                HelperState::Starting => {
                    tracing::info!(state = "starting", "elevated helper state changed");
                }
                HelperState::Active {
                    version,
                    winget_version,
                    pid,
                } => {
                    tracing::info!(
                        state = "active",
                        version = %version,
                        winget_version = winget_version.as_deref().unwrap_or(""),
                        pid = ?pid,
                        "elevated helper state changed"
                    );
                }
                HelperState::Unavailable { code, message } => {
                    tracing::warn!(
                        state = "unavailable",
                        code = %code,
                        message = %message,
                        "elevated helper state changed"
                    );
                }
            }
            shared.state = state.clone();
            bus.emit(AppEvent::HelperStateChanged(state));
        }
    }

    /// Executes one elevated mutation.
    ///
    /// * serializes elevated jobs (one active job per helper connection);
    /// * launches/handshakes the helper lazily when no connection is open;
    /// * forwards `Progress` frames to `ctx.progress` (non-blocking), strips the
    ///   `[<stream>] ` prefix of `LogChunk` lines and writes them to `ctx.log`;
    /// * sends `Ping` every [`ElevationConfig::heartbeat_interval`] while the job runs;
    /// * on `ctx.cancel`, sends `Cancel { job_id }` once and waits for the terminal frame;
    /// * calls `on_accepted` synchronously when the helper sends `Accepted`.
    ///
    /// Successful jobs, cancellations and terminal helper errors (`Error { job_id: Some }`
    /// other than `busy`/`unknown_job`/`invalid_request`) keep the connection open for
    /// reuse. `HelperLost`, protocol violations, `busy`, timeouts and launch/handshake
    /// failures drop the connection (terminating the helper when appropriate).
    pub async fn execute<F>(
        &self,
        job_id: JobId,
        action: ElevatedAction,
        spec: OpSpec,
        ctx: OpCtx,
        on_accepted: F,
    ) -> Result<OpOutcome, BrokerError>
    where
        F: FnOnce() + Send + 'static,
    {
        let _guard = tokio::select! {
            biased;
            _ = ctx.cancel.cancelled() => return Err(BrokerError::Cancelled),
            guard = self.execute_lock.lock() => guard,
        };
        if ctx.cancel.is_cancelled() {
            return Err(BrokerError::Cancelled);
        }
        {
            let mut shared = self.lock_shared();
            shared.active_job = Some(job_id);
        }
        let on_accepted: AcceptedCallback = Box::new(on_accepted);
        let result = self
            .execute_locked(job_id, action, spec, &ctx, Some(on_accepted))
            .await;
        {
            let mut shared = self.lock_shared();
            shared.active_job = None;
        }
        result
    }

    /// Stops the helper: sends `Shutdown`, waits up to [`ElevationConfig::shutdown_timeout`]
    /// for a graceful exit and terminates the process otherwise. Returns
    /// [`AppError::Conflict`] when an elevated job is currently active.
    pub async fn stop(&self) -> Result<(), AppError> {
        let _guard = self
            .execute_lock
            .try_lock()
            .map_err(|_| AppError::Conflict("helper is busy with an active job".to_owned()))?;
        self.stop_locked().await;
        Ok(())
    }

    /// Stops the helper (same as [`ElevationBroker::stop`]); the next elevated job launches
    /// a fresh helper (UAC prompt).
    pub async fn restart(&self) -> Result<(), AppError> {
        self.stop().await
    }

    /// Stops the helper during application shutdown. Unlike [`ElevationBroker::stop`] this
    /// never fails: if an execute future is still running it is not waited on; the helper
    /// process is terminated and the state is reset to [`HelperState::Inactive`].
    pub async fn shutdown(&self) {
        match tokio::time::timeout(Duration::from_millis(250), self.execute_lock.lock()).await {
            Ok(_guard) => self.stop_locked().await,
            Err(_) => self.force_reset().await,
        }
    }

    async fn stop_locked(&self) {
        let taken = self.conn.lock().await.take();
        if let Some(mut conn) = taken {
            {
                let mut shared = self.lock_shared();
                if shared.current_conn == Some(conn.id) {
                    shared.current_conn = None;
                    shared.process = None;
                }
            }
            let _ = conn.send(ClientMsg::Shutdown);
            if let Some(process) = conn.process.clone() {
                let timeout = self.config.shutdown_timeout;
                let waiter = Arc::clone(&process);
                let exited = tokio::task::spawn_blocking(move || waiter.wait(timeout))
                    .await
                    .unwrap_or(false);
                if !exited {
                    process.terminate();
                    let waiter = Arc::clone(&process);
                    let _ = tokio::task::spawn_blocking(move || {
                        waiter.wait(Duration::from_millis(500))
                    })
                    .await;
                }
            } else {
                // No process handle: give the helper a chance to close the pipe itself
                // after `Shutdown` before the reader task is aborted.
                let _ =
                    tokio::time::timeout(self.config.shutdown_timeout, &mut conn.reader_join).await;
            }
            dispose_connection(conn, false).await;
        }
        // If an execute future was aborted mid-job (worker grace expired), its connection
        // was dropped without passing through `stop_locked`: terminate the lingering
        // process stored in the shared state so no helper outlives the service.
        let orphan = {
            let mut shared = self.lock_shared();
            shared.current_conn = None;
            shared.active_job = None;
            shared.process.take()
        };
        if let Some(process) = orphan {
            process.terminate();
            let waiter = Arc::clone(&process);
            let _ =
                tokio::task::spawn_blocking(move || waiter.wait(Duration::from_millis(500))).await;
        }
        self.set_state(HelperState::Inactive);
    }

    async fn force_reset(&self) {
        let process = {
            let mut shared = self.lock_shared();
            shared.current_conn = None;
            shared.active_job = None;
            shared.process.take()
        };
        if let Some(process) = process {
            process.terminate();
        }
        let taken = self.conn.lock().await.take();
        if let Some(conn) = taken {
            dispose_connection(conn, false).await;
        }
        self.set_state(HelperState::Inactive);
    }

    async fn execute_locked(
        &self,
        job_id: JobId,
        action: ElevatedAction,
        spec: OpSpec,
        ctx: &OpCtx,
        on_accepted: Option<AcceptedCallback>,
    ) -> Result<OpOutcome, BrokerError> {
        let mut conn = self.ensure_connection(ctx).await?;
        if let Err(error) = conn.send(action.request_message(job_id, spec)) {
            let state = HelperState::Unavailable {
                code: "helper_lost".to_owned(),
                message: error.to_string(),
            };
            self.dispose_and_set(conn, state, true).await;
            return Err(BrokerError::HelperLost);
        }
        match self.job_loop(&mut conn, job_id, ctx, on_accepted).await {
            JobEnd::Finished(outcome) => {
                self.restore_connection(conn).await;
                Ok(outcome)
            }
            JobEnd::Cancelled => {
                self.restore_connection(conn).await;
                Err(BrokerError::Cancelled)
            }
            JobEnd::FailedKeep(error) => {
                self.restore_connection(conn).await;
                Err(BrokerError::Helper {
                    code: error.code,
                    message: error.message,
                    retryable: error.retryable,
                    details: error.details,
                })
            }
            JobEnd::InvalidRequestKeep(message) => {
                self.restore_connection(conn).await;
                Err(BrokerError::InvalidRequest(message))
            }
            JobEnd::Drop { error, state } => {
                self.dispose_and_set(conn, state, true).await;
                Err(error)
            }
        }
    }

    async fn restore_connection(&self, conn: Connection) {
        let keep = self.lock_shared().current_conn == Some(conn.id);
        if keep {
            let replaced = self.conn.lock().await.replace(conn);
            if let Some(previous) = replaced {
                dispose_connection(previous, true).await;
            }
        } else {
            dispose_connection(conn, true).await;
        }
    }

    async fn dispose_and_set(&self, conn: Connection, state: HelperState, terminate: bool) {
        {
            let mut shared = self.lock_shared();
            if shared.current_conn == Some(conn.id) {
                shared.current_conn = None;
                shared.process = None;
                Self::set_state_locked(&mut shared, &self.bus, state);
            }
        }
        dispose_connection(conn, terminate).await;
    }

    async fn ensure_connection(&self, ctx: &OpCtx) -> Result<Connection, BrokerError> {
        let existing = self.conn.lock().await.take();
        if let Some(conn) = existing {
            if !conn.closed.load(Ordering::SeqCst) {
                return Ok(conn);
            }
            {
                let mut shared = self.lock_shared();
                if shared.current_conn == Some(conn.id) {
                    shared.current_conn = None;
                    shared.process = None;
                }
            }
            dispose_connection(conn, false).await;
        }
        if ctx.cancel.is_cancelled() {
            return Err(BrokerError::Cancelled);
        }
        self.set_state(HelperState::Starting);
        let (conn, _ack) = self.launch_and_handshake(ctx).await?;
        Ok(conn)
    }

    async fn race_launch(
        &self,
        request: crate::elevation::HelperLaunchRequest,
        ctx: &OpCtx,
    ) -> Result<HelperConnection, BrokerError> {
        let (tx, mut rx) = oneshot::channel::<Result<HelperConnection, HelperLaunchError>>();
        let cancel = ctx.cancel.clone();
        let transport = Arc::clone(&self.transport);
        tokio::spawn(async move {
            let result = transport.launch(request).await;
            if cancel.is_cancelled() {
                if let Ok(connection) = result {
                    dispose_helper_connection(connection, true);
                }
                return;
            }
            match tx.send(result) {
                Ok(()) => {}
                Err(Ok(connection)) => dispose_helper_connection(connection, true),
                Err(Err(_)) => {}
            }
        });

        enum LaunchRace {
            Cancelled,
            Done(Option<Result<HelperConnection, HelperLaunchError>>),
        }
        let race = tokio::select! {
            biased;
            _ = ctx.cancel.cancelled() => LaunchRace::Cancelled,
            result = &mut rx => LaunchRace::Done(result.ok()),
        };
        match race {
            LaunchRace::Cancelled => {
                // Keep draining the launch result in the background: if the helper connects
                // after the cancellation, it is terminated immediately.
                tokio::spawn(async move {
                    if let Ok(Ok(connection)) = rx.await {
                        dispose_helper_connection(connection, true);
                    }
                });
                self.set_state(HelperState::Inactive);
                Err(BrokerError::Cancelled)
            }
            LaunchRace::Done(Some(Ok(connection))) => Ok(connection),
            LaunchRace::Done(Some(Err(error))) => {
                let error = BrokerError::Launch(error);
                self.set_state(error.failure_state().unwrap_or(HelperState::Inactive));
                Err(error)
            }
            LaunchRace::Done(None) => {
                let error = BrokerError::Launch(HelperLaunchError::Other(
                    "helper launch task ended unexpectedly".to_owned(),
                ));
                self.set_state(error.failure_state().unwrap_or(HelperState::Inactive));
                Err(error)
            }
        }
    }

    async fn launch_and_handshake(
        &self,
        ctx: &OpCtx,
    ) -> Result<(Connection, HelloAck), BrokerError> {
        let nonce = helper_proto::try_generate_nonce().map_err(|error| {
            let error = BrokerError::Launch(HelperLaunchError::Other(format!(
                "failed to generate helper nonce: {error}"
            )));
            self.set_state(error.failure_state().unwrap_or(HelperState::Inactive));
            error
        })?;
        let random = helper_proto::try_generate_nonce().map_err(|error| {
            let error = BrokerError::Launch(HelperLaunchError::Other(format!(
                "failed to generate pipe name randomness: {error}"
            )));
            self.set_state(error.failure_state().unwrap_or(HelperState::Inactive));
            error
        })?;
        let pipe_name = build_pipe_name(std::process::id(), &random);
        let client_sid = current_client_sid().map_err(|message| {
            let error = BrokerError::Launch(HelperLaunchError::Other(format!(
                "failed to resolve the current user SID: {message}"
            )));
            self.set_state(error.failure_state().unwrap_or(HelperState::Inactive));
            error
        })?;
        let request = crate::elevation::HelperLaunchRequest {
            pipe_name,
            nonce: nonce.clone(),
            app_version: self.config.app_version.clone(),
            client_sid,
            connect_timeout: self.config.launch_timeout,
        };
        let connection = self.race_launch(request, ctx).await?;
        let HelperConnection {
            mut reader,
            mut writer,
            pid,
            process,
        } = connection;

        enum HandshakeRace {
            Cancelled,
            Done(Result<Result<ServerMsg, HelperTransportError>, tokio::time::error::Elapsed>),
        }
        let hello = ClientMsg::Hello(ClientHello {
            protocol: PROTOCOL_VERSION,
            app_version: self.config.app_version.clone(),
            nonce,
        });
        let timeout = self.config.handshake_timeout;
        let race = tokio::select! {
            biased;
            _ = ctx.cancel.cancelled() => HandshakeRace::Cancelled,
            result = tokio::time::timeout(timeout, async {
                writer.send(hello).await?;
                reader.recv().await
            }) => HandshakeRace::Done(result),
        };

        let ack = match race {
            HandshakeRace::Cancelled => {
                dispose_helper_connection(
                    HelperConnection {
                        reader,
                        writer,
                        pid,
                        process,
                    },
                    true,
                );
                self.set_state(HelperState::Inactive);
                return Err(BrokerError::Cancelled);
            }
            HandshakeRace::Done(Err(_elapsed)) => {
                dispose_helper_connection(
                    HelperConnection {
                        reader,
                        writer,
                        pid,
                        process,
                    },
                    true,
                );
                let error = BrokerError::Timeout("handshake".to_owned());
                self.set_state(error.failure_state().unwrap_or(HelperState::Inactive));
                return Err(error);
            }
            HandshakeRace::Done(Ok(Err(transport_error))) => {
                dispose_helper_connection(
                    HelperConnection {
                        reader,
                        writer,
                        pid,
                        process,
                    },
                    true,
                );
                let error = BrokerError::Handshake {
                    code: "helper_handshake_failed".to_owned(),
                    message: format!("helper handshake failed: {transport_error}"),
                };
                self.set_state(error.failure_state().unwrap_or(HelperState::Inactive));
                return Err(error);
            }
            HandshakeRace::Done(Ok(Ok(ServerMsg::HelloAck(ack)))) => {
                match validate_hello_ack(&ack, PROTOCOL_VERSION, &self.config.app_version) {
                    Ok(()) => ack,
                    Err(error) => {
                        dispose_helper_connection(
                            HelperConnection {
                                reader,
                                writer,
                                pid,
                                process,
                            },
                            true,
                        );
                        self.set_state(error.failure_state().unwrap_or(HelperState::Inactive));
                        return Err(error);
                    }
                }
            }
            HandshakeRace::Done(Ok(Ok(ServerMsg::Error { error, .. }))) => {
                dispose_helper_connection(
                    HelperConnection {
                        reader,
                        writer,
                        pid,
                        process,
                    },
                    true,
                );
                let code = match error.code.as_str() {
                    "version_mismatch" => "helper_version_mismatch",
                    "protocol_mismatch" => "helper_protocol_error",
                    _ => "helper_handshake_failed",
                }
                .to_owned();
                let message = if error.message.is_empty() {
                    format!("helper handshake error [{}]", error.code)
                } else {
                    format!("helper handshake error [{}]: {}", error.code, error.message)
                };
                let error = BrokerError::Handshake { code, message };
                self.set_state(error.failure_state().unwrap_or(HelperState::Inactive));
                return Err(error);
            }
            HandshakeRace::Done(Ok(Ok(other))) => {
                dispose_helper_connection(
                    HelperConnection {
                        reader,
                        writer,
                        pid,
                        process,
                    },
                    true,
                );
                let error = BrokerError::Handshake {
                    code: "helper_protocol_error".to_owned(),
                    message: format!("unexpected helper frame during handshake: {other:?}"),
                };
                self.set_state(error.failure_state().unwrap_or(HelperState::Inactive));
                return Err(error);
            }
        };

        let process: Option<Arc<dyn HelperProcess>> = process.map(Arc::from);
        let conn_id = {
            let mut shared = self.lock_shared();
            shared.next_conn_id += 1;
            let conn_id = shared.next_conn_id;
            shared.current_conn = Some(conn_id);
            shared.process = process.clone();
            conn_id
        };

        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<ClientMsg>();
        let (in_tx, in_rx) = mpsc::unbounded_channel::<Inbound>();
        let closed = Arc::new(AtomicBool::new(false));

        let writer_closed = Arc::clone(&closed);
        let writer_in_tx = in_tx.clone();
        let writer_join = tokio::spawn(async move {
            while let Some(msg) = out_rx.recv().await {
                if let Err(error) = writer.send(msg).await {
                    writer_closed.store(true, Ordering::SeqCst);
                    let _ = writer_in_tx.send(Inbound::Closed(error));
                    break;
                }
            }
        });

        let reader_closed = Arc::clone(&closed);
        let reader_shared = Arc::clone(&self.shared);
        let reader_bus = Arc::clone(&self.bus);
        let reader_join = tokio::spawn(async move {
            loop {
                match reader.recv().await {
                    Ok(msg) => {
                        if in_tx.send(Inbound::Frame(msg)).is_err() {
                            break;
                        }
                    }
                    Err(error) => {
                        let _ = in_tx.send(Inbound::Closed(error));
                        break;
                    }
                }
            }
            reader_closed.store(true, Ordering::SeqCst);
            Self::on_connection_closed(&reader_shared, &reader_bus, conn_id);
        });

        {
            let mut shared = self.lock_shared();
            Self::set_state_locked(
                &mut shared,
                &self.bus,
                HelperState::Active {
                    version: ack.helper_version.clone(),
                    winget_version: ack.winget_version.clone(),
                    pid,
                },
            );
        }

        Ok((
            Connection {
                id: conn_id,
                out_tx,
                incoming: in_rx,
                closed,
                process,
                reader_join,
                writer_join,
            },
            ack,
        ))
    }

    fn on_connection_closed(shared: &Mutex<SharedState>, bus: &EventBus, conn_id: u64) {
        let mut shared = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if shared.current_conn == Some(conn_id) && shared.active_job.is_none() {
            shared.current_conn = None;
            shared.process = None;
            Self::set_state_locked(&mut shared, bus, HelperState::Inactive);
        }
    }

    async fn job_loop(
        &self,
        conn: &mut Connection,
        job_id: JobId,
        ctx: &OpCtx,
        mut on_accepted: Option<AcceptedCallback>,
    ) -> JobEnd {
        let job_uuid = job_id.as_uuid();
        let mut accepted = false;
        let mut cancel_sent = false;
        let mut cancel_deadline: Option<Instant> = None;
        let accepted_deadline = Instant::now() + self.config.accepted_timeout;
        let heartbeat_period = if self.config.heartbeat_interval.is_zero() {
            Duration::from_secs(10)
        } else {
            self.config.heartbeat_interval
        };
        let mut heartbeat =
            tokio::time::interval_at(Instant::now() + heartbeat_period, heartbeat_period);
        heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                biased;
                inbound = conn.incoming.recv() => {
                    let Some(inbound) = inbound else {
                        return JobEnd::Drop {
                            error: BrokerError::HelperLost,
                            state: HelperState::Unavailable {
                                code: "helper_lost".to_owned(),
                                message: "helper connection closed".to_owned(),
                            },
                        };
                    };
                    match inbound {
                        Inbound::Closed(error) => {
                            return JobEnd::Drop {
                                error: BrokerError::HelperLost,
                                state: HelperState::Unavailable {
                                    code: "helper_lost".to_owned(),
                                    message: error.to_string(),
                                },
                            };
                        }
                        Inbound::Frame(msg) => match msg {
                            ServerMsg::Pong => {}
                            ServerMsg::Progress { job_id: id, event } if id == job_uuid => {
                                if accepted {
                                    if let Some(event) = map_progress_event(event) {
                                        let _ = ctx.progress.try_send(event);
                                    }
                                }
                            }
                            ServerMsg::LogChunk { job_id: id, lines, .. } if id == job_uuid => {
                                if accepted {
                                    for line in &lines {
                                        let (stream, text) = parse_helper_log_line(line);
                                        ctx.log.line(stream, text);
                                    }
                                }
                            }
                            ServerMsg::Accepted { job_id: id } if id == job_uuid => {
                                if !accepted {
                                    accepted = true;
                                    if let Some(callback) = on_accepted.take() {
                                        callback();
                                    }
                                }
                            }
                            ServerMsg::Finished { job_id: id, outcome } if id == job_uuid => {
                                return JobEnd::Finished(map_outcome(outcome));
                            }
                            ServerMsg::Error { job_id: Some(id), error } if id == job_uuid => {
                                match error.code.as_str() {
                                    "cancelled" => return JobEnd::Cancelled,
                                    "busy" => {
                                        return JobEnd::Drop {
                                            error: BrokerError::Busy,
                                            state: HelperState::Unavailable {
                                                code: "helper_busy".to_owned(),
                                                message: "the helper is busy with another job".to_owned(),
                                            },
                                        };
                                    }
                                    "unknown_job" => {
                                        let message = format!(
                                            "helper does not know job {job_uuid}: {}",
                                            error.message
                                        );
                                        return JobEnd::Drop {
                                            error: BrokerError::Protocol(message.clone()),
                                            state: HelperState::Unavailable {
                                                code: "helper_protocol_error".to_owned(),
                                                message,
                                            },
                                        };
                                    }
                                    "invalid_request" => {
                                        return JobEnd::InvalidRequestKeep(error.message);
                                    }
                                    _ => return JobEnd::FailedKeep(error),
                                }
                            }
                            ServerMsg::Error { job_id: None, error } => {
                                let message = format!(
                                    "helper connection error [{}]: {}",
                                    error.code, error.message
                                );
                                return JobEnd::Drop {
                                    error: BrokerError::Protocol(message.clone()),
                                    state: HelperState::Unavailable {
                                        code: "helper_protocol_error".to_owned(),
                                        message,
                                    },
                                };
                            }
                            ServerMsg::HelloAck(_) => {
                                let message = "unexpected hello_ack after handshake".to_owned();
                                return JobEnd::Drop {
                                    error: BrokerError::Protocol(message.clone()),
                                    state: HelperState::Unavailable {
                                        code: "helper_protocol_error".to_owned(),
                                        message,
                                    },
                                };
                            }
                            // Frames for other jobs are ignored.
                            _ => {}
                        },
                    }
                }
                () = tokio::time::sleep_until(accepted_deadline), if !accepted => {
                    let message = format!(
                        "helper did not accept the job within {:?}",
                        self.config.accepted_timeout
                    );
                    return JobEnd::Drop {
                        error: BrokerError::Timeout("accepted".to_owned()),
                        state: HelperState::Unavailable {
                            code: "helper_timeout".to_owned(),
                            message,
                        },
                    };
                }
                _ = heartbeat.tick() => {
                    if let Err(error) = conn.send(ClientMsg::Ping) {
                        return JobEnd::Drop {
                            error: BrokerError::HelperLost,
                            state: HelperState::Unavailable {
                                code: "helper_lost".to_owned(),
                                message: error.to_string(),
                            },
                        };
                    }
                }
                _ = ctx.cancel.cancelled(), if !cancel_sent => {
                    cancel_sent = true;
                    cancel_deadline = Some(Instant::now() + self.config.cancel_timeout);
                    if let Err(error) = conn.send(ClientMsg::Cancel { job_id: job_uuid }) {
                        return JobEnd::Drop {
                            error: BrokerError::HelperLost,
                            state: HelperState::Unavailable {
                                code: "helper_lost".to_owned(),
                                message: error.to_string(),
                            },
                        };
                    }
                }
                () = sleep_until_opt(cancel_deadline), if cancel_sent => {
                    let message = format!(
                        "helper did not finish the cancelled job within {:?}",
                        self.config.cancel_timeout
                    );
                    return JobEnd::Drop {
                        error: BrokerError::Cancelled,
                        state: HelperState::Unavailable {
                            code: "helper_timeout".to_owned(),
                            message,
                        },
                    };
                }
            }
        }
    }
}

async fn sleep_until_opt(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending::<()>().await,
    }
}
