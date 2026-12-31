//! In-process tests of the helper server loop (`wingui_helper::run_server`)
//! against the real named pipe transport from `wingui-platform-win`.
//!
//! The elevated binary is never launched: the server runs inside the test
//! process at medium integrity, so no UAC prompt is involved.

use std::time::{Duration, Instant};

use helper_proto::{
    generate_nonce, ClientHello, ClientMsg, FrameError, HelloAck, HelperError, InstallMode, OpSpec,
    Scope, ServerMsg, PROTOCOL_VERSION,
};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use uuid::Uuid;
use wingui_helper::{
    run_server, HelperConfig, ServerError, ServerExit, HELPER_VERSION, NOT_IMPLEMENTED_MESSAGE,
};
use wingui_platform_win::pipe::PipeClient;

const IO_TIMEOUT: Duration = Duration::from_secs(10);

fn unique_pipe_name(tag: &str) -> String {
    format!("wingui-helper-test-{tag}-{}", Uuid::new_v4().simple())
}

fn test_config(pipe_name: &str, nonce: &str, idle_timeout: Duration) -> HelperConfig {
    HelperConfig {
        pipe_name: pipe_name.to_owned(),
        nonce: nonce.to_owned(),
        app_version: HELPER_VERSION.to_owned(),
        idle_timeout,
        winget_version: None,
    }
}

type ServerHandle = JoinHandle<Result<ServerExit, ServerError>>;

/// Spawns `run_server` with an external shutdown signal; drop or send on the
/// returned sender to stop it.
fn spawn_server(config: HelperConfig) -> (ServerHandle, oneshot::Sender<()>) {
    let (tx, rx) = oneshot::channel::<()>();
    let handle = tokio::spawn(async move {
        run_server(config, async move {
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

fn sample_spec() -> OpSpec {
    OpSpec {
        provider: "winget".to_owned(),
        id: "7zip.7zip".to_owned(),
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
        winget_version: None,
    }
}

#[tokio::test]
async fn handshake_ping_mutations_and_shutdown() {
    let pipe_name = unique_pipe_name("flow");
    let nonce = generate_nonce();
    let (server_task, _shutdown_tx) =
        spawn_server(test_config(&pipe_name, &nonce, Duration::from_secs(30)));

    let mut client = connect(&pipe_name).await;
    client
        .send_frame(&hello_msg(&nonce))
        .await
        .expect("send Hello failed");
    match recv(&mut client).await {
        ServerMsg::HelloAck(ack) => assert_eq!(ack, expected_ack()),
        other => panic!("expected HelloAck, got {other:?}"),
    }

    client
        .send_frame(&ClientMsg::Ping)
        .await
        .expect("send Ping failed");
    assert_eq!(recv(&mut client).await, ServerMsg::Pong);

    // Mutations and Cancel are not wired in the spike: each must be answered
    // with Error(not_implemented) carrying the request's job_id.
    let job_id = Uuid::now_v7();
    let spec = sample_spec();
    let expected_error = HelperError::new("not_implemented", NOT_IMPLEMENTED_MESSAGE, false);
    for msg in [
        ClientMsg::Install {
            job_id,
            spec: spec.clone(),
        },
        ClientMsg::Uninstall {
            job_id,
            spec: spec.clone(),
        },
        ClientMsg::Upgrade {
            job_id,
            spec: spec.clone(),
        },
        ClientMsg::Cancel { job_id },
    ] {
        client.send_frame(&msg).await.expect("send mutation failed");
        match recv(&mut client).await {
            ServerMsg::Error {
                job_id: Some(got_job_id),
                error,
            } => {
                assert_eq!(got_job_id, job_id, "case {msg:?}");
                assert_eq!(error, expected_error, "case {msg:?}");
            }
            other => panic!("case {msg:?}: expected not_implemented error, got {other:?}"),
        }
    }

    // The connection stays usable after not_implemented errors.
    client
        .send_frame(&ClientMsg::Ping)
        .await
        .expect("send Ping failed");
    assert_eq!(recv(&mut client).await, ServerMsg::Pong);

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

#[tokio::test]
async fn handshake_errors_send_error_close_connection_and_server_keeps_serving() {
    let pipe_name = unique_pipe_name("bad-handshake");
    let nonce = generate_nonce();
    let wrong_nonce = "f".repeat(64);
    assert_ne!(nonce, wrong_nonce);
    let (server_task, _shutdown_tx) =
        spawn_server(test_config(&pipe_name, &nonce, Duration::from_secs(30)));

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
        let closed = timeout(IO_TIMEOUT, client.recv_frame::<ServerMsg>())
            .await
            .expect("timed out waiting for the helper to close the connection");
        assert!(
            matches!(
                closed,
                Err(FrameError::UnexpectedEof) | Err(FrameError::Io(_))
            ),
            "case {msg:?}: expected a closed pipe, got {closed:?}"
        );
    }

    // After all rejected attempts, a valid handshake still succeeds.
    let mut client = connect(&pipe_name).await;
    client
        .send_frame(&hello_msg(&nonce))
        .await
        .expect("send Hello failed");
    match recv(&mut client).await {
        ServerMsg::HelloAck(ack) => assert_eq!(ack, expected_ack()),
        other => panic!("expected HelloAck, got {other:?}"),
    }
    client
        .send_frame(&ClientMsg::Shutdown)
        .await
        .expect("send Shutdown failed");
    let exit = timeout(IO_TIMEOUT, server_task)
        .await
        .expect("server did not stop")
        .expect("server task panicked")
        .expect("server returned an error");
    assert_eq!(exit, ServerExit::Shutdown);
}

#[tokio::test]
async fn client_can_disconnect_and_reconnect_without_shutdown() {
    let pipe_name = unique_pipe_name("reconnect");
    let nonce = generate_nonce();
    let (server_task, _shutdown_tx) =
        spawn_server(test_config(&pipe_name, &nonce, Duration::from_secs(30)));

    let mut first = connect(&pipe_name).await;
    first
        .send_frame(&hello_msg(&nonce))
        .await
        .expect("send Hello failed");
    match recv(&mut first).await {
        ServerMsg::HelloAck(ack) => assert_eq!(ack, expected_ack()),
        other => panic!("expected HelloAck, got {other:?}"),
    }
    first
        .send_frame(&ClientMsg::Ping)
        .await
        .expect("send Ping failed");
    assert_eq!(recv(&mut first).await, ServerMsg::Pong);
    drop(first); // abrupt disconnect: the server must survive and accept again

    let mut second = connect(&pipe_name).await;
    second
        .send_frame(&hello_msg(&nonce))
        .await
        .expect("send Hello failed");
    match recv(&mut second).await {
        ServerMsg::HelloAck(ack) => assert_eq!(ack, expected_ack()),
        other => panic!("expected HelloAck, got {other:?}"),
    }
    second
        .send_frame(&ClientMsg::Ping)
        .await
        .expect("send Ping failed");
    assert_eq!(recv(&mut second).await, ServerMsg::Pong);
    second
        .send_frame(&ClientMsg::Shutdown)
        .await
        .expect("send Shutdown failed");

    let exit = timeout(IO_TIMEOUT, server_task)
        .await
        .expect("server did not stop")
        .expect("server task panicked")
        .expect("server returned an error");
    assert_eq!(exit, ServerExit::Shutdown);
}

#[tokio::test]
async fn exits_by_idle_timeout_when_no_client_connects() {
    let pipe_name = unique_pipe_name("idle-accept");
    let nonce = generate_nonce();
    let (server_task, _shutdown_tx) =
        spawn_server(test_config(&pipe_name, &nonce, Duration::from_millis(700)));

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
    let (server_task, _shutdown_tx) =
        spawn_server(test_config(&pipe_name, &nonce, Duration::from_millis(600)));

    let mut client = connect(&pipe_name).await;
    client
        .send_frame(&hello_msg(&nonce))
        .await
        .expect("send Hello failed");
    match recv(&mut client).await {
        ServerMsg::HelloAck(ack) => assert_eq!(ack, expected_ack()),
        other => panic!("expected HelloAck, got {other:?}"),
    }

    // Stay silent (no Ping): the helper drops the connection and exits.
    let closed = timeout(IO_TIMEOUT, client.recv_frame::<ServerMsg>())
        .await
        .expect("timed out waiting for the idle close");
    assert!(
        matches!(
            closed,
            Err(FrameError::UnexpectedEof) | Err(FrameError::Io(_))
        ),
        "expected a closed pipe, got {closed:?}"
    );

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
    let (server_task, shutdown_tx) =
        spawn_server(test_config(&pipe_name, &nonce, Duration::from_secs(30)));

    let mut client = connect(&pipe_name).await;
    client
        .send_frame(&hello_msg(&nonce))
        .await
        .expect("send Hello failed");
    match recv(&mut client).await {
        ServerMsg::HelloAck(ack) => assert_eq!(ack, expected_ack()),
        other => panic!("expected HelloAck, got {other:?}"),
    }

    shutdown_tx.send(()).expect("server already stopped");
    let exit = timeout(IO_TIMEOUT, server_task)
        .await
        .expect("server did not stop on external shutdown")
        .expect("server task panicked")
        .expect("server returned an error");
    assert_eq!(exit, ServerExit::ExternalShutdown);
}
