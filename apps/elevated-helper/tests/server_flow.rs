//! In-process tests of the helper server loop (`wingui_helper::run_server`)
//! against the real named pipe transport from `wingui-platform-win` and the
//! scripted `FakeProvider` from `wingui-testkit`.
//!
//! The elevated binary is never launched: the server runs inside the test
//! process at medium integrity, so no UAC prompt is involved. The pipe is
//! created with a DACL for the current user SID and the helper verifies the
//! client SID/image through impersonation.

use std::sync::Arc;
use std::time::{Duration, Instant};

use helper_proto::{
    generate_nonce, ClientHello, ClientMsg, FrameError, HelloAck, InstallMode, OpSpec, Scope,
    ServerMsg, PROTOCOL_VERSION,
};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use uuid::Uuid;
use wingui_core::{
    InstallMode as CoreInstallMode, InstallScope, PackageProvider, ProviderError, Version,
};
use wingui_helper::{run_server, HelperConfig, ServerError, ServerExit, HELPER_VERSION};
use wingui_platform_win::pipe::PipeClient;
use wingui_platform_win::security::current_user_sid_string;
use wingui_testkit::{tempdir, FakeProvider};

const IO_TIMEOUT: Duration = Duration::from_secs(10);
/// Version reported by `FakeProvider::demo()` in `ProviderStatus::Ready`.
const FAKE_PROVIDER_VERSION: &str = "1.0.0-fake";

fn unique_pipe_name(tag: &str) -> String {
    format!(
        "win-package-hub-helper-test-{tag}-{}",
        Uuid::new_v4().simple()
    )
}

fn current_sid() -> String {
    current_user_sid_string().expect("failed to read current user SID")
}

fn test_config(pipe_name: &str, nonce: &str, idle_timeout: Duration) -> HelperConfig {
    HelperConfig {
        pipe_name: pipe_name.to_owned(),
        nonce: nonce.to_owned(),
        app_version: HELPER_VERSION.to_owned(),
        idle_timeout,
        client_sid: Some(current_sid()),
        log_file: None,
        require_client_name: None,
    }
}

type ServerHandle = JoinHandle<Result<ServerExit, ServerError>>;

/// Spawns `run_server` with an external shutdown signal; send on the returned
/// sender to stop it. The fake provider is coerced to `Arc<dyn PackageProvider>`.
fn spawn_server(
    config: HelperConfig,
    fake: &Arc<FakeProvider>,
) -> (ServerHandle, oneshot::Sender<()>) {
    let provider: Arc<dyn PackageProvider> = fake.clone();
    let (tx, rx) = oneshot::channel::<()>();
    let handle = tokio::spawn(async move {
        run_server(config, provider, async move {
            let _ = rx.await;
        })
        .await
    });
    (handle, tx)
}

async fn connect(pipe_name: &str) -> PipeClient {
    PipeClient::connect(pipe_name, Duration::from_secs(5))
        .await
        .expect("failed to connect to the helper pipe")
}

async fn recv(client: &mut PipeClient) -> ServerMsg {
    timeout(IO_TIMEOUT, client.recv_frame::<ServerMsg>())
        .await
        .expect("timed out waiting for a server message")
        .expect("failed to receive a server message")
}

fn hello_msg(nonce: &str) -> ClientMsg {
    ClientMsg::Hello(ClientHello {
        protocol: PROTOCOL_VERSION,
        app_version: HELPER_VERSION.to_owned(),
        nonce: nonce.to_owned(),
    })
}

/// `OpSpec` for the `FakeProvider` (whose provider id is `fake`).
fn fake_spec(id: &str) -> OpSpec {
    OpSpec {
        provider: "fake".to_owned(),
        id: id.to_owned(),
        source: Some("winget".to_owned()),
        version: None,
        scope: Scope::Machine,
        mode: InstallMode::Silent,
        install_location: None,
        accept_package_agreements: true,
        skip_dependencies: false,
    }
}

fn expected_ack() -> HelloAck {
    HelloAck {
        protocol: PROTOCOL_VERSION,
        helper_version: HELPER_VERSION.to_owned(),
        winget_version: Some(FAKE_PROVIDER_VERSION.to_owned()),
    }
}

async fn handshake(client: &mut PipeClient, nonce: &str) {
    client
        .send_frame(&hello_msg(nonce))
        .await
        .expect("send Hello failed");
    match recv(client).await {
        ServerMsg::HelloAck(ack) => assert_eq!(ack, expected_ack()),
        other => panic!("expected HelloAck, got {other:?}"),
    }
}

async fn expect_closed(client: &mut PipeClient) {
    let closed = timeout(IO_TIMEOUT, client.recv_frame::<ServerMsg>())
        .await
        .expect("timed out waiting for the helper to close the connection");
    assert!(
        matches!(
            closed,
            Err(FrameError::UnexpectedEof) | Err(FrameError::Io(_))
        ),
        "expected a closed pipe, got {closed:?}"
    );
}

async fn shutdown_and_wait(client: &mut PipeClient, server_task: ServerHandle) {
    client
        .send_frame(&ClientMsg::Shutdown)
        .await
        .expect("send Shutdown failed");
    let exit = timeout(IO_TIMEOUT, server_task)
        .await
        .expect("server did not stop after Shutdown")
        .expect("server task panicked")
        .expect("server returned an error");
    assert_eq!(exit, ServerExit::Shutdown);
}

/// Reads messages until the terminal message (`Finished` or job-scoped
/// `Error`) for `job_id`, returning all messages including the terminal one.
async fn read_job(client: &mut PipeClient, job_id: Uuid) -> Vec<ServerMsg> {
    let mut messages = Vec::new();
    loop {
        let msg = recv(client).await;
        let terminal = match &msg {
            ServerMsg::Finished { job_id: id, .. } if *id == job_id => true,
            ServerMsg::Error {
                job_id: Some(id), ..
            } if *id == job_id => true,
            _ => false,
        };
        messages.push(msg);
        if terminal {
            return messages;
        }
    }
}

/// Asserts the canonical job message shape: `Accepted` first, only
/// `Progress`/`LogChunk` in between (with contiguous `LogChunk.seq` starting
/// at 0), terminal message last. Returns `(progress_count, log_chunk_count)`.
fn assert_job_shape(job_id: Uuid, messages: &[ServerMsg]) -> (usize, usize) {
    assert!(
        matches!(messages.first(), Some(ServerMsg::Accepted { job_id: id }) if *id == job_id),
        "first message must be Accepted for {job_id}, got {:?}",
        messages.first()
    );
    let Some((terminal, middle)) = messages.split_last() else {
        panic!("no messages");
    };
    assert!(
        matches!(
            terminal,
            ServerMsg::Finished { job_id: id, .. }
                | ServerMsg::Error { job_id: Some(id), .. } if *id == job_id
        ),
        "last message must be terminal for {job_id}, got {terminal:?}"
    );
    let mut progress = 0usize;
    let mut logs = 0usize;
    for msg in middle.iter().skip(1) {
        match msg {
            ServerMsg::Progress { job_id: id, .. } => {
                assert_eq!(*id, job_id);
                progress += 1;
            }
            ServerMsg::LogChunk {
                job_id: id,
                seq,
                lines,
            } => {
                assert_eq!(*id, job_id);
                assert_eq!(*seq, logs as u64, "LogChunk seq must be contiguous from 0");
                assert!(!lines.is_empty(), "LogChunk must carry at least one line");
                for line in lines {
                    assert!(
                        line.starts_with('['),
                        "log line must be formatted as [stream] text: {line:?}"
                    );
                }
                logs += 1;
            }
            other => panic!("unexpected message in the middle of a job: {other:?}"),
        }
    }
    (progress, logs)
}

fn assert_finished(messages: &[ServerMsg]) -> &helper_proto::OpOutcome {
    match messages.last() {
        Some(ServerMsg::Finished { outcome, .. }) => outcome,
        other => panic!("expected terminal Finished, got {other:?}"),
    }
}

fn assert_terminal_error(messages: &[ServerMsg], job_id: Uuid) -> &helper_proto::HelperError {
    match messages.last() {
        Some(ServerMsg::Error {
            job_id: Some(id),
            error,
        }) if *id == job_id => error,
        other => panic!("expected terminal Error for {job_id}, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// T0.4 flow tests, updated for the T4.1 server
// ---------------------------------------------------------------------------

#[tokio::test]
async fn handshake_ping_and_shutdown() {
    let pipe_name = unique_pipe_name("flow");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    let (server_task, _shutdown_tx) = spawn_server(
        test_config(&pipe_name, &nonce, Duration::from_secs(30)),
        &fake,
    );

    let mut client = connect(&pipe_name).await;
    handshake(&mut client, &nonce).await;

    client
        .send_frame(&ClientMsg::Ping)
        .await
        .expect("send Ping failed");
    assert_eq!(recv(&mut client).await, ServerMsg::Pong);

    // A second Hello on an authenticated connection is an error, but the
    // connection stays usable.
    client
        .send_frame(&hello_msg(&nonce))
        .await
        .expect("send second Hello failed");
    match recv(&mut client).await {
        ServerMsg::Error {
            job_id: None,
            error,
        } => assert_eq!(error.code, "unexpected_message"),
        other => panic!("expected unexpected_message error, got {other:?}"),
    }

    client
        .send_frame(&ClientMsg::Ping)
        .await
        .expect("send Ping failed");
    assert_eq!(recv(&mut client).await, ServerMsg::Pong);

    shutdown_and_wait(&mut client, server_task).await;
}

#[tokio::test]
async fn handshake_errors_send_error_close_connection_and_server_keeps_serving() {
    let pipe_name = unique_pipe_name("bad-handshake");
    let nonce = generate_nonce();
    let wrong_nonce = "f".repeat(64);
    assert_ne!(nonce, wrong_nonce);
    let fake = Arc::new(FakeProvider::demo());
    let (server_task, _shutdown_tx) = spawn_server(
        test_config(&pipe_name, &nonce, Duration::from_secs(30)),
        &fake,
    );

    let cases: Vec<(ClientMsg, &str)> = vec![
        (
            ClientMsg::Hello(ClientHello {
                protocol: PROTOCOL_VERSION,
                app_version: HELPER_VERSION.to_owned(),
                nonce: wrong_nonce,
            }),
            "bad_nonce",
        ),
        (
            ClientMsg::Hello(ClientHello {
                protocol: PROTOCOL_VERSION + 1,
                app_version: HELPER_VERSION.to_owned(),
                nonce: nonce.clone(),
            }),
            "protocol_mismatch",
        ),
        (
            ClientMsg::Hello(ClientHello {
                protocol: PROTOCOL_VERSION,
                app_version: "9.9.9".to_owned(),
                nonce: nonce.clone(),
            }),
            "version_mismatch",
        ),
        (ClientMsg::Ping, "handshake_required"),
    ];

    for (msg, expected_code) in cases {
        let mut client = connect(&pipe_name).await;
        client
            .send_frame(&msg)
            .await
            .expect("send first frame failed");
        match recv(&mut client).await {
            ServerMsg::Error {
                job_id: None,
                error,
            } => {
                assert_eq!(error.code, expected_code, "case {msg:?}");
                assert!(!error.retryable, "case {msg:?}");
            }
            other => panic!("case {msg:?}: expected Error, got {other:?}"),
        }
        // The helper must close the connection after a rejected handshake.
        expect_closed(&mut client).await;
    }

    // After all rejected attempts, a valid handshake still succeeds.
    let mut client = connect(&pipe_name).await;
    handshake(&mut client, &nonce).await;
    shutdown_and_wait(&mut client, server_task).await;
}

#[tokio::test]
async fn client_can_disconnect_and_reconnect_without_shutdown() {
    let pipe_name = unique_pipe_name("reconnect");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    let (server_task, _shutdown_tx) = spawn_server(
        test_config(&pipe_name, &nonce, Duration::from_secs(30)),
        &fake,
    );

    let mut first = connect(&pipe_name).await;
    handshake(&mut first, &nonce).await;
    first
        .send_frame(&ClientMsg::Ping)
        .await
        .expect("send Ping failed");
    assert_eq!(recv(&mut first).await, ServerMsg::Pong);
    drop(first); // abrupt disconnect: the server must survive and accept again

    let mut second = connect(&pipe_name).await;
    handshake(&mut second, &nonce).await;
    second
        .send_frame(&ClientMsg::Ping)
        .await
        .expect("send Ping failed");
    assert_eq!(recv(&mut second).await, ServerMsg::Pong);
    shutdown_and_wait(&mut second, server_task).await;
}

#[tokio::test]
async fn exits_by_idle_timeout_when_no_client_connects() {
    let pipe_name = unique_pipe_name("idle-accept");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    let (server_task, _shutdown_tx) = spawn_server(
        test_config(&pipe_name, &nonce, Duration::from_millis(700)),
        &fake,
    );

    let started = Instant::now();
    let exit = timeout(Duration::from_secs(5), server_task)
        .await
        .expect("server did not exit by idle timeout")
        .expect("server task panicked")
        .expect("server returned an error");
    assert_eq!(exit, ServerExit::IdleTimeout);
    assert!(started.elapsed() >= Duration::from_millis(600));
}

#[tokio::test]
async fn idle_timeout_while_connected_closes_connection_and_exits() {
    let pipe_name = unique_pipe_name("idle-connected");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    let (server_task, _shutdown_tx) = spawn_server(
        test_config(&pipe_name, &nonce, Duration::from_millis(600)),
        &fake,
    );

    let mut client = connect(&pipe_name).await;
    handshake(&mut client, &nonce).await;

    // Stay silent (no Ping): the helper drops the connection and exits.
    expect_closed(&mut client).await;

    let exit = timeout(Duration::from_secs(5), server_task)
        .await
        .expect("server did not exit by idle timeout")
        .expect("server task panicked")
        .expect("server returned an error");
    assert_eq!(exit, ServerExit::IdleTimeout);
}

#[tokio::test]
async fn external_shutdown_future_stops_server_while_client_is_connected() {
    let pipe_name = unique_pipe_name("external-shutdown");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    let (server_task, shutdown_tx) = spawn_server(
        test_config(&pipe_name, &nonce, Duration::from_secs(30)),
        &fake,
    );

    let mut client = connect(&pipe_name).await;
    handshake(&mut client, &nonce).await;

    shutdown_tx.send(()).expect("server already stopped");
    let exit = timeout(IO_TIMEOUT, server_task)
        .await
        .expect("server did not stop on external shutdown")
        .expect("server task panicked")
        .expect("server returned an error");
    assert_eq!(exit, ServerExit::ExternalShutdown);
}

// ---------------------------------------------------------------------------
// T4.1 job execution tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn install_streams_accepted_progress_logs_and_finished() {
    let pipe_name = unique_pipe_name("install");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    let (server_task, _shutdown_tx) = spawn_server(
        test_config(&pipe_name, &nonce, Duration::from_secs(30)),
        &fake,
    );

    let mut client = connect(&pipe_name).await;
    handshake(&mut client, &nonce).await;

    let job_id = Uuid::now_v7();
    client
        .send_frame(&ClientMsg::Install {
            job_id,
            spec: fake_spec("7zip.7zip"),
        })
        .await
        .expect("send Install failed");

    let messages = read_job(&mut client, job_id).await;
    let (progress, logs) = assert_job_shape(job_id, &messages);
    assert!(progress >= 1, "expected at least one Progress message");
    assert!(logs >= 1, "expected at least one LogChunk message");
    let outcome = assert_finished(&messages);
    assert_eq!(outcome.installed_version.as_deref(), Some("24.09"));
    assert!(!outcome.reboot_required);
    assert!(!outcome.already_satisfied);

    assert_eq!(
        fake.installed_version("7zip.7zip"),
        Some(Version::new("24.09"))
    );

    // No stray frames after Finished: the next reply to Ping is Pong.
    client
        .send_frame(&ClientMsg::Ping)
        .await
        .expect("send Ping failed");
    assert_eq!(recv(&mut client).await, ServerMsg::Pong);

    shutdown_and_wait(&mut client, server_task).await;
}

#[tokio::test]
async fn uninstall_streams_finished_and_removes_package() {
    let pipe_name = unique_pipe_name("uninstall");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    let (server_task, _shutdown_tx) = spawn_server(
        test_config(&pipe_name, &nonce, Duration::from_secs(30)),
        &fake,
    );

    let mut client = connect(&pipe_name).await;
    handshake(&mut client, &nonce).await;

    let mut spec = fake_spec("Git.Git");
    spec.scope = Scope::User;
    spec.mode = InstallMode::Interactive;
    let job_id = Uuid::now_v7();
    client
        .send_frame(&ClientMsg::Uninstall { job_id, spec })
        .await
        .expect("send Uninstall failed");

    let messages = read_job(&mut client, job_id).await;
    let (progress, logs) = assert_job_shape(job_id, &messages);
    assert!(progress >= 1);
    assert!(logs >= 1);
    let outcome = assert_finished(&messages);
    assert_eq!(outcome.installed_version, None);
    assert!(!outcome.already_satisfied);
    assert_eq!(fake.installed_version("Git.Git"), None);

    shutdown_and_wait(&mut client, server_task).await;
}

#[tokio::test]
async fn upgrade_streams_finished_and_maps_request_fields() {
    let pipe_name = unique_pipe_name("upgrade");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    let (server_task, _shutdown_tx) = spawn_server(
        test_config(&pipe_name, &nonce, Duration::from_secs(30)),
        &fake,
    );

    let mut client = connect(&pipe_name).await;
    handshake(&mut client, &nonce).await;

    let mut spec = fake_spec("Git.Git");
    spec.scope = Scope::User;
    spec.mode = InstallMode::Silent;
    spec.accept_package_agreements = true;
    spec.skip_dependencies = true;
    let job_id = Uuid::now_v7();
    client
        .send_frame(&ClientMsg::Upgrade { job_id, spec })
        .await
        .expect("send Upgrade failed");

    let messages = read_job(&mut client, job_id).await;
    let (progress, logs) = assert_job_shape(job_id, &messages);
    assert!(progress >= 1);
    assert!(logs >= 1);
    let outcome = assert_finished(&messages);
    assert_eq!(outcome.installed_version.as_deref(), Some("2.47.1"));
    assert_eq!(
        fake.installed_version("Git.Git"),
        Some(Version::new("2.47.1"))
    );

    let requests = fake.upgrade_requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.package.id, "Git.Git");
    assert_eq!(request.package.source.as_deref(), Some("winget"));
    assert_eq!(request.version, None);
    assert_eq!(request.scope, InstallScope::User);
    assert_eq!(request.mode, CoreInstallMode::Silent);
    assert!(request.accept_package_agreements);
    assert!(request.skip_dependencies);

    shutdown_and_wait(&mut client, server_task).await;
}

#[tokio::test]
async fn provider_error_ends_job_with_details_and_helper_stays_usable() {
    let pipe_name = unique_pipe_name("provider-error");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    fake.fail_next(ProviderError::InstallerFailed {
        hresult: Some(-2147024891),
        exit_code: Some(1603),
        message: "fatal".to_owned(),
    });
    let (server_task, _shutdown_tx) = spawn_server(
        test_config(&pipe_name, &nonce, Duration::from_secs(30)),
        &fake,
    );

    let mut client = connect(&pipe_name).await;
    handshake(&mut client, &nonce).await;

    let failed_job = Uuid::now_v7();
    client
        .send_frame(&ClientMsg::Install {
            job_id: failed_job,
            spec: fake_spec("7zip.7zip"),
        })
        .await
        .expect("send Install failed");
    let messages = read_job(&mut client, failed_job).await;
    let _ = assert_job_shape(failed_job, &messages);
    let error = assert_terminal_error(&messages, failed_job);
    assert_eq!(error.code, "installer_failed");
    assert_eq!(error.message, "installer failed: fatal");
    assert!(!error.retryable);
    let details = error.details.as_ref().expect("details must be present");
    assert_eq!(details["installer_failed"]["exit_code"], 1603);
    assert_eq!(details["installer_failed"]["message"], "fatal");
    assert_eq!(details["installer_failed"]["hresult"], -2147024891i64);
    assert_eq!(fake.installed_version("7zip.7zip"), None);

    // The helper is still alive and accepts the next job.
    client
        .send_frame(&ClientMsg::Ping)
        .await
        .expect("send Ping failed");
    assert_eq!(recv(&mut client).await, ServerMsg::Pong);

    let next_job = Uuid::now_v7();
    client
        .send_frame(&ClientMsg::Install {
            job_id: next_job,
            spec: fake_spec("7zip.7zip"),
        })
        .await
        .expect("send Install failed");
    let messages = read_job(&mut client, next_job).await;
    let _ = assert_job_shape(next_job, &messages);
    let outcome = assert_finished(&messages);
    assert_eq!(outcome.installed_version.as_deref(), Some("24.09"));
    assert_eq!(
        fake.installed_version("7zip.7zip"),
        Some(Version::new("24.09"))
    );

    shutdown_and_wait(&mut client, server_task).await;
}

#[tokio::test]
async fn cancel_active_job_ends_with_cancelled_and_allows_next_job() {
    let pipe_name = unique_pipe_name("cancel");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    fake.hang_next();
    let (server_task, _shutdown_tx) = spawn_server(
        test_config(&pipe_name, &nonce, Duration::from_secs(30)),
        &fake,
    );

    let mut client = connect(&pipe_name).await;
    handshake(&mut client, &nonce).await;

    let job_id = Uuid::now_v7();
    client
        .send_frame(&ClientMsg::Install {
            job_id,
            spec: fake_spec("7zip.7zip"),
        })
        .await
        .expect("send Install failed");
    match recv(&mut client).await {
        ServerMsg::Accepted { job_id: id } => assert_eq!(id, job_id),
        other => panic!("expected Accepted, got {other:?}"),
    }

    // Cancel has no separate ack: the job ends with a terminal Error.
    client
        .send_frame(&ClientMsg::Cancel { job_id })
        .await
        .expect("send Cancel failed");
    let messages = read_job(&mut client, job_id).await;
    let error = assert_terminal_error(&messages, job_id);
    assert_eq!(error.code, "cancelled");
    assert!(!error.retryable);
    assert_eq!(error.details, Some(serde_json::json!("cancelled")));

    // Ping still works and an unknown Cancel is rejected.
    client
        .send_frame(&ClientMsg::Ping)
        .await
        .expect("send Ping failed");
    assert_eq!(recv(&mut client).await, ServerMsg::Pong);

    let unknown_job = Uuid::now_v7();
    client
        .send_frame(&ClientMsg::Cancel {
            job_id: unknown_job,
        })
        .await
        .expect("send Cancel failed");
    match recv(&mut client).await {
        ServerMsg::Error {
            job_id: Some(id),
            error,
        } => {
            assert_eq!(id, unknown_job);
            assert_eq!(error.code, "unknown_job");
            assert!(!error.retryable);
        }
        other => panic!("expected unknown_job error, got {other:?}"),
    }

    // The helper is ready for the next job; the cancelled one changed nothing.
    let next_job = Uuid::now_v7();
    client
        .send_frame(&ClientMsg::Install {
            job_id: next_job,
            spec: fake_spec("7zip.7zip"),
        })
        .await
        .expect("send Install failed");
    let messages = read_job(&mut client, next_job).await;
    let _ = assert_job_shape(next_job, &messages);
    let outcome = assert_finished(&messages);
    assert_eq!(outcome.installed_version.as_deref(), Some("24.09"));
    assert_eq!(
        fake.installed_version("7zip.7zip"),
        Some(Version::new("24.09"))
    );

    shutdown_and_wait(&mut client, server_task).await;
}

#[tokio::test]
async fn busy_rejects_second_job_and_ping_works_during_active_job() {
    let pipe_name = unique_pipe_name("busy");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    fake.hang_next();
    let (server_task, _shutdown_tx) = spawn_server(
        test_config(&pipe_name, &nonce, Duration::from_secs(30)),
        &fake,
    );

    let mut client = connect(&pipe_name).await;
    handshake(&mut client, &nonce).await;

    let first_job = Uuid::now_v7();
    client
        .send_frame(&ClientMsg::Install {
            job_id: first_job,
            spec: fake_spec("7zip.7zip"),
        })
        .await
        .expect("send Install failed");
    match recv(&mut client).await {
        ServerMsg::Accepted { job_id } => assert_eq!(job_id, first_job),
        other => panic!("expected Accepted, got {other:?}"),
    }

    // Ping is answered while the job is still running.
    client
        .send_frame(&ClientMsg::Ping)
        .await
        .expect("send Ping failed");
    assert_eq!(recv(&mut client).await, ServerMsg::Pong);

    // A second job is rejected as busy.
    let second_job = Uuid::now_v7();
    client
        .send_frame(&ClientMsg::Install {
            job_id: second_job,
            spec: fake_spec("7zip.7zip"),
        })
        .await
        .expect("send second Install failed");
    match recv(&mut client).await {
        ServerMsg::Error {
            job_id: Some(id),
            error,
        } => {
            assert_eq!(id, second_job);
            assert_eq!(error.code, "busy");
            assert!(error.retryable);
        }
        other => panic!("expected busy error, got {other:?}"),
    }
    assert_eq!(fake.mutation_calls().len(), 1, "busy job must not start");

    // Cancel the first job, then a new job succeeds.
    client
        .send_frame(&ClientMsg::Cancel { job_id: first_job })
        .await
        .expect("send Cancel failed");
    let messages = read_job(&mut client, first_job).await;
    let error = assert_terminal_error(&messages, first_job);
    assert_eq!(error.code, "cancelled");

    let third_job = Uuid::now_v7();
    client
        .send_frame(&ClientMsg::Install {
            job_id: third_job,
            spec: fake_spec("7zip.7zip"),
        })
        .await
        .expect("send Install failed");
    let messages = read_job(&mut client, third_job).await;
    let _ = assert_job_shape(third_job, &messages);
    assert_eq!(
        assert_finished(&messages).installed_version.as_deref(),
        Some("24.09")
    );

    shutdown_and_wait(&mut client, server_task).await;
}

#[tokio::test]
async fn invalid_op_spec_is_rejected_without_calling_provider() {
    let pipe_name = unique_pipe_name("invalid-spec");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    let (server_task, _shutdown_tx) = spawn_server(
        test_config(&pipe_name, &nonce, Duration::from_secs(30)),
        &fake,
    );

    let mut client = connect(&pipe_name).await;
    handshake(&mut client, &nonce).await;

    let mut empty_id = fake_spec("7zip.7zip");
    empty_id.id.clear();
    let mut wrong_provider = fake_spec("7zip.7zip");
    wrong_provider.provider = "winget".to_owned();
    let mut unknown_scope = fake_spec("7zip.7zip");
    unknown_scope.scope = Scope::Unknown;
    let mut install_location = fake_spec("7zip.7zip");
    install_location.install_location = Some("relative\\path".to_owned());

    let cases: Vec<(ClientMsg, &str)> = vec![
        (
            ClientMsg::Install {
                job_id: Uuid::now_v7(),
                spec: empty_id,
            },
            "empty id",
        ),
        (
            ClientMsg::Install {
                job_id: Uuid::now_v7(),
                spec: wrong_provider,
            },
            "provider mismatch",
        ),
        (
            ClientMsg::Install {
                job_id: Uuid::now_v7(),
                spec: unknown_scope,
            },
            "unknown scope",
        ),
        (
            ClientMsg::Install {
                job_id: Uuid::now_v7(),
                spec: install_location,
            },
            "relative install location",
        ),
        (
            ClientMsg::Uninstall {
                job_id: Uuid::now_v7(),
                spec: {
                    let mut spec = fake_spec("Git.Git");
                    spec.version = Some("2.46.0".to_owned());
                    spec
                },
            },
            "version on uninstall",
        ),
        (
            ClientMsg::Upgrade {
                job_id: Uuid::now_v7(),
                spec: {
                    let mut spec = fake_spec("Git.Git");
                    spec.install_location = Some(r"C:\Temp".to_owned());
                    spec
                },
            },
            "install location on upgrade",
        ),
    ];

    for (msg, label) in cases {
        let job_id = match &msg {
            ClientMsg::Install { job_id, .. }
            | ClientMsg::Uninstall { job_id, .. }
            | ClientMsg::Upgrade { job_id, .. } => *job_id,
            _ => unreachable!(),
        };
        client
            .send_frame(&msg)
            .await
            .unwrap_or_else(|err| panic!("{label}: send failed: {err}"));
        match recv(&mut client).await {
            ServerMsg::Error {
                job_id: Some(id),
                error,
            } => {
                assert_eq!(id, job_id, "{label}");
                assert_eq!(error.code, "invalid_request", "{label}");
                assert!(!error.retryable, "{label}");
                assert!(!error.message.is_empty(), "{label}");
            }
            other => panic!("{label}: expected invalid_request, got {other:?}"),
        }
    }
    assert!(
        fake.mutation_calls().is_empty(),
        "invalid specs must not reach the provider"
    );

    // The connection is still usable for valid requests.
    client
        .send_frame(&ClientMsg::Ping)
        .await
        .expect("send Ping failed");
    assert_eq!(recv(&mut client).await, ServerMsg::Pong);

    let job_id = Uuid::now_v7();
    client
        .send_frame(&ClientMsg::Install {
            job_id,
            spec: fake_spec("7zip.7zip"),
        })
        .await
        .expect("send Install failed");
    let messages = read_job(&mut client, job_id).await;
    let _ = assert_job_shape(job_id, &messages);
    assert_eq!(
        assert_finished(&messages).installed_version.as_deref(),
        Some("24.09")
    );

    shutdown_and_wait(&mut client, server_task).await;
}

#[tokio::test]
async fn disconnect_during_active_job_cancels_job_and_server_exits() {
    let pipe_name = unique_pipe_name("disconnect-job");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    fake.hang_next();
    let (server_task, _shutdown_tx) = spawn_server(
        test_config(&pipe_name, &nonce, Duration::from_secs(30)),
        &fake,
    );

    let mut client = connect(&pipe_name).await;
    handshake(&mut client, &nonce).await;
    let job_id = Uuid::now_v7();
    client
        .send_frame(&ClientMsg::Install {
            job_id,
            spec: fake_spec("7zip.7zip"),
        })
        .await
        .expect("send Install failed");
    match recv(&mut client).await {
        ServerMsg::Accepted { job_id: id } => assert_eq!(id, job_id),
        other => panic!("expected Accepted, got {other:?}"),
    }

    drop(client); // disconnect while the job hangs

    // The job must be cancelled (HangUntilCancelled returns immediately) and
    // the helper must exit instead of lingering in the accept loop. Without
    // cancellation the 5 s grace period would exceed this 2 s timeout.
    let exit = timeout(Duration::from_secs(2), server_task)
        .await
        .expect("server did not exit after client disconnect during active job")
        .expect("server task panicked")
        .expect("server returned an error");
    assert_eq!(exit, ServerExit::ClientLost);
    assert_eq!(fake.mutation_calls().len(), 1);
    assert_eq!(fake.active_mutations(), 0, "job must be cancelled");
}

#[tokio::test]
async fn shutdown_with_active_job_cancels_and_delivers_cancelled_terminal() {
    let pipe_name = unique_pipe_name("shutdown-job");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    fake.hang_next();
    let (server_task, _shutdown_tx) = spawn_server(
        test_config(&pipe_name, &nonce, Duration::from_secs(30)),
        &fake,
    );

    let mut client = connect(&pipe_name).await;
    handshake(&mut client, &nonce).await;
    let job_id = Uuid::now_v7();
    client
        .send_frame(&ClientMsg::Install {
            job_id,
            spec: fake_spec("7zip.7zip"),
        })
        .await
        .expect("send Install failed");
    match recv(&mut client).await {
        ServerMsg::Accepted { job_id: id } => assert_eq!(id, job_id),
        other => panic!("expected Accepted, got {other:?}"),
    }

    client
        .send_frame(&ClientMsg::Shutdown)
        .await
        .expect("send Shutdown failed");

    let messages = read_job(&mut client, job_id).await;
    let error = assert_terminal_error(&messages, job_id);
    assert_eq!(error.code, "cancelled");
    expect_closed(&mut client).await;

    let exit = timeout(IO_TIMEOUT, server_task)
        .await
        .expect("server did not stop after Shutdown with an active job")
        .expect("server task panicked")
        .expect("server returned an error");
    assert_eq!(exit, ServerExit::Shutdown);
    assert_eq!(fake.active_mutations(), 0);
}

#[tokio::test]
async fn idle_timeout_with_active_job_cancels_and_exits() {
    let pipe_name = unique_pipe_name("idle-job");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    fake.hang_next();
    let (server_task, _shutdown_tx) = spawn_server(
        test_config(&pipe_name, &nonce, Duration::from_millis(500)),
        &fake,
    );

    let mut client = connect(&pipe_name).await;
    handshake(&mut client, &nonce).await;
    let job_id = Uuid::now_v7();
    client
        .send_frame(&ClientMsg::Install {
            job_id,
            spec: fake_spec("7zip.7zip"),
        })
        .await
        .expect("send Install failed");
    match recv(&mut client).await {
        ServerMsg::Accepted { job_id: id } => assert_eq!(id, job_id),
        other => panic!("expected Accepted, got {other:?}"),
    }

    // Stay silent: the idle timeout cancels the job and the server exits
    // without waiting for the 5 s stop grace period.
    let exit = timeout(Duration::from_secs(2), server_task)
        .await
        .expect("server did not exit after idle timeout with active job")
        .expect("server task panicked")
        .expect("server returned an error");
    assert_eq!(exit, ServerExit::IdleTimeout);
    assert_eq!(fake.active_mutations(), 0, "job must be cancelled");
}

#[tokio::test]
async fn pings_keep_long_job_alive_across_idle_timeout() {
    let pipe_name = unique_pipe_name("ping-keepalive");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    let job_delay = Duration::from_millis(1200);
    fake.delay_next(job_delay);
    let (server_task, shutdown_tx) = spawn_server(
        test_config(&pipe_name, &nonce, Duration::from_millis(600)),
        &fake,
    );

    let mut client = connect(&pipe_name).await;
    handshake(&mut client, &nonce).await;
    let (mut read_half, mut write_half) = client.into_split();

    let job_id = Uuid::now_v7();
    write_half
        .send_frame(&ClientMsg::Install {
            job_id,
            spec: fake_spec("7zip.7zip"),
        })
        .await
        .expect("send Install failed");

    let ping_task = tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(150)).await;
            if write_half.send_frame(&ClientMsg::Ping).await.is_err() {
                break;
            }
        }
    });

    let mut accepted = false;
    let mut pongs = 0usize;
    loop {
        let msg = timeout(Duration::from_secs(10), read_half.recv_frame::<ServerMsg>())
            .await
            .expect("timed out waiting for job messages")
            .expect("failed to receive message");
        match msg {
            ServerMsg::Accepted { job_id: id } => {
                assert_eq!(id, job_id);
                accepted = true;
            }
            ServerMsg::Pong => pongs += 1,
            ServerMsg::Progress { job_id: id, .. } | ServerMsg::LogChunk { job_id: id, .. } => {
                assert_eq!(id, job_id);
            }
            ServerMsg::Finished {
                job_id: id,
                outcome,
            } => {
                assert_eq!(id, job_id);
                assert_eq!(outcome.installed_version.as_deref(), Some("24.09"));
                break;
            }
            other => panic!("unexpected message: {other:?}"),
        }
    }
    assert!(accepted);
    assert!(pongs >= 1, "expected Ping/Pong exchanges during the job");

    ping_task.abort();
    let _ = ping_task.await;
    drop(read_half);
    shutdown_tx.send(()).expect("server already stopped");
    let exit = timeout(IO_TIMEOUT, server_task)
        .await
        .expect("server did not stop on external shutdown")
        .expect("server task panicked")
        .expect("server returned an error");
    assert_eq!(exit, ServerExit::ExternalShutdown);
    assert_eq!(
        fake.installed_version("7zip.7zip"),
        Some(Version::new("24.09"))
    );
}

// ---------------------------------------------------------------------------
// Security and logging tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn client_name_check_accepts_current_exe_and_rejects_other() {
    // Positive: the configured name equals the running test executable.
    let exe_name = std::env::current_exe()
        .expect("current_exe failed")
        .file_name()
        .and_then(|name| name.to_str())
        .expect("test exe name")
        .to_owned();
    let pipe_name = unique_pipe_name("client-name-ok");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    let config = HelperConfig {
        require_client_name: Some(exe_name),
        ..test_config(&pipe_name, &nonce, Duration::from_secs(30))
    };
    let (server_task, _shutdown_tx) = spawn_server(config, &fake);
    let mut client = connect(&pipe_name).await;
    handshake(&mut client, &nonce).await;
    shutdown_and_wait(&mut client, server_task).await;

    // Negative: a different required name rejects the client.
    let pipe_name = unique_pipe_name("client-name-bad");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    let config = HelperConfig {
        require_client_name: Some("win-package-hub.exe".to_owned()),
        ..test_config(&pipe_name, &nonce, Duration::from_secs(30))
    };
    let (server_task, shutdown_tx) = spawn_server(config, &fake);
    let mut client = connect(&pipe_name).await;
    client
        .send_frame(&hello_msg(&nonce))
        .await
        .expect("send Hello failed");
    match recv(&mut client).await {
        ServerMsg::Error {
            job_id: None,
            error,
        } => {
            assert_eq!(error.code, "client_rejected");
            assert!(!error.retryable);
        }
        other => panic!("expected client_rejected error, got {other:?}"),
    }
    expect_closed(&mut client).await;
    shutdown_tx.send(()).expect("server already stopped");
    let exit = timeout(IO_TIMEOUT, server_task)
        .await
        .expect("server did not stop on external shutdown")
        .expect("server task panicked")
        .expect("server returned an error");
    assert_eq!(exit, ServerExit::ExternalShutdown);
}

#[tokio::test]
async fn foreign_client_sid_is_denied_by_dacl_or_rejected() {
    // The pipe DACL only allows SYSTEM + Administrators + the configured
    // SID. A medium-IL user is denied at connect (ERROR_ACCESS_DENIED); an
    // elevated administrator may connect via the Administrators ACE and is
    // then rejected by the impersonated-SID check.
    let pipe_name = unique_pipe_name("foreign-sid");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    let config = HelperConfig {
        client_sid: Some("S-1-5-18".to_owned()),
        ..test_config(&pipe_name, &nonce, Duration::from_secs(30))
    };
    let (server_task, shutdown_tx) = spawn_server(config, &fake);

    let connect_result = timeout(
        Duration::from_secs(2),
        PipeClient::connect(&pipe_name, Duration::from_millis(700)),
    )
    .await
    .expect("connect attempt timed out");

    match connect_result {
        Err(err) => {
            assert_eq!(
                err.raw_os_error(),
                Some(5),
                "expected ERROR_ACCESS_DENIED, got {err:?}"
            );
        }
        Ok(mut client) => {
            client
                .send_frame(&hello_msg(&nonce))
                .await
                .expect("send Hello failed");
            match recv(&mut client).await {
                ServerMsg::Error {
                    job_id: None,
                    error,
                } => {
                    assert_eq!(error.code, "client_rejected");
                    assert!(!error.retryable);
                }
                other => panic!("expected client_rejected, got {other:?}"),
            }
            expect_closed(&mut client).await;
        }
    }

    shutdown_tx.send(()).expect("server already stopped");
    let exit = timeout(IO_TIMEOUT, server_task)
        .await
        .expect("server did not stop on external shutdown")
        .expect("server task panicked")
        .expect("server returned an error");
    assert_eq!(exit, ServerExit::ExternalShutdown);
}

#[tokio::test]
async fn fallback_client_sid_uses_helper_process_user_sid() {
    let pipe_name = unique_pipe_name("sid-fallback");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    let config = HelperConfig {
        client_sid: None,
        ..test_config(&pipe_name, &nonce, Duration::from_secs(30))
    };
    let (server_task, _shutdown_tx) = spawn_server(config, &fake);

    let mut client = connect(&pipe_name).await;
    handshake(&mut client, &nonce).await;
    client
        .send_frame(&ClientMsg::Ping)
        .await
        .expect("send Ping failed");
    assert_eq!(recv(&mut client).await, ServerMsg::Pong);
    shutdown_and_wait(&mut client, server_task).await;
}

#[tokio::test]
async fn log_file_records_lifecycle_and_unwritable_path_falls_back() {
    let dir = tempdir();
    let log_path = dir.path().join("nested").join("helper.log");
    let pipe_name = unique_pipe_name("log-file");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    let config = HelperConfig {
        log_file: Some(log_path.clone()),
        ..test_config(&pipe_name, &nonce, Duration::from_secs(30))
    };
    let (server_task, _shutdown_tx) = spawn_server(config, &fake);

    let mut client = connect(&pipe_name).await;
    handshake(&mut client, &nonce).await;
    let job_id = Uuid::now_v7();
    client
        .send_frame(&ClientMsg::Install {
            job_id,
            spec: fake_spec("7zip.7zip"),
        })
        .await
        .expect("send Install failed");
    let messages = read_job(&mut client, job_id).await;
    let _ = assert_job_shape(job_id, &messages);
    shutdown_and_wait(&mut client, server_task).await;

    let content = std::fs::read_to_string(&log_path).expect("log file was not written");
    assert!(content.contains("starting: pipe="), "log: {content}");
    assert!(content.contains("listening on"), "log: {content}");
    assert!(content.contains("client connected"), "log: {content}");
    assert!(content.contains("client verified: pid="), "log: {content}");
    assert!(content.contains("handshake accepted"), "log: {content}");
    assert!(
        content.contains(&format!("job {job_id} accepted")),
        "log: {content}"
    );
    assert!(content.contains("finished: install ok"), "log: {content}");
    assert!(
        content.contains("shutdown requested by client"),
        "log: {content}"
    );

    // A log path that cannot be opened (here: a directory) must not prevent
    // the helper from starting and serving clients.
    let bad_path = dir.path().join("directory-not-a-file");
    std::fs::create_dir(&bad_path).expect("create dir");
    let pipe_name = unique_pipe_name("log-fallback");
    let nonce = generate_nonce();
    let fake = Arc::new(FakeProvider::demo());
    let config = HelperConfig {
        log_file: Some(bad_path),
        ..test_config(&pipe_name, &nonce, Duration::from_secs(30))
    };
    let (server_task, _shutdown_tx) = spawn_server(config, &fake);
    let mut client = connect(&pipe_name).await;
    handshake(&mut client, &nonce).await;
    client
        .send_frame(&ClientMsg::Ping)
        .await
        .expect("send Ping failed");
    assert_eq!(recv(&mut client).await, ServerMsg::Pong);
    shutdown_and_wait(&mut client, server_task).await;
}
