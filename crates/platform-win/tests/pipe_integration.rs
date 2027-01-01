//! In-process integration test of the named pipe transport and helper
//! handshake. No elevation is required: the server and the client run in the
//! same medium-IL test process.

use std::io;
use std::time::Duration;

use helper_proto::{
    generate_nonce, validate_hello, ClientHello, ClientMsg, FrameError, HelperError, ServerMsg,
    PROTOCOL_VERSION,
};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use uuid::Uuid;
use wingui_platform_win::pipe::{PipeClient, PipeServer};

const APP_VERSION: &str = "0.1.0";
const IO_TIMEOUT: Duration = Duration::from_secs(10);

fn unique_pipe_name(tag: &str) -> String {
    format!("win-package-hub-test-{tag}-{}", Uuid::new_v4().simple())
}

fn frame_to_io(err: FrameError) -> io::Error {
    match err {
        FrameError::Io(err) => err,
        other => io::Error::other(other.to_string()),
    }
}

fn hello(nonce: &str) -> ClientMsg {
    ClientMsg::Hello(ClientHello {
        protocol: PROTOCOL_VERSION,
        app_version: APP_VERSION.to_owned(),
        nonce: nonce.to_owned(),
    })
}

/// Minimal test server: validates the handshake, answers `Ping` with `Pong`
/// and serves exactly `max_connections` sequential connections.
async fn run_test_server(
    mut server: PipeServer,
    nonce: String,
    max_connections: usize,
) -> io::Result<()> {
    for _ in 0..max_connections {
        let mut conn = server.accept().await?;

        // Handshake: first frame must be Hello.
        let client_hello = match conn.recv_frame::<ClientMsg>().await {
            Ok(ClientMsg::Hello(hello)) => hello,
            Ok(other) => {
                let error = HelperError::new(
                    "handshake_required",
                    format!("expected Hello, got {other:?}"),
                    false,
                );
                conn.send_frame(&ServerMsg::Error {
                    job_id: None,
                    error,
                })
                .await
                .map_err(frame_to_io)?;
                continue;
            }
            Err(FrameError::UnexpectedEof) | Err(FrameError::Io(_)) => continue,
            Err(other) => return Err(frame_to_io(other)),
        };

        match validate_hello(&client_hello, &nonce, PROTOCOL_VERSION, APP_VERSION) {
            Ok(ack) => {
                conn.send_frame(&ServerMsg::HelloAck(ack))
                    .await
                    .map_err(frame_to_io)?;
            }
            Err(err) => {
                conn.send_frame(&ServerMsg::Error {
                    job_id: None,
                    error: HelperError::new(err.code(), err.to_string(), false),
                })
                .await
                .map_err(frame_to_io)?;
                // Dropping `conn` closes this pipe instance; the server loop
                // then accepts the next client.
                continue;
            }
        }

        // Authenticated phase: Ping -> Pong until the client disconnects.
        loop {
            match conn.recv_frame::<ClientMsg>().await {
                Ok(ClientMsg::Ping) => conn
                    .send_frame(&ServerMsg::Pong)
                    .await
                    .map_err(frame_to_io)?,
                Ok(ClientMsg::Shutdown) => break,
                Ok(other) => {
                    conn.send_frame(&ServerMsg::Error {
                        job_id: None,
                        error: HelperError::new(
                            "unexpected_message",
                            format!("unexpected message: {other:?}"),
                            false,
                        ),
                    })
                    .await
                    .map_err(frame_to_io)?;
                }
                Err(FrameError::UnexpectedEof) | Err(FrameError::Io(_)) => break,
                Err(other) => return Err(frame_to_io(other)),
            }
        }
    }
    Ok(())
}

async fn handshake_and_ping(client: &mut PipeClient, nonce: &str) {
    client
        .send_frame(&hello(nonce))
        .await
        .expect("send Hello failed");
    let reply: ServerMsg = timeout(IO_TIMEOUT, client.recv_frame())
        .await
        .expect("timed out waiting for HelloAck")
        .expect("recv HelloAck failed");
    match reply {
        ServerMsg::HelloAck(ack) => {
            assert_eq!(ack.protocol, PROTOCOL_VERSION);
            assert_eq!(ack.helper_version, APP_VERSION);
            assert_eq!(ack.winget_version, None);
        }
        other => panic!("expected HelloAck, got {other:?}"),
    }

    client
        .send_frame(&ClientMsg::Ping)
        .await
        .expect("send Ping failed");
    let reply: ServerMsg = timeout(IO_TIMEOUT, client.recv_frame())
        .await
        .expect("timed out waiting for Pong")
        .expect("recv Pong failed");
    assert_eq!(reply, ServerMsg::Pong);
}

#[tokio::test]
async fn pipe_handshake_ping_reconnect_and_bad_nonce() {
    let pipe_name = unique_pipe_name("proto");
    let nonce = generate_nonce();
    let server = PipeServer::bind(&pipe_name).expect("bind pipe server");

    // The server serves three connections in order:
    //   1. good handshake + Ping, then the client disconnects;
    //   2. bad nonce -> Error + close;
    //   3. reconnect after the disconnect + Ping.
    let server_task: JoinHandle<io::Result<()>> =
        tokio::spawn(run_test_server(server, nonce.clone(), 3));

    // 1) Good client: Hello -> HelloAck, Ping -> Pong, then disconnect.
    let mut client = PipeClient::connect(&pipe_name, Duration::from_secs(5))
        .await
        .expect("first connect failed");
    handshake_and_ping(&mut client, &nonce).await;
    drop(client); // disconnect without Shutdown: server must survive it

    // 2) Wrong nonce: server replies with Error(bad_nonce) and closes.
    let mut bad_client = PipeClient::connect(&pipe_name, Duration::from_secs(5))
        .await
        .expect("bad-nonce connect failed");
    bad_client
        .send_frame(&hello(&"0".repeat(64)))
        .await
        .expect("send bad Hello failed");
    let reply: ServerMsg = timeout(IO_TIMEOUT, bad_client.recv_frame())
        .await
        .expect("timed out waiting for handshake error")
        .expect("recv handshake error failed");
    match reply {
        ServerMsg::Error { job_id, error } => {
            assert_eq!(job_id, None);
            assert_eq!(error.code, "bad_nonce");
            assert!(!error.retryable);
        }
        other => panic!("expected Error(bad_nonce), got {other:?}"),
    }
    // The server must close the connection after the failed handshake.
    let next = timeout(IO_TIMEOUT, bad_client.recv_frame::<ServerMsg>())
        .await
        .expect("timed out waiting for server to close the connection");
    assert!(
        matches!(
            next,
            Err(FrameError::UnexpectedEof) | Err(FrameError::Io(_))
        ),
        "expected closed connection, got {next:?}"
    );
    drop(bad_client);

    // 3) Second good client: the server accepted a new connection after the
    //    first client disconnected and after the rejected handshake.
    let mut client2 = PipeClient::connect(&pipe_name, Duration::from_secs(5))
        .await
        .expect("reconnect failed");
    handshake_and_ping(&mut client2, &nonce).await;
    client2
        .send_frame(&ClientMsg::Shutdown)
        .await
        .expect("send Shutdown failed");
    drop(client2);

    timeout(IO_TIMEOUT, server_task)
        .await
        .expect("server task timed out")
        .expect("server task panicked")
        .expect("server loop failed");
}

#[tokio::test]
async fn non_hello_first_frame_is_rejected_and_server_keeps_serving() {
    let pipe_name = unique_pipe_name("first-frame");
    let nonce = generate_nonce();
    let server = PipeServer::bind(&pipe_name).expect("bind pipe server");
    let server_task = tokio::spawn(run_test_server(server, nonce.clone(), 2));

    let mut client = PipeClient::connect(&pipe_name, Duration::from_secs(5))
        .await
        .expect("connect failed");
    client
        .send_frame(&ClientMsg::Ping)
        .await
        .expect("send Ping before Hello failed");
    let reply: ServerMsg = timeout(IO_TIMEOUT, client.recv_frame())
        .await
        .expect("timed out")
        .expect("recv failed");
    match reply {
        ServerMsg::Error { job_id, error } => {
            assert_eq!(job_id, None);
            assert_eq!(error.code, "handshake_required");
        }
        other => panic!("expected Error(handshake_required), got {other:?}"),
    }
    drop(client);

    // The server still accepts a proper handshake afterwards.
    let mut client2 = PipeClient::connect(&pipe_name, Duration::from_secs(5))
        .await
        .expect("connect 2 failed");
    handshake_and_ping(&mut client2, &nonce).await;
    client2
        .send_frame(&ClientMsg::Shutdown)
        .await
        .expect("send Shutdown failed");
    drop(client2);

    timeout(IO_TIMEOUT, server_task)
        .await
        .expect("server task timed out")
        .expect("server task panicked")
        .expect("server loop failed");
}

#[tokio::test]
async fn connect_to_missing_pipe_times_out() {
    let pipe_name = unique_pipe_name("missing");
    let started = std::time::Instant::now();
    let err = PipeClient::connect(&pipe_name, Duration::from_millis(150))
        .await
        .expect_err("connecting to a missing pipe must not succeed");
    assert_eq!(
        err.kind(),
        io::ErrorKind::TimedOut,
        "unexpected error: {err:?}"
    );
    assert!(started.elapsed() >= Duration::from_millis(100));
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn second_server_on_same_pipe_name_is_rejected() {
    let pipe_name = unique_pipe_name("exclusive");
    let _first = PipeServer::bind(&pipe_name).expect("first bind must succeed");
    let err = PipeServer::bind(&pipe_name).expect_err("second bind must fail");
    // ERROR_ACCESS_DENIED (5) or ERROR_PIPE_BUSY (231) depending on Windows
    // version; both are OS errors, not a silent second owner.
    assert!(
        matches!(err.raw_os_error(), Some(5) | Some(231)),
        "unexpected error: {err:?}"
    );
}
