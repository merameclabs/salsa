//! The `rfb` fuzz target's way in: what a VNC server sends, served over a
//! socket pair to the handshake and then to the update loop a session runs ([`Updates::run`]),
//! until the stream ends. It adds no behaviour: it only calls the code a session runs, and no
//! session reaches it. `crates/salsa-fuzz` is its one caller.

use std::net::Shutdown;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use nix::sys::socket::{MsgFlags, send};
use salsa_ipc::{DisplayOut, FromAdapter};

use super::rfb::{Connected, Credentials, Reader, handshake};
use super::translate::Translator;
use super::{Emit, Outcome, Socket, State, Stats, Updates};

/// The handshake's deadline here: the server's bytes are all there, or the stream ends.
const HANDSHAKE: Duration = Duration::from_secs(5);

/// What one run did.
#[derive(Debug, Default)]
pub struct Run {
    /// What the handshake learned, if it ended well.
    pub connected: Option<Connected>,
    /// How the update loop ended, if it ran.
    pub outcome: Option<Outcome>,
    /// The display stream the loop handed on, in order.
    pub display: Vec<DisplayOut>,
}

/// Serves `server` (everything the server sends, from the connection's first byte) to the
/// handshake, with the password `fuzz`, then to the update loop. What the client sends is left
/// unread and dropped.
pub fn serve(server: &[u8], agent: bool) -> Run {
    let mut run = Run::default();
    let Ok((client, peer)) = UnixStream::pair() else {
        return run;
    };
    let bytes = server.to_vec();
    // The server's half, written then shut for writing, so the client sees the stream end. Sent
    // with MSG_NOSIGNAL: a client that hung up early mustn't raise SIGPIPE in the fuzzer.
    let writer = std::thread::spawn(move || {
        let mut rest = bytes.as_slice();
        while !rest.is_empty() {
            match send(peer.as_raw_fd(), rest, MsgFlags::MSG_NOSIGNAL) {
                Ok(n) => rest = &rest[n..],
                Err(nix::errno::Errno::EINTR) => {}
                Err(_) => break,
            }
        }
        let _ = peer.shutdown(Shutdown::Write);
        peer
    });
    let mut stream = Socket::Unix(client);
    let connected = handshake(
        &mut stream,
        Credentials {
            user: Some("fuzz"),
            password: Some(b"fuzz"),
            ..Credentials::default()
        },
        HANDSHAKE,
        agent,
    );
    if let Ok(connected) = connected {
        run.connected = Some(connected);
        let (out, from) = mpsc::channel();
        let (pacer, _) = mpsc::channel();
        let Ok(translator) = Translator::new() else {
            return run;
        };
        let mut updates = Updates {
            reader: Reader::new(stream),
            translator,
            shared: Arc::new(Mutex::new(State {
                epoch: 1,
                width: connected.width,
                height: connected.height,
                cursor: None,
                in_update: false,
                in_flight: None,
                updated: None,
                frame: 0,
                catching_up: None,
                alive: None,
                next_full: false,
                screen: None,
                answered: None,
                fences: 0,
                // A person's session as one that has asked for Tight's JPEG, so its checks are fuzzed.
                jpeg: !agent,
            })),
            emit: Emit {
                out,
                recorder: None,
                stats: Arc::new(Stats {
                    frames: AtomicU64::new(0),
                    display_bytes: AtomicU64::new(0),
                    epochs: AtomicU64::new(1),
                    agent,
                    ..Stats::default()
                }),
            },
            pacer,
            frame: 0,
            cut: Arc::default(),
            asked: Arc::default(),
            refusals: crate::clipnote::Refusals::default(),
            // The policy that inflates a server's text: the other only skips it.
            from_remote: true,
        };
        run.outcome = Some(updates.run());
        drop(updates);
        for message in from.try_iter() {
            if let FromAdapter::Display(batch) = message {
                run.display.extend(batch);
            }
        }
    } else {
        drop(stream);
    }
    let _ = writer.join();
    run
}
