//! Length-prefixed JSON frame codec.
//!
//! Frame layout: `u32` big-endian body length followed by the UTF-8 JSON body.
//! [`MAX_FRAME_LEN`] bounds the body size. On read the length is validated
//! *before* the body buffer is allocated, so an oversized or zero-length
//! header is rejected without touching the body. After [`FrameError::TooLarge`]
//! the stream is out of sync (the body is still unread), so the caller must
//! close the connection instead of reading the next frame.

use std::io;

use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::MAX_FRAME_LEN;

/// Errors produced by [`read_frame`] / [`write_frame`] and their `_with_limit`
/// variants.
#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    /// Underlying stream failed. On write, a JSON serialization failure is
    /// also reported as `Io` with [`io::ErrorKind::InvalidData`] because the
    /// frame could not be put on the wire.
    #[error("frame I/O error: {0}")]
    Io(#[from] io::Error),
    /// The announced or serialized body length exceeds the configured limit.
    /// On read this is returned before any body bytes are consumed.
    #[error("frame length {len} exceeds maximum {max}")]
    TooLarge { len: u32, max: u32 },
    /// The body is not valid JSON for the requested type. A zero-length frame
    /// also ends up here: an empty body is not a valid JSON document.
    #[error("invalid JSON frame: {0}")]
    InvalidJson(String),
    /// The stream ended before the 4-byte header or the body was complete.
    #[error("unexpected end of stream while reading a frame")]
    UnexpectedEof,
}

/// Writes one frame with the default [`MAX_FRAME_LEN`] limit.
pub async fn write_frame<W, T>(writer: &mut W, msg: &T) -> Result<(), FrameError>
where
    W: AsyncWrite + Unpin,
    T: Serialize + ?Sized,
{
    write_frame_with_limit(writer, msg, MAX_FRAME_LEN).await
}

/// Writes one frame, rejecting serialized bodies larger than `max_frame_len`.
pub async fn write_frame_with_limit<W, T>(
    writer: &mut W,
    msg: &T,
    max_frame_len: u32,
) -> Result<(), FrameError>
where
    W: AsyncWrite + Unpin,
    T: Serialize + ?Sized,
{
    let body = serde_json::to_vec(msg)
        .map_err(|err| FrameError::Io(io::Error::new(io::ErrorKind::InvalidData, err)))?;
    let len = u32::try_from(body.len()).unwrap_or(u32::MAX);
    if len > max_frame_len {
        return Err(FrameError::TooLarge {
            len,
            max: max_frame_len,
        });
    }
    writer.write_all(&len.to_be_bytes()).await?;
    writer.write_all(&body).await?;
    Ok(())
}

/// Reads one frame with the default [`MAX_FRAME_LEN`] limit.
pub async fn read_frame<R, T>(reader: &mut R) -> Result<T, FrameError>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    read_frame_with_limit(reader, MAX_FRAME_LEN).await
}

/// Reads one frame, rejecting announced lengths larger than `max_frame_len`
/// before allocating the body buffer.
pub async fn read_frame_with_limit<R, T>(
    reader: &mut R,
    max_frame_len: u32,
) -> Result<T, FrameError>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut header = [0u8; 4];
    read_exact_or_eof(reader, &mut header).await?;
    let len = u32::from_be_bytes(header);
    if len > max_frame_len {
        return Err(FrameError::TooLarge {
            len,
            max: max_frame_len,
        });
    }
    if len == 0 {
        // Empty body: do not call the allocator, report it as invalid JSON.
        return Err(FrameError::InvalidJson("empty frame body".to_owned()));
    }
    let mut body = vec![0u8; len as usize];
    read_exact_or_eof(reader, &mut body).await?;
    serde_json::from_slice(&body).map_err(|err| FrameError::InvalidJson(err.to_string()))
}

async fn read_exact_or_eof<R>(reader: &mut R, buf: &mut [u8]) -> Result<(), FrameError>
where
    R: AsyncRead + Unpin,
{
    match reader.read_exact(buf).await {
        Ok(_) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => Err(FrameError::UnexpectedEof),
        Err(err) => Err(FrameError::Io(err)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ClientHello, ClientMsg, HelloAck, HelperError, ServerMsg};
    use tokio::io::{duplex, AsyncWriteExt};
    use tokio::task::JoinHandle;
    use uuid::Uuid;

    fn hello() -> ClientMsg {
        ClientMsg::Hello(ClientHello {
            protocol: 1,
            app_version: "0.1.0".to_owned(),
            nonce: "0123456789abcdef".repeat(4),
        })
    }

    #[tokio::test]
    async fn roundtrip_multiple_frames_in_one_stream() {
        let (mut client, mut server) = duplex(64 * 1024);
        let sent = vec![
            hello(),
            ClientMsg::Ping,
            ClientMsg::Cancel {
                job_id: Uuid::nil(),
            },
            ClientMsg::Shutdown,
        ];
        let expected = sent.clone();
        let writer: JoinHandle<Result<(), FrameError>> = tokio::spawn(async move {
            for msg in &sent {
                write_frame(&mut client, msg).await?;
            }
            Ok(())
        });

        for want in &expected {
            let got: ClientMsg = read_frame(&mut server).await.unwrap();
            assert_eq!(&got, want);
        }
        writer.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn roundtrip_server_messages() {
        let (mut client, mut server) = duplex(4096);
        let job_id = Uuid::from_u128(42);
        let messages = vec![
            ServerMsg::HelloAck(HelloAck {
                protocol: 1,
                helper_version: "0.1.0".to_owned(),
                winget_version: None,
            }),
            ServerMsg::Pong,
            ServerMsg::Error {
                job_id: Some(job_id),
                error: HelperError::new("not_implemented", "mutations are wired in T4.1", false),
            },
        ];
        let expected = messages.clone();
        let writer = tokio::spawn(async move {
            for msg in &messages {
                write_frame(&mut client, msg).await?;
            }
            Ok::<_, FrameError>(())
        });
        for want in &expected {
            let got: ServerMsg = read_frame(&mut server).await.unwrap();
            assert_eq!(&got, want);
        }
        writer.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn frame_on_the_wire_is_u32_be_length_plus_json() {
        let (mut client, mut server) = duplex(1024);
        let msg = ClientMsg::Ping;
        write_frame(&mut client, &msg).await.unwrap();

        let mut header = [0u8; 4];
        server.read_exact(&mut header).await.unwrap();
        let len = u32::from_be_bytes(header);
        assert_eq!(len, br#"{"type":"ping"}"#.len() as u32);
        let mut body = vec![0u8; len as usize];
        server.read_exact(&mut body).await.unwrap();
        assert_eq!(body, br#"{"type":"ping"}"#);
    }

    #[tokio::test]
    async fn header_above_limit_is_rejected_before_reading_body() {
        let (mut client, mut server) = duplex(64);
        // Announce a frame of 1 MiB + 1 byte and send no body at all. If the
        // reader tried to read the body it would block or report EOF; it must
        // instead fail immediately with TooLarge.
        let too_big = MAX_FRAME_LEN + 1;
        client.write_all(&too_big.to_be_bytes()).await.unwrap();

        let err = read_frame::<_, ClientMsg>(&mut server).await.unwrap_err();
        assert!(
            matches!(
                err,
                FrameError::TooLarge {
                    len,
                    max
                } if len == MAX_FRAME_LEN + 1 && max == MAX_FRAME_LEN
            ),
            "unexpected error: {err:?}"
        );
    }

    #[tokio::test]
    async fn custom_limit_is_respected_on_read_and_write() {
        let (mut client, mut server) = duplex(1024);
        let msg = ClientMsg::Cancel {
            job_id: Uuid::nil(),
        };
        let serialized_len = serde_json::to_vec(&msg).unwrap().len() as u32;

        let err = write_frame_with_limit(&mut client, &msg, serialized_len - 1)
            .await
            .unwrap_err();
        assert!(
            matches!(err, FrameError::TooLarge { len, max } if len == serialized_len && max == serialized_len - 1)
        );

        write_frame_with_limit(&mut client, &msg, serialized_len)
            .await
            .unwrap();
        let got: ClientMsg = read_frame_with_limit(&mut server, serialized_len)
            .await
            .unwrap();
        assert_eq!(got, msg);

        // Rejecting an oversized frame poisons the stream (its body stays
        // unread), so the read-side limit check is exercised on its own stream.
        let (mut client, mut server) = duplex(1024);
        write_frame(&mut client, &msg).await.unwrap();
        let err = read_frame_with_limit::<_, ClientMsg>(&mut server, serialized_len - 1)
            .await
            .unwrap_err();
        assert!(
            matches!(err, FrameError::TooLarge { len, max } if len == serialized_len && max == serialized_len - 1)
        );
    }

    #[tokio::test]
    async fn invalid_json_is_reported() {
        let (mut client, mut server) = duplex(64);
        let body = b"{not json";
        client
            .write_all(&(body.len() as u32).to_be_bytes())
            .await
            .unwrap();
        client.write_all(body).await.unwrap();
        client.shutdown().await.unwrap();

        let err = read_frame::<_, ClientMsg>(&mut server).await.unwrap_err();
        assert!(
            matches!(err, FrameError::InvalidJson(_)),
            "unexpected: {err:?}"
        );
    }

    #[tokio::test]
    async fn valid_json_of_wrong_shape_is_invalid_json() {
        let (mut client, mut server) = duplex(64);
        let body = br#"{"type":"hello"}"#;
        client
            .write_all(&(body.len() as u32).to_be_bytes())
            .await
            .unwrap();
        client.write_all(body).await.unwrap();
        client.shutdown().await.unwrap();

        let err = read_frame::<_, ClientMsg>(&mut server).await.unwrap_err();
        assert!(
            matches!(err, FrameError::InvalidJson(_)),
            "unexpected: {err:?}"
        );
    }

    #[tokio::test]
    async fn zero_length_frame_is_rejected_without_body_read() {
        let (mut client, mut server) = duplex(64);
        client.write_all(&0u32.to_be_bytes()).await.unwrap();
        let err = read_frame::<_, ClientMsg>(&mut server).await.unwrap_err();
        assert!(
            matches!(err, FrameError::InvalidJson(_)),
            "unexpected: {err:?}"
        );
    }

    #[tokio::test]
    async fn eof_at_frame_boundary_is_unexpected_eof() {
        let (client, mut server) = duplex(64);
        drop(client);
        let err = read_frame::<_, ClientMsg>(&mut server).await.unwrap_err();
        assert!(
            matches!(err, FrameError::UnexpectedEof),
            "unexpected: {err:?}"
        );
    }

    #[tokio::test]
    async fn eof_inside_header_is_unexpected_eof() {
        let (mut client, mut server) = duplex(64);
        client.write_all(&[0, 0]).await.unwrap();
        drop(client);
        let err = read_frame::<_, ClientMsg>(&mut server).await.unwrap_err();
        assert!(
            matches!(err, FrameError::UnexpectedEof),
            "unexpected: {err:?}"
        );
    }

    #[tokio::test]
    async fn eof_inside_body_is_unexpected_eof() {
        let (mut client, mut server) = duplex(64);
        let body = br#"{"type":"ping"}"#;
        client
            .write_all(&(body.len() as u32).to_be_bytes())
            .await
            .unwrap();
        client.write_all(&body[..4]).await.unwrap();
        drop(client);
        let err = read_frame::<_, ClientMsg>(&mut server).await.unwrap_err();
        assert!(
            matches!(err, FrameError::UnexpectedEof),
            "unexpected: {err:?}"
        );
    }

    #[tokio::test]
    async fn write_io_error_is_propagated() {
        struct FailingWriter;
        impl AsyncWrite for FailingWriter {
            fn poll_write(
                self: std::pin::Pin<&mut Self>,
                _cx: &mut std::task::Context<'_>,
                _buf: &[u8],
            ) -> std::task::Poll<io::Result<usize>> {
                std::task::Poll::Ready(Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed")))
            }
            fn poll_flush(
                self: std::pin::Pin<&mut Self>,
                _cx: &mut std::task::Context<'_>,
            ) -> std::task::Poll<io::Result<()>> {
                std::task::Poll::Ready(Ok(()))
            }
            fn poll_shutdown(
                self: std::pin::Pin<&mut Self>,
                _cx: &mut std::task::Context<'_>,
            ) -> std::task::Poll<io::Result<()>> {
                std::task::Poll::Ready(Ok(()))
            }
        }

        let mut writer = FailingWriter;
        let err = write_frame(&mut writer, &ClientMsg::Ping)
            .await
            .unwrap_err();
        assert!(matches!(err, FrameError::Io(ref e) if e.kind() == io::ErrorKind::BrokenPipe));
    }
}
