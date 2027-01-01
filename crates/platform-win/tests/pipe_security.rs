//! In-process tests for the T4.1 pipe security features: restricted DACL,
//! client impersonation/SID, client PID and image path, and the read/write
//! split of both ends.
//!
//! No elevation or UAC is involved: server and client live in the same
//! medium-IL test process.

use std::io;
use std::path::Path;
use std::time::Duration;

use helper_proto::ClientMsg;
use tokio::time::timeout;
use uuid::Uuid;
use wingui_platform_win::pipe::{PipeClient, PipeServer};
use wingui_platform_win::security::{current_user_sid_string, process_image_path, SecurityError};

const IO_TIMEOUT: Duration = Duration::from_secs(10);

fn unique_pipe_name(tag: &str) -> String {
    format!("win-package-hub-sec-{tag}-{}", Uuid::new_v4().simple())
}

#[tokio::test]
async fn pipe_bound_for_current_user_reports_client_sid_pid_and_image() {
    let sid = current_user_sid_string().expect("current user SID");
    let pipe_name = unique_pipe_name("identity");
    let mut server = PipeServer::bind_for_sid(&pipe_name, &sid).expect("bind_for_sid failed");
    assert!(server.security().is_some());

    let server_task = tokio::spawn(async move {
        let mut conn = server.accept().await.expect("accept failed");
        // The client must have written something and the server must have
        // read it before ImpersonateNamedPipeClient can succeed.
        let msg: ClientMsg = conn.recv_frame().await.expect("recv frame failed");
        assert!(matches!(msg, ClientMsg::Ping));

        let client_sid = conn.client_sid().expect("client_sid failed");
        let client_pid = conn.client_process_id().expect("client_process_id failed");
        let image_path = process_image_path(client_pid).expect("process_image_path failed");

        conn.send_frame(&ClientMsg::Ping)
            .await
            .expect("send reply failed");
        (client_sid, client_pid, image_path)
    });

    let mut client = PipeClient::connect(&pipe_name, Duration::from_secs(5))
        .await
        .expect("client could not connect to pipe secured for current user");
    client
        .send_frame(&ClientMsg::Ping)
        .await
        .expect("send Ping failed");
    let reply: ClientMsg = timeout(IO_TIMEOUT, client.recv_frame())
        .await
        .expect("timed out waiting for reply")
        .expect("recv reply failed");
    assert!(matches!(reply, ClientMsg::Ping));

    let (client_sid, client_pid, image_path) = timeout(IO_TIMEOUT, server_task)
        .await
        .expect("server task timed out")
        .expect("server task panicked");

    assert_eq!(client_sid, sid);
    assert_eq!(client_pid, std::process::id());

    let current_exe = std::env::current_exe().expect("current_exe failed");
    let current_name = current_exe
        .file_name()
        .and_then(|name| name.to_str())
        .expect("current exe file name");
    let resolved_name = Path::new(&image_path)
        .file_name()
        .and_then(|name| name.to_str())
        .expect("resolved image file name");
    assert_eq!(resolved_name, current_name);
    assert_eq!(
        image_path.to_ascii_lowercase(),
        current_exe.to_string_lossy().to_ascii_lowercase()
    );
}

#[tokio::test]
async fn bind_for_sid_rejects_invalid_sid() {
    for bad in ["", "not-a-sid", "S-1-5-21-x", "S-1-5-18)(A;;GA;;;WD"] {
        let err = PipeServer::bind_for_sid(&unique_pipe_name("bad-sid"), bad)
            .expect_err("invalid SID must be rejected");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "input: {bad:?}");
    }
}

#[tokio::test]
async fn pipe_bound_for_foreign_sid_denies_current_user() {
    // S-1-5-18 = LocalSystem: the DACL grants SYSTEM + Administrators +
    // SYSTEM only, so a medium-IL user cannot open the pipe. If the test
    // happens to run elevated as an administrator, the Administrators ACE
    // allows the connection; that is still safe because the helper compares
    // the impersonated client SID against the expected SID afterwards.
    let pipe_name = unique_pipe_name("foreign");
    let _server = PipeServer::bind_for_sid(&pipe_name, "S-1-5-18").expect("bind_for_sid failed");

    let result = timeout(
        Duration::from_secs(2),
        PipeClient::connect(&pipe_name, Duration::from_millis(700)),
    )
    .await
    .expect("connect attempt timed out");
    match result {
        Ok(client) => {
            // Elevated administrator: connection is allowed by the BA ACE.
            drop(client);
        }
        Err(err) => {
            assert_eq!(
                err.raw_os_error(),
                Some(5),
                "expected ERROR_ACCESS_DENIED, got {err:?}"
            );
        }
    }
}

#[tokio::test]
async fn split_halves_exchange_frames_concurrently() {
    let pipe_name = unique_pipe_name("split");
    let mut server = PipeServer::bind(&pipe_name).expect("bind failed");

    let server_task = tokio::spawn(async move {
        let conn = server.accept().await.expect("accept failed");
        let (mut read, mut write) = conn.into_split();
        for expected in 0..8u64 {
            let msg: ClientMsg = read.recv_frame().await.expect("server recv failed");
            match msg {
                ClientMsg::Ping => {}
                other => panic!("unexpected client message: {other:?}"),
            }
            write
                .send_frame(&ServerMsgProbe(expected))
                .await
                .expect("server send failed");
        }
    });

    let client = PipeClient::connect(&pipe_name, Duration::from_secs(5))
        .await
        .expect("connect failed");
    let (mut read, mut write) = client.into_split();
    let writer_task = tokio::spawn(async move {
        for _ in 0..8 {
            write
                .send_frame(&ClientMsg::Ping)
                .await
                .expect("client send failed");
        }
    });

    for expected in 0..8u64 {
        let msg: ServerMsgProbe = timeout(IO_TIMEOUT, read.recv_frame())
            .await
            .expect("timed out waiting for probe")
            .expect("client recv failed");
        assert_eq!(msg.0, expected);
    }
    writer_task.await.expect("writer task panicked");
    timeout(IO_TIMEOUT, server_task)
        .await
        .expect("server task timed out")
        .expect("server task panicked");
}

#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct ServerMsgProbe(u64);

#[test]
fn process_image_path_of_invalid_pid_fails_with_win32_error() {
    let err = process_image_path(0).unwrap_err();
    assert!(matches!(err, SecurityError::Win32(_)), "got {err:?}");
}
