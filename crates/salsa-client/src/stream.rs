//! A stream's bytes, between the server's WebSocket and the computer's server, and its move.
//!
//! A node that carries a stream for another node's session (the session's node is the one the
//! stream's id names) and is drained asks the client to move it: `{"move": true}` on the stream.
//! The client dials the stream again (`GET /client/stream/{id}?moved=1`) through its URL, which
//! reaches a node that serves, and the session's node takes it as the same stream's continuation.
//! Then both ends switch: each writes `{"moved": true}` on the old one as the last thing it writes
//! there, then writes on the new one; each reads the old one up to the other's marker, then the new
//! one. So no byte is lost or doubled, and the old one ends once both markers have passed it. A
//! dial that fails leaves the stream where it is; the drained node asks again at its next beat.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use futures_util::{Sink, SinkExt, Stream, StreamExt};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::{Bytes, Error, Message};

/// What each end writes last on the old stream as it moves.
pub(crate) const MOVED: &str = r#"{"moved":true}"#;

/// How long the client waits for its dial of a moving stream once the server's marker came first,
/// before it ends the stream.
const MOVE_TIMEOUT: Duration = Duration::from_secs(10);

/// Whether the text message `text` is `{KEY: true}`.
fn says(text: &str, key: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text).is_ok_and(|v| v[key] == true)
}

/// Copies between the server's stream `ws` and the computer's server `local`, until either ends.
/// `redial` dials the stream again when the server asks it to move; `max_write` is the most bytes
/// of one message.
pub(crate) async fn relay<Tx, Rx, L, D, F>(ws: (Tx, Rx), local: L, mut redial: D, max_write: usize)
where
    Tx: Sink<Message> + Unpin,
    Rx: Stream<Item = Result<Message, Error>> + Unpin,
    L: AsyncRead + AsyncWrite,
    D: FnMut() -> F,
    F: Future<Output = Option<(Tx, Rx)>>,
{
    let (mut tx, mut rx) = ws;
    let (mut r, mut w) = tokio::io::split(local);
    let mut buf = vec![0u8; max_write];
    // The dial of the stream's continuation, while it goes on.
    let mut dialing: Option<Pin<Box<F>>> = None;
    // After this end's marker: the old stream's writer, closed once the server's marker is read.
    let mut old_tx: Option<Tx> = None;
    // The continuation's reader, read once the server's marker is.
    let mut next_rx: Option<Rx> = None;
    // The server's marker read before the continuation was dialed: since when.
    let mut waiting: Option<Instant> = None;
    loop {
        let moving =
            dialing.is_some() || old_tx.is_some() || next_rx.is_some() || waiting.is_some();
        let wait_until = waiting.map(|at| at + MOVE_TIMEOUT);
        tokio::select! {
            () = async { tokio::time::sleep_until(wait_until.unwrap()).await }, if wait_until.is_some() => {
                eprintln!("salsa-client: a stream moved, and its new connection didn't come: it ends");
                break;
            }
            dialed = async { dialing.as_mut().unwrap().await }, if dialing.is_some() => {
                dialing = None;
                let Some((new_tx, new_rx)) = dialed else {
                    // The server asks again.
                    continue;
                };
                if tx.send(Message::Text(MOVED.into())).await.is_err() {
                    break;
                }
                let mut old = std::mem::replace(&mut tx, new_tx);
                if waiting.take().is_some() {
                    rx = new_rx;
                    let _ = old.close().await;
                } else {
                    old_tx = Some(old);
                    next_rx = Some(new_rx);
                }
                println!("salsa-client: a stream moved to another server");
            }
            message = rx.next(), if waiting.is_none() => match message {
                Some(Ok(Message::Binary(bytes))) => {
                    if w.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Text(text))) if says(&text, "move") => {
                    if !moving {
                        dialing = Some(Box::pin(redial()));
                    }
                }
                Some(Ok(Message::Text(text))) if says(&text, "moved") => match next_rx.take() {
                    Some(new_rx) => {
                        rx = new_rx;
                        if let Some(mut old) = old_tx.take() {
                            let _ = old.close().await;
                        }
                    }
                    None => waiting = Some(Instant::now()),
                },
                Some(Ok(Message::Close(_)) | Err(_)) | None => {
                    let _ = w.shutdown().await;
                    break;
                }
                Some(Ok(_)) => {}
            },
            read = r.read(&mut buf) => match read {
                Ok(0) | Err(_) => {
                    let _ = tx
                        .send(Message::Close(Some(CloseFrame {
                            code: CloseCode::Normal,
                            reason: "the computer's server closed".into(),
                        })))
                        .await;
                    break;
                }
                Ok(n) => {
                    if tx
                        .send(Message::Binary(Bytes::copy_from_slice(&buf[..n])))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::{Context, Poll};
    use tokio::sync::mpsc;

    /// A WebSocket's writer, in a test: what it is sent goes to the server's end.
    struct Tx(Option<mpsc::UnboundedSender<Message>>);

    impl Sink<Message> for Tx {
        type Error = Error;
        fn poll_ready(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Error>> {
            Poll::Ready(Ok(()))
        }
        fn start_send(self: Pin<&mut Self>, m: Message) -> Result<(), Error> {
            match self.0.as_ref().map(|tx| tx.send(m)) {
                Some(Ok(())) => Ok(()),
                _ => Err(Error::AlreadyClosed),
            }
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Error>> {
            Poll::Ready(Ok(()))
        }
        fn poll_close(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Error>> {
            self.0 = None;
            Poll::Ready(Ok(()))
        }
    }

    /// A WebSocket's reader, in a test: what the server's end sends.
    struct Rx(mpsc::UnboundedReceiver<Result<Message, Error>>);

    impl Stream for Rx {
        type Item = Result<Message, Error>;
        fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            self.0.poll_recv(cx)
        }
    }

    /// One WebSocket as the client sees it, and the server's end of it.
    struct Server {
        to_client: mpsc::UnboundedSender<Result<Message, Error>>,
        from_client: mpsc::UnboundedReceiver<Message>,
    }

    fn socket() -> ((Tx, Rx), Server) {
        let (to_client, rx) = mpsc::unbounded_channel();
        let (tx, from_client) = mpsc::unbounded_channel();
        (
            (Tx(Some(tx)), Rx(rx)),
            Server {
                to_client,
                from_client,
            },
        )
    }

    impl Server {
        fn send(&self, m: Message) {
            self.to_client.send(Ok(m)).unwrap();
        }
        async fn next(&mut self) -> Message {
            tokio::time::timeout(Duration::from_secs(5), self.from_client.recv())
                .await
                .unwrap()
                .unwrap()
        }
    }

    fn bin(b: &[u8]) -> Message {
        Message::Binary(Bytes::copy_from_slice(b))
    }

    /// Asked to move, the client dials the stream again, writes its marker last on
    /// the old one and the rest on the new one, and reads the old one up to the server's marker,
    /// then the new one: no byte lost or doubled, whichever marker comes first. A failed dial
    /// leaves the stream where it was.
    #[tokio::test]
    async fn a_stream_moves_to_its_new_connection_with_no_byte_lost() {
        for server_marker_first in [false, true] {
            let (old, mut old_server) = socket();
            let (new, mut new_server) = socket();
            let mut dials = vec![Some(new), None].into_iter();
            let (near, mut far) = tokio::io::duplex(1 << 16);
            let redial = move || {
                let next = dials.next_back().flatten();
                async move { next }
            };
            let task = tokio::spawn(relay(old, near, redial, 1024));
            // Bytes each way on the old one.
            old_server.send(bin(b"a"));
            far.write_all(b"1").await.unwrap();
            assert_eq!(old_server.next().await, bin(b"1"));
            let mut got = [0u8; 1];
            far.read_exact(&mut got).await.unwrap();
            assert_eq!(&got, b"a");
            // A dial that fails: nothing changes.
            old_server.send(Message::Text(r#"{"move":true}"#.into()));
            far.write_all(b"2").await.unwrap();
            assert_eq!(old_server.next().await, bin(b"2"));
            // Asked again: the dial works.
            if server_marker_first {
                old_server.send(Message::Text(r#"{"move":true}"#.into()));
                old_server.send(bin(b"b"));
                old_server.send(Message::Text(MOVED.into()));
            } else {
                old_server.send(Message::Text(r#"{"move":true}"#.into()));
                old_server.send(bin(b"b"));
            }
            assert_eq!(old_server.next().await, Message::Text(MOVED.into()));
            // The server's bytes on the new one wait for its marker on the old one.
            new_server.send(bin(b"c"));
            if !server_marker_first {
                old_server.send(Message::Text(MOVED.into()));
            }
            let mut got = [0u8; 2];
            far.read_exact(&mut got).await.unwrap();
            assert_eq!(&got, b"bc", "server marker first: {server_marker_first}");
            far.write_all(b"3").await.unwrap();
            assert_eq!(new_server.next().await, bin(b"3"));
            // The old one is closed: its writer's sink closed (a Close frame, on a real one).
            let closed =
                tokio::time::timeout(Duration::from_secs(5), old_server.from_client.recv());
            assert!(closed.await.unwrap().is_none());
            // The computer's server closes: the new one is closed.
            drop(far);
            assert!(matches!(new_server.next().await, Message::Close(_)));
            task.await.unwrap();
        }
    }
}
