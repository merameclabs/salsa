//! The Salsa client's side of the edge: enrolment, the client's link and its
//! streams, its downloads, and the dialer's asks for a stream.
//!
//! - **`POST /client/enrol`** `{"code", "hostname"}`: a one-time code an admin made
//!   ([`salsa_control::salsa_client`]) for the client's token: `{"target", "token"}`; 403 for a code
//!   that isn't live. No cookie or `Origin` rule: the client is a program, and the code is its
//!   credential. Or `{"key", "hostname", "host_key"}` (or `"shell": false` in place of the host
//!   key, from a computer with no sshd: its desktop alone): an enrolment key
//!   ([`salsa_control::client_keys`]), which makes the computer's targets: `{"target", "token",
//!   "shell", "shell_user", "desktop", "waiting", "key"}` (`desktop` false for a key that offers
//!   the shell alone: the client offers only what the key does). Its refusals say which in `reason`: 403
//!   `key_unknown`, `key_revoked`, `key_expired`, `key_full`; 429 `rate_limited` with
//!   `retry_after` (and `Retry-After`), for the key's rate, or when [`ENROL_AT_ONCE`] enrolments
//!   are already going on this node; 400 `hostname`, `host_key`.
//! - **`GET /client/link`**, a WebSocket, with `Authorization: Bearer TOKEN`: the client's link,
//!   one per target in the cluster (a newer one, on any node, ends the older, which is closed with
//!   [`CLOSE_REPLACED`]). The edge sends text messages `{"open": "ID"}`, one per stream it wants
//!   (`{"open": "ID", "stream": "ssh"}` for one to the computer's sshd, `"files"` for one to the
//!   client's own file server), and pings every [`PING_EVERY`]; a link that has said nothing for three of those is dropped. A
//!   link that ends because this node stops is closed with [`CLOSE_MOVED`], and the client links
//!   again at once, to whichever node answers. Links open [`LINK_AT_ONCE`] at a time (a restart's
//!   thousands queue for their turn, and the store stays free for people's requests); one that
//!   waited [`LINK_WAIT`] is refused 503. It says which certificate the server has now
//!   ([`crate::tls`]), which a client that pinned the one before follows.
//! - **`GET /client/stream/{id}`**, a WebSocket, with the same token: the stream the link asked
//!   for, its bytes in binary messages: RFB, from the computer's own VNC server, or SSH from its
//!   sshd for an ssh target reached through the client target. Its id is
//!   good for one upgrade, by the client of that target, within [`OPEN_TIMEOUT`].
//! - **The dialer** asks on the client streams' channel ([`salsa_ipc::clients`]); the edge asks
//!   the target's link for a stream and relays it to one end of a socketpair, whose other end
//!   goes to the dialer, and from it to the session's adapter as its connected socket. A stream
//!   ends with its session, with its link, and when its target is removed.
//! - **Files:** a client says as it links whether it offers its computer's (`salsa-client-files:
//!   on` or `off`, [`FILES_HEADER`]). One that says nothing is from before they were: it would open
//!   its desktop for the ask, so it is never asked, and the person reads that it needs its update
//!   ([`FilesOf`]). The store keeps the word beside the link, for the other nodes.
//! - **`GET /download/{file}`**: `salsa-client-OS-ARCH` from `[client] downloads`, for anyone:
//!   the program isn't secret, and a computer that fetches it has no session.
//!
//! **On several nodes** (`docs/design/reliability-and-scale.md`, "Several
//! nodes", point 3):
//!
//! - **The store says which node holds a client's link** (`client_links`): the link's node
//!   writes it as the link opens, and deletes it as it ends.
//! - **A session on any node reaches the computer.** A stream's id names the node that asked
//!   for it (`st-HEX.NODE`). The session's node asks the link's node over the relay (`POST
//!   /cluster/client` `{"open"}`, [`cluster_client`]), which sends the open down the link; the
//!   client dials the stream back to whichever node its URL reaches, which carries it to the
//!   node its id names ([`crate::relay::carry_ws`]). A client's `failed` goes the same way back.
//! - **What ends a link** reaches its node through the clients' events, which each node reads
//!   once a [`WATCH_EVERY`] whatever its links ([`watch`]): a link made elsewhere (one link for a
//!   target), the target removed, or enrolled again, by any node or CLI. An idle link costs the
//!   store nothing: a link reads the store as it opens, and writes it as it opens and ends.
//!
//! **A drained node** takes no new link (503: the client tries again, after its
//! backoff, through its URL, which a load balancer sends to a node that serves), tells each of
//! its links that carries no stream of its own sessions to move ([`CLOSE_MOVED`]), and asks each
//! client stream it carries for another node's session to move: it sends the client `{"move":
//! true}` on the stream, and the client dials the stream again (`GET /client/stream/{id}?moved=1`)
//! through its URL. The session's node takes the new one as the same stream's continuation, and
//! both ends switch to it: each sends `{"moved": true}` on the old one as the last thing it writes
//! there, and reads the old one up to the other's, then the new one ([`relay`]). No byte is lost
//! or doubled, and the session goes on when the drained node stops. A client that doesn't know the
//! ask ignores it, and the drain waits for that stream to end.
//!
//! A single `salsa serve` holds every link it is asked about, and runs this same code.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::os::fd::AsFd;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::Json;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use futures_util::{Sink, SinkExt, StreamExt};
use salsa_control::client_updates::ClientSaid;
use salsa_control::salsa_client::{ClientEvent, ClientEventKind};
use salsa_ipc::clients::{ClientReply, ClientRequest};
use salsa_ipc::{Channel, IpcSocket};
use serde::Deserialize;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tower_http::services::ServeFile;

use crate::AppState;

/// How long the edge waits for a client's stream once it asked for one.
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// How often a node reads the clients' events: what ended a link it holds.
pub const WATCH_EVERY: Duration = Duration::from_secs(1);
/// How often the edge pings a link; one silent for three of these is dropped.
pub const PING_EVERY: Duration = Duration::from_secs(20);
/// The link's close code when its token no longer names its target: the client forgets it.
pub const CLOSE_REMOVED: u16 = 4001;
/// The link's close code when another link of the same target took its place.
pub const CLOSE_REPLACED: u16 = 4002;
/// The link's close code when this node stops: the client links again at once,
/// to another node, and says no error.
pub const CLOSE_MOVED: u16 = 4003;
/// The most bytes of one binary message the edge sends on a stream.
const MAX_WRITE: usize = 64 * 1024;
/// The largest message the edge takes from a client.
const MAX_MESSAGE: usize = 16 << 20;
/// A link's read buffer: what it reads is a few short messages, and the
/// WebSocket's own 128 KiB, kept for each of thousands of idle links, was most of what a link
/// cost a node. A longer message still arrives whole: the buffer grows for it.
const LINK_READ_BUFFER: usize = 4 * 1024;
/// The link's header that says whether the computer's files are offered: `on` or `off`.
const FILES_HEADER: &str = "salsa-client-files";
/// The download files' prefix.
pub const DOWNLOAD_PREFIX: &str = "salsa-client-";
/// The most key enrolments a node works on at once: one more is refused at
/// once, `rate_limited`, without a store call, so that a flood from a leaked key leaves the
/// store to the node's other requests.
pub const ENROL_AT_ONCE: usize = 16;
/// The most links a node opens at once: each reads the client's token and
/// writes its link's row, so a node's restart that brings back thousands of clients at once
/// would queue thousands of store calls before a person's. Fewer than the store's connections
/// ([`crate::config::STORE_CONNECTIONS`]), so that one is always free for the rest.
pub const LINK_AT_ONCE: usize = 4;
/// How long a link waits for its turn ([`LINK_AT_ONCE`]) before it is refused, 503 with
/// `Retry-After`: the client dials again after its own wait, spread over its backoff.
pub const LINK_WAIT: Duration = Duration::from_secs(10);
const _: () = assert!(LINK_AT_ONCE < crate::config::STORE_CONNECTIONS);

/// The connected clients, and the streams asked for and not yet opened.
#[derive(Default)]
pub(crate) struct Clients {
    inner: Mutex<Inner>,
    enrolling: Enrolling,
    linking: Linking,
    /// The builds offered to this node's links.
    pub(crate) updates: crate::client_updates::Updates,
    /// The message that names the certificate this node serves ([`crate::tls::name_to_clients`]).
    pub(crate) certificate: tokio::sync::watch::Sender<Option<serde_json::Value>>,
}

/// The links being opened, at most [`LINK_AT_ONCE`].
struct Linking(Arc<tokio::sync::Semaphore>);

impl Default for Linking {
    fn default() -> Self {
        Self(Arc::new(tokio::sync::Semaphore::new(LINK_AT_ONCE)))
    }
}

/// The key enrolments going on, at most [`ENROL_AT_ONCE`].
struct Enrolling(tokio::sync::Semaphore);

impl Default for Enrolling {
    fn default() -> Self {
        Self(tokio::sync::Semaphore::new(ENROL_AT_ONCE))
    }
}

#[derive(Default)]
struct Inner {
    /// Each client target's link on this node.
    links: HashMap<String, Link>,
    /// Each client target's end: cancelled when it is removed, which ends the streams this node
    /// opened through another node's link.
    ends: HashMap<String, CancellationToken>,
    /// Streams asked for, by id.
    pending: HashMap<String, Pending>,
    /// The streams open here, by id, each with its target and where its continuation goes, when
    /// its client dials it again.
    live: HashMap<String, (String, mpsc::Sender<Split>)>,
    /// The client streams this node carries for other nodes' sessions: each one's
    /// ask to move, by a number of its own.
    carried: HashMap<u64, Arc<tokio::sync::Notify>>,
    /// The sessions of the files connections this edge runs, each with the target it may ask the
    /// files of: no other adapter is given them, whatever it asks the dialer for.
    files: HashMap<String, String>,
    next: u64,
}

impl Inner {
    /// Ends every stream of `target`'s, and the waits for those not yet open.
    fn end_streams(&mut self, target: &str) {
        if let Some(end) = self.ends.remove(target) {
            end.cancel();
        }
        self.pending.retain(|_, p| p.target != target);
    }
}

struct Link {
    id: u64,
    /// Its id in the cluster, as the store's row and its `linked` event name it.
    key: String,
    /// Its `linked` event's number: an event after it ends it.
    seq: i64,
    /// The streams to ask the client for: each one's id, and whether it is to the sshd.
    opens: mpsc::Sender<(String, Stream)>,
    peer: SocketAddr,
    files: FilesOf,
    /// Cancelled when the link ends; its streams end with it.
    cancel: CancellationToken,
    /// Why another than the link ended it.
    why: Arc<OnceLock<Ended>>,
    /// Held by each stream of this node's sessions through it: a drained node
    /// moves a link only when none is.
    streams: Arc<()>,
}

impl Link {
    fn end(&self, why: Ended) {
        let _ = self.why.set(why);
        self.cancel.cancel();
    }
}

/// What became of asking a link for a stream ([`Clients::ask`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    Yes,
    /// It serves no files, as this says.
    NoFiles(FilesOf),
    /// There is no link here.
    Gone,
}

/// What a client target's computer does with files, as its client said when it linked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FilesOf {
    On,
    /// Turned off on the computer (`--files off`, or enrolled before they could be offered), or it
    /// offers no desktop.
    Off,
    /// A client from before they moved files.
    Older,
    /// It isn't connected.
    Gone,
}

impl FilesOf {
    /// What a link's headers, or its row in the store, say.
    fn of(said: &str) -> Self {
        match said {
            "on" => Self::On,
            "off" => Self::Off,
            _ => Self::Older,
        }
    }

    /// The word [`FilesOf::of`] reads.
    fn as_str(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
            Self::Older | Self::Gone => "",
        }
    }

    /// Why the folder way isn't ready, as the API's `why_not` says it; none when it is.
    pub(crate) fn why_not(self) -> Option<&'static str> {
        match self {
            Self::On => None,
            Self::Off => Some("client_off"),
            Self::Older => Some("client_old"),
            Self::Gone => Some("target_unavailable"),
        }
    }

    /// The same in words, for whoever opens `target`'s files.
    pub(crate) fn words(self, target: &str) -> String {
        match self {
            Self::On => format!("the Salsa client of {target} moves files"),
            Self::Off => {
                format!(
                    "the Salsa client of {target} offers no files: on that computer, \
                     `salsa-client run --files on` offers them (`run --service --files on`, as \
                     who installed it, where it is a service)"
                )
            }
            Self::Older => format!(
                "the Salsa client of {target} needs its update before it can move files: it is an \
                 older one than this server"
            ),
            Self::Gone => not_connected(target),
        }
    }
}

/// What the computer of the client target `target` does with files now, from its link on whichever
/// node, with no stream opened to ask it.
pub(crate) async fn files_of(state: &AppState, target: &str) -> anyhow::Result<FilesOf> {
    if let Some(files) = state.salsa_clients.files(target) {
        return Ok(files);
    }
    let wanted = target.to_owned();
    let said = state.db.run(move |s| s.client_files(&wanted)).await?;
    Ok(said.map_or(FilesOf::Gone, |said| FilesOf::of(&said)))
}

/// A stream asked for: its stream, and the address it came from; or why the client couldn't open
/// it (its VNC server is down).
type Opened = Result<(WebSocket, SocketAddr), String>;

struct Pending {
    target: String,
    tx: oneshot::Sender<Opened>,
}

/// What a link's run gets as it attaches.
struct Attached {
    id: u64,
    opens: mpsc::Receiver<(String, Stream)>,
    cancel: CancellationToken,
    why: Arc<OnceLock<Ended>>,
}

/// A files connection's leave to ask its computer's client for files, while it runs.
pub(crate) struct MayAskFiles(Arc<Clients>, String);

impl Drop for MayAskFiles {
    fn drop(&mut self) {
        self.0.lock().files.remove(&self.1);
    }
}

impl Clients {
    /// Lets `session`, a files connection this edge started, ask for `target`'s files.
    pub(crate) fn may_ask_files(self: &Arc<Self>, session: &str, target: &str) -> MayAskFiles {
        let mut inner = self.lock();
        inner.files.insert(session.to_owned(), target.to_owned());
        MayAskFiles(self.clone(), session.to_owned())
    }

    fn asks_files(&self, session: &str, target: &str) -> bool {
        self.lock().files.get(session).is_some_and(|t| t == target)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Registers the link `key` (its `linked` event `seq`) for `target`, replacing (and ending)
    /// any it had here.
    fn attach(
        &self,
        target: &str,
        key: &str,
        seq: i64,
        peer: SocketAddr,
        files: FilesOf,
    ) -> Attached {
        let mut inner = self.lock();
        inner.next += 1;
        let id = inner.next;
        let cancel = CancellationToken::new();
        let why = Arc::new(OnceLock::new());
        let (opens, rx) = mpsc::channel(16);
        let link = Link {
            id,
            key: key.to_owned(),
            seq,
            opens,
            peer,
            files,
            cancel: cancel.clone(),
            why: why.clone(),
            streams: Arc::new(()),
        };
        if let Some(old) = inner.links.insert(target.to_owned(), link) {
            old.end(Ended::Replaced);
        }
        Attached {
            id,
            opens: rx,
            cancel,
            why,
        }
    }

    /// The client streams this node carries for other nodes' sessions now.
    pub(crate) fn carried(&self) -> u32 {
        self.lock().carried.len() as u32
    }

    /// What a drained node does at each beat: each link that carries no stream of
    /// this node's sessions is told to move ([`CLOSE_MOVED`]), and each client stream it carries
    /// for another node's session is asked to move.
    pub(crate) fn drain(&self) {
        let mut inner = self.lock();
        let idle: Vec<String> = inner
            .links
            .iter()
            .filter(|(_, l)| Arc::strong_count(&l.streams) == 1)
            .map(|(target, _)| target.clone())
            .collect();
        for target in idle {
            if let Some(link) = inner.links.remove(&target) {
                tracing::info!(
                    target,
                    "this node is drained: a Salsa client's link is told to move"
                );
                link.end(Ended::Moved);
            }
        }
        for ask in inner.carried.values() {
            ask.notify_one();
        }
    }

    /// Registers a stream this node carries for another node's session: its ask
    /// to move, and what forgets it as the carry ends.
    fn carry(&self) -> (Arc<tokio::sync::Notify>, CarriedGuard<'_>) {
        let mut inner = self.lock();
        inner.next += 1;
        let id = inner.next;
        let ask = Arc::new(tokio::sync::Notify::new());
        inner.carried.insert(id, ask.clone());
        (ask, CarriedGuard(self, id))
    }

    /// Registers the stream `id` of `target`, open here: what its continuation is sent to, and
    /// what forgets it as it ends.
    fn live(&self, id: &str, target: &str) -> (mpsc::Receiver<Split>, LiveGuard<'_>) {
        let (tx, rx) = mpsc::channel(1);
        self.lock()
            .live
            .insert(id.to_owned(), (target.to_owned(), tx));
        (rx, LiveGuard(self, id.to_owned()))
    }

    /// Where the continuation of `target`'s stream `id` goes, if it is open here.
    fn continuation(&self, id: &str, target: &str) -> Option<mpsc::Sender<Split>> {
        self.lock()
            .live
            .get(id)
            .filter(|(t, _)| t == target)
            .map(|(_, tx)| tx.clone())
    }

    /// A link's turn to open: the store's read and write that open a link
    /// go [`LINK_AT_ONCE`] at a time, in the order they came. `None` for one that waited
    /// [`LINK_WAIT`]: it is refused ([`busy`]).
    async fn link_turn(&self) -> Option<tokio::sync::OwnedSemaphorePermit> {
        let turn = self.linking.0.clone().acquire_owned();
        tokio::time::timeout(LINK_WAIT, turn).await.ok()?.ok()
    }

    /// Whether `target`'s client has its link open on this node now.
    pub(crate) fn connected(&self, target: &str) -> bool {
        self.lock().links.contains_key(target)
    }

    /// How many links this node holds.
    pub(crate) fn links(&self) -> usize {
        self.lock().links.len()
    }

    /// Forgets the link `id` of `target`, if it is still the target's.
    fn detach(&self, target: &str, id: u64) {
        let mut inner = self.lock();
        if inner.links.get(target).is_some_and(|l| l.id == id)
            && let Some(link) = inner.links.remove(target)
        {
            link.cancel.cancel();
        }
    }

    /// Ends the client of `target` on this node: its link and every stream (the target was
    /// removed, or is no longer a client's).
    pub(crate) fn revoke(&self, target: &str) {
        let mut inner = self.lock();
        if let Some(link) = inner.links.remove(target) {
            link.end(Ended::Removed);
        }
        inner.end_streams(target);
    }

    /// Ends `target`'s link here, with `why`, if an event numbered `seq` came after it, and it isn't
    /// the link `but`.
    fn end_older(&self, target: &str, seq: i64, but: Option<&str>, why: Ended) -> bool {
        let mut inner = self.lock();
        let older = inner
            .links
            .get(target)
            .is_some_and(|l| l.seq < seq && but != Some(l.key.as_str()));
        if older && let Some(link) = inner.links.remove(target) {
            link.end(why);
        }
        older
    }

    /// Acts on one of the clients' events, on this node `me` ([`watch`]).
    fn apply(&self, me: &str, event: &ClientEvent) {
        let target = event.target.as_str();
        let ended = match event.kind {
            // One link for a target: a newer one, here or on another node, ends this one.
            ClientEventKind::Linked => {
                let but = (event.node == me).then_some(event.link.as_str());
                self.end_older(target, event.seq, but, Ended::Replaced)
            }
            // The computer that held the old token is shut out.
            ClientEventKind::Enrolled => self.end_older(target, event.seq, None, Ended::Removed),
            // Its streams through another node's link end too.
            ClientEventKind::Removed => {
                let ended = self.end_older(target, event.seq, None, Ended::Removed);
                self.lock().end_streams(target);
                ended
            }
        };
        if ended {
            tracing::info!(
                target,
                event = event.kind.as_str(),
                by = %event.node,
                "a Salsa client's link ended by the clients' events"
            );
        }
    }

    /// Waits for the stream `id` of `target`, registered first: the stream, or why there is none.
    fn expect(&self, target: &str, id: &str) -> (oneshot::Receiver<Opened>, CancellationToken) {
        let mut inner = self.lock();
        let (tx, rx) = oneshot::channel();
        inner.pending.insert(
            id.to_owned(),
            Pending {
                target: target.to_owned(),
                tx,
            },
        );
        let end = inner
            .ends
            .entry(target.to_owned())
            .or_default()
            .child_token();
        (rx, end)
    }

    /// Asks this node's link of `target` for the stream `id`. A client that serves no files isn't
    /// asked for them.
    async fn ask(&self, target: &str, id: &str, stream: Stream) -> Asked {
        let link = self
            .lock()
            .links
            .get(target)
            .map(|l| (l.opens.clone(), l.files));
        match link {
            Some((_, files)) if stream == Stream::Files && files != FilesOf::On => {
                Asked::NoFiles(files)
            }
            Some((opens, _)) if opens.send((id.to_owned(), stream)).await.is_ok() => Asked::Yes,
            _ => Asked::Gone,
        }
    }

    /// What the client of `target`, if this node holds its link, said of its files.
    fn files(&self, target: &str) -> Option<FilesOf> {
        self.lock().links.get(target).map(|l| l.files)
    }

    /// Asks the client of `target`, whose link this node holds, for a stream, and waits for it: the
    /// stream, the client's address, and what ends it. `me` is this node, which the id names.
    async fn open(&self, target: &str, stream: Stream, me: &str) -> Result<OpenStream, String> {
        let (link, peer, busy) = {
            let inner = self.lock();
            let Some(link) = inner.links.get(target) else {
                return Err(not_connected(target));
            };
            (link.cancel.clone(), link.peer, link.streams.clone())
        };
        let id = stream_id(me);
        let (rx, _end) = self.expect(target, &id);
        let asked = self.ask(target, &id, stream).await;
        let got = if asked == Asked::Yes {
            tokio::time::timeout(OPEN_TIMEOUT, rx)
                .await
                .ok()
                .and_then(Result::ok)
        } else {
            None
        };
        self.lock().pending.remove(&id);
        if let Asked::NoFiles(files) = asked {
            return Err(files.words(target));
        }
        match got {
            Some(Ok((ws, _))) => Ok(OpenStream {
                ws,
                id,
                peer,
                end: link.child_token(),
                link: Some(busy),
            }),
            Some(Err(message)) => Err(format!("the Salsa client of {target}: {message}")),
            None if asked == Asked::Gone => {
                Err(format!("the Salsa client of {target} has just gone"))
            }
            None => Err(didnt_open(target)),
        }
    }

    /// The stream `id`'s waiter, if `target`'s link asked for it.
    fn take_pending(&self, id: &str, target: &str) -> Option<oneshot::Sender<Opened>> {
        let mut inner = self.lock();
        if inner.pending.get(id).is_some_and(|p| p.target == target) {
            inner.pending.remove(id).map(|p| p.tx)
        } else {
            None
        }
    }
}

/// A stream the client opened: its WebSocket and id, the client's address, what ends it, and,
/// through this node's link, what holds that link busy while it is open.
pub(crate) struct OpenStream {
    pub(crate) ws: WebSocket,
    pub(crate) id: String,
    peer: SocketAddr,
    end: CancellationToken,
    link: Option<Arc<()>>,
}

impl std::fmt::Debug for OpenStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenStream")
            .field("id", &self.id)
            .field("peer", &self.peer)
            .finish_non_exhaustive()
    }
}

/// Forgets a carried stream as its carry ends ([`Clients::carry`]).
struct CarriedGuard<'a>(&'a Clients, u64);

impl Drop for CarriedGuard<'_> {
    fn drop(&mut self) {
        self.0.lock().carried.remove(&self.1);
    }
}

/// Forgets a stream open here as it ends ([`Clients::live`]).
struct LiveGuard<'a>(&'a Clients, String);

impl Drop for LiveGuard<'_> {
    fn drop(&mut self) {
        self.0.lock().live.remove(&self.1);
    }
}

/// A stream's WebSocket, split: its writer and its reader.
type Split = (
    futures_util::stream::SplitSink<WebSocket, Message>,
    futures_util::stream::SplitStream<WebSocket>,
);

/// The message each end of a moving stream writes last on the old one.
const MOVED: &str = r#"{"moved":true}"#;
/// The message a drained node sends the client on a stream it carries: dial it again.
pub(crate) const MOVE: &str = r#"{"move":true}"#;

/// Whether a stream's text message is `{"moved": true}`.
fn is_moved(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text).is_ok_and(|v| v["moved"] == true)
}

/// What an open says when its computer's link is on a node that didn't answer: a node that died,
/// not yet given up, whose computers are linking again elsewhere (a run waits for them:
/// [`crate::runs`]'s `LINK_WAIT`).
pub(crate) const LINK_NODE_SILENT: &str = "which didn't answer";

fn not_connected(target: &str) -> String {
    salsa_ipc::unreachable(
        salsa_ipc::UNREACHABLE_OFFLINE,
        &format!("the Salsa client of {target} isn't connected: start it on its computer"),
    )
}

fn didnt_open(target: &str) -> String {
    format!(
        "the Salsa client of {target} didn't open a stream within {} s",
        OPEN_TIMEOUT.as_secs()
    )
}

/// A new stream's id: `st-`, 32 hex digits, `.` and the node that waits for it,
/// to which a stream that reaches another node is carried.
fn stream_id(me: &str) -> String {
    format!("{}.{me}", salsa_ipc::random_id::<16>("st-"))
}

/// The node a stream's id names, if any.
fn stream_node(id: &str) -> Option<&str> {
    id.rsplit_once('.')
        .map(|(_, node)| node)
        .filter(|n| crate::config::node_name_ok(n))
}

/// The bearer token of a request.
fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}

/// The client target `headers`' token names, if any.
async fn authorized(state: &AppState, headers: &HeaderMap) -> Option<String> {
    let token = bearer(headers)?.to_owned();
    state
        .db
        .run(move |s| s.client_by_token(&token))
        .await
        .ok()
        .flatten()
}

fn refuse(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

/// `POST /client/enrol`'s body: a code, or a key with the sshd's host key pin.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Enrol {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    key: Option<String>,
    hostname: String,
    #[serde(default)]
    host_key: Option<String>,
    /// `false`: the computer offers no shell (`--ssh off`).
    #[serde(default)]
    shell: Option<bool>,
}

/// `POST /client/enrol`: the code (or the key) for the target's name and the client's token.
pub(crate) async fn enrol(State(state): State<AppState>, body: Option<Json<Enrol>>) -> Response {
    let shape =
        "the body must be {\"code\", \"hostname\"} or {\"key\", \"hostname\", \"host_key\"}";
    let Some(Json(body)) = body else {
        return refuse(StatusCode::BAD_REQUEST, shape);
    };
    let (code, key) = match (body.code, body.key) {
        (Some(code), None) if body.host_key.is_none() && body.shell.is_none() => (Some(code), None),
        (None, Some(key)) => (None, Some(key)),
        _ => return refuse(StatusCode::BAD_REQUEST, shape),
    };
    let hostname = body.hostname;
    if let Err(e) = salsa_control::salsa_client::check_hostname(&hostname) {
        return refuse_why(StatusCode::BAD_REQUEST, &e, "hostname");
    }
    if let Some(key) = key {
        if body.shell == Some(false) && body.host_key.is_some() {
            return refuse(
                StatusCode::BAD_REQUEST,
                "a computer that offers no shell (\"shell\": false) sends no host key",
            );
        }
        // None: no shell; else its sshd, with its host key when sent.
        let sshd = (body.shell != Some(false)).then_some(body.host_key);
        return enrol_with_key(&state, key, hostname, sshd).await;
    }
    let code = code.unwrap_or_default();
    let now = salsa_control::store::now();
    let name = hostname.clone();
    match state
        .db
        .run(move |s| s.enrol_client(&code, &name, now))
        .await
    {
        Ok(Some(enrolled)) => {
            tracing::info!(target = %enrolled.target, hostname, "a Salsa client enrolled");
            // Another computer that held the target's old token is shut out at once here, and
            // within a [`WATCH_EVERY`] on the node that holds its link.
            state.salsa_clients.revoke(&enrolled.target);
            Json(json!({ "target": enrolled.target, "token": enrolled.token.as_str() }))
                .into_response()
        }
        Ok(None) => {
            tracing::info!(hostname, "a Salsa client's enrolment refused");
            refuse(
                StatusCode::FORBIDDEN,
                "the code isn't valid: it was mistyped, used already, or has ended (codes last \
                 an hour); ask an admin for a new one",
            )
        }
        Err(e) => enrol_failed(e),
    }
}

/// A refusal with its reason, which the client turns into an exit code of its own.
fn refuse_why(status: StatusCode, message: &str, reason: &str) -> Response {
    (status, Json(json!({ "error": message, "reason": reason }))).into_response()
}

/// A key's `rate_limited`, to be tried again in `retry_after` seconds.
fn rate_limited(message: &str, retry_after: i64) -> Response {
    try_again(
        StatusCode::TOO_MANY_REQUESTS,
        message,
        "rate_limited",
        retry_after,
    )
}

/// An enrolment whose store call failed. One that the store couldn't do now (busy past its
/// timeout: a burst of writers, a commit stalled on the disk; or away) is `store_away`, 503, to be
/// tried again in a second: it wrote nothing, and the same enrolment passes a moment later.
/// Any other failure is 500.
fn enrol_failed(e: anyhow::Error) -> Response {
    if salsa_control::store::is_passing(&e) {
        tracing::warn!(error = %format!("{e:#}"), "a Salsa client's enrolment: the store is busy or away");
        return try_again(
            StatusCode::SERVICE_UNAVAILABLE,
            crate::api::STORE_AWAY,
            "store_away",
            1,
        );
    }
    tracing::warn!(error = %format!("{e:#}"), "enrolling a Salsa client");
    refuse(
        StatusCode::INTERNAL_SERVER_ERROR,
        "the server couldn't enrol it",
    )
}

/// A refusal for `reason` that passes: the same request may be sent again in `retry_after`
/// seconds (its `Retry-After`).
fn try_again(status: StatusCode, message: &str, reason: &str, retry_after: i64) -> Response {
    let mut response = (
        status,
        Json(json!({ "error": message, "reason": reason, "retry_after": retry_after })),
    )
        .into_response();
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(retry_after));
    response
}

/// `POST /client/enrol` with a key.
async fn enrol_with_key(
    state: &AppState,
    key: String,
    hostname: String,
    sshd: Option<Option<String>>,
) -> Response {
    use salsa_control::client_keys::{ItsShell, Refusal};
    let Ok(_turn) = state.salsa_clients.enrolling.0.try_acquire() else {
        return rate_limited(
            "the server is enrolling as many computers as it takes at once: try again in a second",
            1,
        );
    };
    let now = salsa_control::store::now();
    let name = hostname.clone();
    let answer = state
        .db
        .run(move |s| {
            let its_shell = match &sshd {
                Some(pin) => ItsShell::Sshd(pin.as_deref()),
                None => ItsShell::Off,
            };
            s.enrol_with_key(&key, &name, its_shell, now)
        })
        .await;
    match answer {
        Ok(Ok(enrolled)) => {
            tracing::info!(
                target = %enrolled.target,
                hostname,
                key = %enrolled.key,
                waiting = enrolled.waiting,
                "a Salsa client enrolled with a key"
            );
            Json(json!({
                "target": enrolled.target,
                "token": enrolled.token.as_str(),
                "shell": enrolled.shell,
                "shell_user": enrolled.shell_user,
                "desktop": enrolled.desktop,
                "waiting": enrolled.waiting,
                "key": enrolled.key,
            }))
            .into_response()
        }
        Ok(Err(refusal)) => {
            tracing::info!(
                hostname,
                reason = refusal.reason(),
                "a key's enrolment refused"
            );
            let message = refusal.message();
            match refusal {
                Refusal::RateLimited { retry_after } => rate_limited(&message, retry_after),
                Refusal::Hostname(_) | Refusal::HostKey(_) => {
                    refuse_why(StatusCode::BAD_REQUEST, &message, refusal.reason())
                }
                Refusal::Unknown | Refusal::Revoked | Refusal::Expired | Refusal::Full { .. } => {
                    refuse_why(StatusCode::FORBIDDEN, &message, refusal.reason())
                }
            }
        }
        Err(e) => enrol_failed(e),
    }
}

/// `GET /client/link`: the client's link, for its token.
pub(crate) async fn link(
    State(state): State<AppState>,
    headers: HeaderMap,
    peer: Option<axum::Extension<crate::Peer>>,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(turn) = state.salsa_clients.link_turn().await else {
        return busy();
    };
    let Some(target) = authorized(&state, &headers).await else {
        return refuse(
            StatusCode::UNAUTHORIZED,
            "this computer's token isn't valid: it was removed from Salsa, or enrolled again",
        );
    };
    // A drained node takes no new link; the client tries again after its backoff.
    if state.trust.draining() {
        return refuse(
            StatusCode::SERVICE_UNAVAILABLE,
            "this node is drained: link to another",
        );
    }
    let peer = peer.map_or(crate::Peer::UNKNOWN, |p| p.0).0;
    let said = crate::client_updates::said(&headers);
    let files = headers.get(FILES_HEADER).and_then(|v| v.to_str().ok());
    let files = FilesOf::of(files.unwrap_or_default());
    ws.max_message_size(MAX_MESSAGE)
        .max_frame_size(MAX_MESSAGE)
        .read_buffer_size(LINK_READ_BUFFER)
        .on_upgrade(move |socket| {
            let (tx, rx) = socket.split();
            run_link(state, tx, rx, target, peer, (said, files), turn)
        })
}

/// A link refused its turn ([`Clients::link_turn`]): 503 with `Retry-After`, and the client dials
/// again after its own wait.
fn busy() -> Response {
    let mut busy = refuse(
        StatusCode::SERVICE_UNAVAILABLE,
        "the server is linking as many computers as it takes at once: try again shortly",
    );
    busy.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(1));
    busy
}

/// A link's message: the client couldn't open the stream `failed`.
#[derive(Deserialize)]
struct Failed {
    failed: String,
    message: String,
}

/// Why a link ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    Closed,
    Silent,
    Removed,
    Replaced,
    /// This node stops: the client links again, to another.
    Moved,
}

/// A link's run, on its WebSocket's two halves: its row in the store, then what it carries,
/// until it ends. It reads nothing of the store while it is open ([`watch`] does, for every link).
/// `turn` is its place among the links being opened ([`LINK_AT_ONCE`]), given back once its row
/// is written. `said` is what its client said of its build, which the same
/// store call records, and which decides the build it is offered ([`crate::client_updates`]), and
/// of its files.
async fn run_link<Tx, Rx>(
    state: AppState,
    mut tx: Tx,
    mut rx: Rx,
    target: String,
    peer: SocketAddr,
    (said, files): (Option<ClientSaid>, FilesOf),
    turn: tokio::sync::OwnedSemaphorePermit,
) where
    Tx: Sink<Message> + Unpin,
    Rx: futures_util::Stream<Item = Result<Message, axum::Error>> + Unpin,
{
    // A stopping node waits for its links, as for its SWP connections, so that each is told to
    // move (CLOSE_MOVED) before the process exits.
    let _tracked = state.tracker.token();
    let close = |code: u16, reason: &str| {
        Message::Close(Some(CloseFrame {
            code,
            reason: reason.into(),
        }))
    };
    let clients = state.salsa_clients.clone();
    let key = salsa_ipc::random_id::<12>("cl-");
    let now = salsa_control::store::now();
    let placed = {
        let (target, key, said) = (target.clone(), key.clone(), said.clone());
        state
            .db
            .run(move |s| s.client_linked(&target, &key, said.as_ref(), files.as_str(), now))
            .await
    };
    drop(turn);
    let seq = match placed {
        Ok(Some(seq)) => seq,
        Ok(None) => {
            let _ = tx
                .send(close(
                    CLOSE_REMOVED,
                    "this computer was removed from Salsa, or enrolled again",
                ))
                .await;
            return;
        }
        Err(e) => {
            tracing::warn!(target, error = %format!("{e:#}"), "a Salsa client's link not placed in the store");
            let _ = tx
                .send(close(
                    1011,
                    "the server couldn't write its store: try again",
                ))
                .await;
            return;
        }
    };
    let Attached {
        id,
        mut opens,
        cancel,
        why,
    } = clients.attach(&target, &key, seq, peer, files);
    tracing::info!(target, %peer, link = key, "a Salsa client connected");
    if let Some((build, why)) = said.as_ref().and_then(|s| s.failed.as_ref()) {
        tracing::warn!(
            target,
            build,
            why,
            "a Salsa client couldn't take a build: no client is offered it"
        );
        clients.updates.halt(build);
    }
    // The build it is offered: as it opens, then as the rollout changes.
    let mut rollout = clients.updates.watch();
    rollout.mark_changed();
    let mut offered = None;
    // The certificate it is to trust: as it opens, then as one replaces another.
    let mut certificate = clients.certificate.subscribe();
    certificate.mark_changed();
    let mut ping = tokio::time::interval(PING_EVERY);
    let mut heard = Instant::now();
    let me = state.identity.name.clone();
    let mut elsewhere = Elsewhere::default();
    let ended = loop {
        tokio::select! {
            () = cancel.cancelled() => break why.get().copied().unwrap_or(Ended::Removed),
            () = state.shutdown.cancelled() => break Ended::Moved,
            Ok(()) = rollout.changed(), if said.is_some() => {
                let offer = said.as_ref().and_then(|s| rollout.borrow_and_update().offer(&target, s));
                if offer != offered {
                    // An offer taken back (off, a halt, a smaller share) is said too, so that a
                    // client holding the build for a session's end drops it.
                    let text = offer.clone().unwrap_or_else(|| json!({ "update": null }));
                    if tx.send(Message::Text(text.to_string().into())).await.is_err() {
                        break Ended::Closed;
                    }
                    offered = offer;
                }
            }
            Ok(()) = certificate.changed() => {
                let named = certificate.borrow_and_update().clone();
                if let Some(named) = named
                    && tx.send(Message::Text(named.to_string().into())).await.is_err()
                {
                    break Ended::Closed;
                }
            }
            Some((id, stream)) = opens.recv() => {
                elsewhere.asked(&id, &me);
                let open = match stream {
                    Stream::Desktop => json!({ "open": id }),
                    Stream::Shell | Stream::Files => {
                        json!({ "open": id, "stream": stream.as_str() })
                    }
                };
                let open = Message::Text(open.to_string().into());
                if tx.send(open).await.is_err() {
                    break Ended::Closed;
                }
            }
            message = rx.next() => match message {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break Ended::Closed,
                Some(Ok(Message::Text(text))) => {
                    heard = Instant::now();
                    // `{"failed": ID, "message": M}`: the client couldn't open that stream.
                    if let Ok(Failed { failed, message }) = serde_json::from_str(&text) {
                        let message: String = message.chars().take(300).collect();
                        if let Some(tx) = clients.take_pending(&failed, &target) {
                            let _ = tx.send(Err(message));
                        } else if let Some(node) = elsewhere.failed(&failed) {
                            // Asked for by a session on another node.
                            let body = json!({ "failed": failed, "target": target, "message": message });
                            tokio::spawn(tell(state.clone(), node, body));
                        }
                    }
                }
                Some(Ok(_)) => heard = Instant::now(),
            },
            _ = ping.tick() => {
                // A machine's pause isn't the client's silence: three pings' worth.
                if heard.elapsed() > PING_EVERY * 3 {
                    break Ended::Silent;
                }
                if tx.send(Message::Ping(Default::default())).await.is_err() {
                    break Ended::Closed;
                }
            }
        }
    };
    let why = match ended {
        Ended::Removed => {
            let _ = tx
                .send(close(
                    CLOSE_REMOVED,
                    "this computer was removed from Salsa, or enrolled again",
                ))
                .await;
            "removed"
        }
        Ended::Replaced => {
            let _ = tx
                .send(close(
                    CLOSE_REPLACED,
                    "another salsa-client connected with this computer's enrolment",
                ))
                .await;
            "replaced"
        }
        Ended::Moved => {
            let _ = tx
                .send(close(
                    CLOSE_MOVED,
                    "this server is stopping: link again, to another",
                ))
                .await;
            "moved"
        }
        Ended::Silent => "silent",
        Ended::Closed => "closed",
    };
    clients.detach(&target, id);
    tracing::info!(target, %peer, why, "a Salsa client's link ended");
    // Its row, unless a newer link has it now.
    let db = state.db.clone();
    tokio::spawn(async move {
        if let Err(e) = db.run(move |s| s.client_unlinked(&target, &key)).await {
            tracing::warn!(error = %format!("{e:#}"), "a Salsa client's link not unplaced");
        }
    });
}

/// The streams a link was asked for by another node's session, until [`OPEN_TIMEOUT`]: a
/// client's `failed` is told to that node for one of these alone, once, so that a client can't
/// make its node call another for ids it was never asked for.
#[derive(Default)]
struct Elsewhere(HashMap<String, Instant>);

impl Elsewhere {
    /// The link was asked for the stream `id`; `me` is this node.
    fn asked(&mut self, id: &str, me: &str) {
        if stream_node(id).is_some_and(|n| n != me) {
            self.0.retain(|_, at| at.elapsed() < OPEN_TIMEOUT);
            self.0.insert(id.to_owned(), Instant::now());
        }
    }

    /// The node to tell of the client's `failed` for `id`, if it was asked for one elsewhere.
    fn failed(&mut self, id: &str) -> Option<String> {
        let at = self.0.remove(id)?;
        (at.elapsed() < OPEN_TIMEOUT)
            .then(|| stream_node(id).map(str::to_owned))
            .flatten()
    }
}

/// Tells `node` what a link said of a stream it waits for: a client's `failed`.
async fn tell(state: AppState, node: String, body: serde_json::Value) {
    match crate::relay::ask(&state, &node, "/cluster/client", &body).await {
        Ok((StatusCode::OK, _)) => {}
        Ok((status, answer)) => {
            tracing::info!(%node, %status, %answer, "a client's failed stream not told");
        }
        Err(e) => tracing::warn!(%node, error = %e, "a client's failed stream not told"),
    }
}

/// Reads the clients' events every [`WATCH_EVERY`], from the newest at its start, and acts on
/// each in order ([`Clients::apply`]): one read a tick, whatever this node's links, until
/// shutdown. Where the store's commits are seen as they land ([`crate::db::Db::looks`]) it reads
/// at a commit, which is the only time an event can be new, and every ten periods besides.
pub(crate) async fn watch(state: AppState) {
    let mut looks = state.db.looks(WATCH_EVERY);
    let mut last: Option<i64> = None;
    let me = state.identity.name.clone();
    loop {
        tokio::select! {
            () = state.shutdown.cancelled() => return,
            () = looks.next() => {}
        }
        let Some(after) = last else {
            last = state.db.run(|s| s.client_events_last()).await.ok();
            continue;
        };
        match state.db.run(move |s| s.client_events_after(after)).await {
            Ok(events) => {
                for event in events {
                    last = Some(event.seq);
                    state.salsa_clients.apply(&me, &event);
                }
            }
            // The store is busy: read it again next time.
            Err(e) => tracing::debug!(error = %format!("{e:#}"), "the clients' events"),
        }
    }
}

/// `POST /cluster/client`'s body: a stream asked of the link this node holds (`open`), or the
/// client's word that it couldn't open one this node waits for (`failed`).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ClusterClient {
    target: String,
    #[serde(default)]
    open: Option<String>,
    #[serde(default)]
    stream: Option<String>,
    #[serde(default)]
    failed: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

/// The largest body `POST /cluster/client` reads.
const MAX_CLUSTER_CLIENT_BODY: usize = 4096;

/// `POST /cluster/client`: another node's ask about a Salsa client's stream, over
/// a link its bound hello marked ([`crate::relay`]). `{"target", "open": ID, "stream":
/// "desktop"|"ssh"|"files"}` sends the open down the target's link, which this node holds: 200, or
/// 404 `not_connected`, or 409 `no_files` with the words for the person, for a client that serves
/// none. `{"target", "failed": ID, "message"}` is the client's word that it couldn't
/// open the stream ID, which this node waits for: 200, or 404 `no_such_stream`. A body that isn't
/// one is 400 (first, as `POST /cluster/hello`'s is), and one on any other connection 403
/// `not_a_node`.
pub(crate) async fn cluster_client(
    State(state): State<AppState>,
    link: Option<axum::Extension<crate::relay::Link>>,
    body: axum::body::Bytes,
) -> Response {
    let answer = |status: StatusCode, error: &str, reason: &str| {
        (status, Json(json!({"error": error, "reason": reason}))).into_response()
    };
    let malformed = || {
        answer(
            StatusCode::BAD_REQUEST,
            "malformed",
            "the body is {\"target\", \"open\": ID, \"stream\"} or {\"target\", \"failed\": ID, \
             \"message\"}",
        )
    };
    if body.len() > MAX_CLUSTER_CLIENT_BODY {
        return malformed();
    }
    let Ok(asked) = serde_json::from_slice::<ClusterClient>(&body) else {
        return malformed();
    };
    let stream = match asked.stream.as_deref() {
        None | Some("desktop") => Stream::Desktop,
        Some("ssh") => Stream::Shell,
        Some("files") => Stream::Files,
        Some(_) => return malformed(),
    };
    if !link.as_ref().is_some_and(|l| l.node().is_some()) {
        tracing::warn!("a client's stream asked on a connection no node's hello marked, refused");
        return answer(
            StatusCode::FORBIDDEN,
            "not_a_node",
            "a client's stream is asked over a connection a node of this instance proved itself \
             on, with its bound hello (POST /cluster/hello)",
        );
    }
    match (asked.open, asked.failed) {
        (Some(id), None) => match state.salsa_clients.ask(&asked.target, &id, stream).await {
            Asked::Yes => {
                tracing::info!(target = %asked.target, stream = %id, "a client's stream asked by another node");
                Json(json!({})).into_response()
            }
            Asked::NoFiles(files) => answer(
                StatusCode::CONFLICT,
                "no_files",
                &files.words(&asked.target),
            ),
            Asked::Gone => answer(
                StatusCode::NOT_FOUND,
                "not_connected",
                &not_connected(&asked.target),
            ),
        },
        (None, Some(id)) => match state.salsa_clients.take_pending(&id, &asked.target) {
            Some(tx) => {
                let message = asked.message.unwrap_or_default();
                let _ = tx.send(Err(message.chars().take(300).collect()));
                Json(json!({})).into_response()
            }
            None => answer(StatusCode::NOT_FOUND, "no_such_stream", "no such stream"),
        },
        _ => malformed(),
    }
}

/// `GET /client/stream/{id}`: a stream the link asked for. One whose id names another node, which
/// waits for it, is carried there over the relay, which checks the token again.
pub(crate) async fn stream(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    peer: Option<axum::Extension<crate::Peer>>,
    Path(id): Path<String>,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(target) = authorized(&state, &headers).await else {
        return refuse(
            StatusCode::UNAUTHORIZED,
            "this computer's token isn't valid",
        );
    };
    let ws = ws.max_message_size(MAX_MESSAGE).max_frame_size(MAX_MESSAGE);
    // The client dials a stream again when a drained node that carried it asks.
    let moved = uri
        .query()
        .is_some_and(|q| q.split('&').any(|p| p == "moved=1"));
    if let Some(node) = stream_node(&id).filter(|n| *n != state.identity.name)
        && let Some(upgrade) = crate::relay::Upgrade::of(&uri, &headers)
    {
        if moved && state.trust.draining() {
            return refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                "this node is drained: dial the stream through another",
            );
        }
        let remote = match crate::relay::open_ws(&state, node, &upgrade, false).await {
            Ok(remote) => remote,
            Err(e) => {
                tracing::info!(%node, stream = %id, error = %e, "a client's stream not carried");
                return refuse(StatusCode::NOT_FOUND, "no such stream");
            }
        };
        tracing::info!(%node, %target, stream = %id, moved, "carrying a client's stream to its session's node");
        let shutdown = state.shutdown.clone();
        return ws.on_upgrade(move |socket| async move {
            let (ask, _carried) = state.salsa_clients.carry();
            crate::relay::carry_ws(socket, remote, shutdown, Some(ask)).await;
        });
    }
    if moved {
        // The continuation of a stream open here, dialed again through another node.
        let Some(tx) = state.salsa_clients.continuation(&id, &target) else {
            return refuse(StatusCode::NOT_FOUND, "no such stream");
        };
        tracing::info!(%target, stream = %id, "a client's stream dialed again: it goes on, on the new one");
        return ws.on_upgrade(move |socket| async move {
            let _ = tx.send(socket.split()).await;
        });
    }
    let Some(tx) = state.salsa_clients.take_pending(&id, &target) else {
        return refuse(StatusCode::NOT_FOUND, "no such stream");
    };
    let peer = peer.map_or(crate::Peer::UNKNOWN, |p| p.0).0;
    ws.on_upgrade(move |socket| async move {
        let _ = tx.send(Ok((socket, peer)));
    })
}

/// Copies between a client's stream and the socket the adapter holds, until either ends or
/// `cancel`. A continuation that comes on `moves` (the client dialed the stream again)
/// takes the old one's place: this end writes [`MOVED`] on the old one, and the rest on the new
/// one; it reads the old one up to the client's [`MOVED`], then the new one. One that doesn't come
/// within [`OPEN_TIMEOUT`] of the client's marker ends the stream.
async fn relay<Tx, Rx, L>(
    ws: (Tx, Rx),
    local: L,
    cancel: CancellationToken,
    mut moves: mpsc::Receiver<(Tx, Rx)>,
) where
    Tx: Sink<Message> + Unpin,
    Rx: futures_util::Stream<Item = Result<Message, axum::Error>> + Unpin,
    L: tokio::io::AsyncRead + tokio::io::AsyncWrite,
{
    let (mut tx, mut rx) = ws;
    let (mut r, mut w) = tokio::io::split(local);
    let mut buf = vec![0u8; MAX_WRITE];
    // After this end's marker: the old one's writer, closed once the client's marker is read.
    let mut old_tx: Option<Tx> = None;
    // The continuation's reader, read once the client's marker is.
    let mut next_rx: Option<Rx> = None;
    // The client's marker read, and no continuation yet: since when.
    let mut waiting: Option<Instant> = None;
    loop {
        let wait_until = waiting.map(|at| at + OPEN_TIMEOUT);
        tokio::select! {
            () = cancel.cancelled() => break,
            () = async { tokio::time::sleep_until(wait_until.unwrap()).await }, if wait_until.is_some() => {
                tracing::info!("a client's stream moved, and its continuation didn't come: it ends");
                break;
            }
            Some((new_tx, new_rx)) = moves.recv(), if old_tx.is_none() && next_rx.is_none() => {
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
            }
            message = rx.next(), if waiting.is_none() => match message {
                Some(Ok(Message::Binary(bytes))) => {
                    if w.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Text(text))) if is_moved(&text) => match next_rx.take() {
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
                    let _ = tx.send(Message::Close(None)).await;
                    break;
                }
                Ok(n) => {
                    let bytes = axum::body::Bytes::copy_from_slice(&buf[..n]);
                    if tx.send(Message::Binary(bytes)).await.is_err() {
                        break;
                    }
                }
            },
        }
    }
}

/// Serves the dialer's asks on the client streams' channel until it closes.
pub(crate) async fn serve_dialer(state: AppState, socket: IpcSocket) {
    if let Err(e) = socket.hello(Channel::Clients).await {
        tracing::warn!("the client streams' hello: {e}");
        return;
    }
    loop {
        let (request, fds) = match socket.recv_fds::<ClientRequest>().await {
            Ok(Some(request)) => request,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!("the client streams' channel: {e}");
                return;
            }
        };
        let Some(reply) = fds.into_iter().next() else {
            continue;
        };
        let (target, session, stream) = match request {
            ClientRequest::Open { target, session } => (target, session, Stream::Desktop),
            // The ssh target's session, on its computer's link.
            ClientRequest::OpenShell {
                computer,
                target,
                session,
            } => {
                tracing::info!(target, computer, session, "a shell through a Salsa client");
                (computer, session, Stream::Shell)
            }
            ClientRequest::OpenFiles { target, session } => (target, session, Stream::Files),
        };
        tokio::spawn(answer(state.clone(), target, session, stream, reply));
    }
}

/// What a stream carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stream {
    /// RFB, from the computer's VNC server (or the client's own screen).
    Desktop,
    /// SSH, from the computer's sshd.
    Shell,
    /// SFTP, from the client's own file server.
    Files,
}

impl Stream {
    fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Shell => "ssh",
            Self::Files => "files",
        }
    }
}

/// Asks the client of `target`, whose link another node holds, for a stream: the
/// open goes to the link's node over the relay, and the stream, dialed back to whichever node,
/// comes here by its id. The stream, the address it came from, and what ends it.
pub(crate) async fn open_elsewhere(
    state: &AppState,
    target: &str,
    stream: Stream,
) -> Result<OpenStream, String> {
    let me = state.identity.name.clone();
    let wanted = target.to_owned();
    let node = match state.db.run(move |s| s.client_link_node(&wanted)).await {
        Ok(Some((node, true))) if node != me => node,
        Ok(_) => return Err(not_connected(target)),
        Err(e) => {
            return Err(format!(
                "the store didn't say where the Salsa client of {target} is linked: {e:#}"
            ));
        }
    };
    let clients = &state.salsa_clients;
    let id = stream_id(&me);
    let (rx, end) = clients.expect(target, &id);
    let body = json!({ "target": target, "open": id, "stream": stream.as_str() });
    let asked = crate::relay::ask(state, &node, "/cluster/client", &body).await;
    let got = match asked {
        Ok((StatusCode::OK, _)) => tokio::time::timeout(OPEN_TIMEOUT, rx)
            .await
            .map_err(|_| didnt_open(target))
            .and_then(|r| r.map_err(|_| format!("the Salsa client of {target} has just gone"))),
        Ok((StatusCode::CONFLICT, answer)) if answer["error"] == "no_files" => {
            let words = answer["reason"].as_str().unwrap_or_default();
            Err(words.chars().take(300).collect())
        }
        // A node from before files were moved doesn't know the ask, in a rolling upgrade.
        Ok((StatusCode::BAD_REQUEST, _)) if stream == Stream::Files => Err(format!(
            "the Salsa client of {target} is linked to the node {node}, which needs its update \
             before it can move files"
        )),
        Ok((status, answer)) => {
            tracing::info!(target, %node, %status, %answer, "a client's stream refused by its link's node");
            Err(not_connected(target))
        }
        Err(e) => {
            tracing::warn!(target, %node, error = %e, "a client's stream not asked of its link's node");
            Err(format!(
                "the Salsa client of {target} is linked to the node {node}, {LINK_NODE_SILENT}: \
                 try again shortly"
            ))
        }
    };
    clients.lock().pending.remove(&id);
    match got {
        Ok(Ok((ws, peer))) => {
            tracing::info!(target, %node, stream = %id, "a client's stream through another node's link");
            Ok(OpenStream {
                ws,
                id,
                peer,
                end,
                link: None,
            })
        }
        Ok(Err(message)) => Err(format!("the Salsa client of {target}: {message}")),
        Err(e) => Err(e),
    }
}

/// Whether `session` is a files connection to `target`, whose setting lets files go some way now.
/// The adapters of desktops read what a computer sends them, and aren't trusted to ask for no more
/// than their session has.
async fn may_move_files(state: &AppState, session: &str, target: &str) -> bool {
    if !state.salsa_clients.asks_files(session, target) {
        return false;
    }
    let name = target.to_owned();
    match state.db.run(move |s| s.target(&name)).await {
        Ok(target) => target.is_some_and(|t| t.files.uploads() || t.files.downloads()),
        Err(e) => {
            tracing::warn!(target, "reading the target failed: {e:#}");
            false
        }
    }
}

/// Answers one ask on its own socket: the stream's socket, or why there is none. `target` is the
/// client target whose link carries it.
async fn answer(
    state: AppState,
    target: String,
    session: String,
    stream: Stream,
    reply: std::os::fd::OwnedFd,
) {
    let Ok(reply) = IpcSocket::from_owned(reply) else {
        return;
    };
    // A computer a key enrolled that waits for an admin opens for nobody: its
    // roles and its folder already keep people out; this holds for `--dev` too.
    let computer = target.clone();
    let opened = match state.db.run(move |s| s.client_waiting(&computer)).await {
        Ok(false)
            if stream == Stream::Files && !may_move_files(&state, &session, &target).await =>
        {
            tracing::warn!(
                target,
                session,
                "a stream of files asked for by a session that has none"
            );
            Err(format!("this session may not move {target}'s files"))
        }
        Ok(true) => Err(salsa_ipc::unreachable(
            salsa_ipc::UNREACHABLE_WAITING,
            &format!(
                "{target} waits for an admin to admit it (salsa target admit {target}): nobody \
                 may open it until then"
            ),
        )),
        Err(e) => Err(format!(
            "the store didn't say whether {target} may open: {e:#}"
        )),
        Ok(false) if state.salsa_clients.connected(&target) => {
            state
                .salsa_clients
                .open(&target, stream, &state.identity.name)
                .await
        }
        Ok(false) => open_elsewhere(&state, &target, stream).await,
    };
    let opened = opened.and_then(|open| {
        let OpenStream {
            ws,
            id,
            peer,
            end: cancel,
            link,
        } = open;
        let (ours, theirs) = std::os::unix::net::UnixStream::pair()
            .map_err(|e| format!("a socket for {target}'s stream: {e}"))?;
        ours.set_nonblocking(true)
            .and_then(|()| theirs.set_nonblocking(true))
            .map_err(|e| format!("a socket for {target}'s stream: {e}"))?;
        let ours = tokio::net::UnixStream::from_std(ours)
            .map_err(|e| format!("a socket for {target}'s stream: {e}"))?;
        let clients = state.salsa_clients.clone();
        let target = target.clone();
        tokio::spawn(async move {
            let (moves, _live) = clients.live(&id, &target);
            relay(ws.split(), ours, cancel, moves).await;
            drop(link);
        });
        Ok((theirs, peer))
    });
    let sent = match opened {
        Ok((theirs, peer)) => {
            tracing::info!(target, session, %peer, "a Salsa client's stream opened");
            reply
                .send_fds(&ClientReply::Opened { peer }, &[theirs.as_fd()])
                .await
        }
        Err(message) => {
            tracing::info!(target, session, message, "no Salsa client stream");
            reply.send(&ClientReply::Refused { message }).await
        }
    };
    if let Err(e) = sent {
        tracing::debug!(target, "the client stream's reply: {e}");
    }
}

/// Whether `file` is a download's name: `salsa-client-` and then letters, digits, `-`, `_` and
/// `.`, with no `..`.
fn download_name(file: &str) -> bool {
    file.strip_prefix(DOWNLOAD_PREFIX).is_some_and(|rest| {
        !rest.is_empty()
            && !rest.contains("..")
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    })
}

/// The client builds `[client] downloads` offers, by file name, sorted: what `/download/` serves.
/// None without the table, or when its directory can't be read (logged).
pub(crate) fn downloads(config: &crate::config::Config) -> Vec<String> {
    let Some(dir) = &config.client_downloads else {
        return Vec::new();
    };
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            tracing::warn!(dir = %dir.display(), error = %e, "reading [client] downloads");
            return Vec::new();
        }
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        // A build's signature is served beside it, and isn't a build.
        .filter(|name| download_name(name) && !name.ends_with(".sig"))
        .collect();
    names.sort();
    names
}

/// `GET /download/{file}`: a client build from `[client] downloads`, streamed from its file (it is
/// megabytes, and the route is public).
pub(crate) async fn download(
    State(state): State<AppState>,
    Path(file): Path<String>,
    request: axum::extract::Request,
) -> Response {
    let Some(dir) = state.config.targets.client_downloads.clone() else {
        return (StatusCode::NOT_FOUND, "this server offers no downloads").into_response();
    };
    if !download_name(&file) {
        return (StatusCode::NOT_FOUND, "no such download").into_response();
    }
    let Ok(mut response) = tower::ServiceExt::oneshot(ServeFile::new(dir.join(&file)), request)
        .await
        .map(IntoResponse::into_response);
    if response.status() == StatusCode::NOT_FOUND {
        return (StatusCode::NOT_FOUND, "no such download").into_response();
    }
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(value) = HeaderValue::from_str(&format!("attachment; filename=\"{file}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    response
}

/// Starts the client streams' channel: makes its socketpair, sends the dialer its end on the
/// egress, and serves the other.
pub(crate) async fn start(
    state: AppState,
    egress: &crate::oauth::cimd::EgressChannel,
) -> anyhow::Result<()> {
    let (ours, theirs) = salsa_ipc::raw_pair()?;
    egress.give_clients(theirs).await?;
    let socket = IpcSocket::from_owned(ours)?;
    tokio::spawn(serve_dialer(state, socket));
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Enrolment through the router: a key's enrolment answers the computer's targets, each
    /// refusal its own reason and status, and a flood of a leaked key's enrolments is bounded
    /// (its rate, at most [`ENROL_AT_ONCE`] at once) while the server answers others.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_key_enrols_through_the_router_and_a_flood_of_it_is_bounded() {
        use crate::app_api::tests::{DEV_HOST, PIN, call, dev_state, h};
        use salsa_control::client_keys::{KeyInput, Offers};
        let (state, _dir, _agent) = dev_state(&[]).await;
        let now = salsa_control::store::now();
        let make = |per_minute: i64, offers: Offers| {
            let input = KeyInput {
                folder: "floor-3".into(),
                offers,
                shell_user: offers.shell().then(|| "ops".to_owned()),
                admit: false,
                cap: 1000,
                per_minute,
                expires_at: now + 3600,
            };
            let db = state.db.clone();
            async move {
                db.run(move |s| Ok(s.client_key_make(&input, "u-admin", now)?.unwrap()))
                    .await
                    .unwrap()
                    .key
                    .to_string()
            }
        };
        let key = make(1000, Offers::Both).await;
        let app = crate::http::router(state.clone());
        let json_body = h(&[("content-type", "application/json")]);
        let post = |body: serde_json::Value| {
            let (app, headers) = (app.clone(), json_body.clone());
            async move {
                call(
                    &app,
                    "POST",
                    "/client/enrol",
                    &headers,
                    Some(body.to_string()),
                )
                .await
            }
        };

        let a = post(json!({"key": key, "hostname": "PC-1.corp", "host_key": PIN})).await;
        assert_eq!(a.status, StatusCode::OK, "{a:?}");
        assert_eq!(a.json["target"], "pc-1");
        assert_eq!(a.json["shell"], "pc-1-shell");
        assert_eq!(a.json["shell_user"], "ops");
        assert_eq!(a.json["desktop"], true);
        assert_eq!(a.json["waiting"], false);
        assert!(a.json["token"].as_str().unwrap().starts_with("sct_"));
        assert!(a.json["key"].as_str().unwrap().starts_with("ek-"));
        let b = post(json!({"key": key, "hostname": "pc-1", "host_key": PIN})).await;
        assert_eq!(b.json["target"], "pc-1-2", "{b:?}");
        // A computer with no sshd (`--ssh off`): its desktop alone, from the same key.
        let w = post(json!({"key": key, "hostname": "WIN-1", "shell": false})).await;
        assert_eq!(w.status, StatusCode::OK, "{w:?}");
        assert_eq!(
            (&w.json["target"], &w.json["shell"], &w.json["shell_user"]),
            (&json!("win-1"), &json!(null), &json!(null))
        );
        assert_eq!(w.json["desktop"], true);
        // A key that offers the shell alone: its computer's client is told it offers no desktop.
        let shell = make(1000, Offers::Shell).await;
        let s = post(json!({"key": shell, "hostname": "SRV-1", "host_key": PIN})).await;
        assert_eq!(s.status, StatusCode::OK, "{s:?}");
        assert_eq!(
            (&s.json["shell"], &s.json["desktop"]),
            (&json!("srv-1-shell"), &json!(false))
        );

        for (body, status, reason) in [
            (
                json!({"key": "sek_no", "hostname": "pc"}),
                403,
                "key_unknown",
            ),
            (
                json!({"key": key, "hostname": "pc_1", "host_key": PIN}),
                400,
                "hostname",
            ),
            (
                json!({"key": key, "hostname": "pc 1", "host_key": PIN}),
                400,
                "hostname",
            ),
            (json!({"key": key, "hostname": "pc-2"}), 400, "host_key"),
        ] {
            let a = post(body.clone()).await;
            assert_eq!(
                (a.status.as_u16(), &a.json["reason"]),
                (status, &json!(reason)),
                "{body}: {a:?}"
            );
            assert!(
                a.json["error"].as_str().is_some_and(|e| !e.is_empty()),
                "{a:?}"
            );
        }
        // A code and a key together, a host key or a shell with a code, or a host key from a
        // computer with no shell, is no body.
        for body in [
            json!({"key": key, "code": "x", "hostname": "pc"}),
            json!({"code": "x", "hostname": "pc", "host_key": PIN}),
            json!({"code": "x", "hostname": "pc", "shell": false}),
            json!({"key": key, "hostname": "pc", "shell": false, "host_key": PIN}),
            json!({"hostname": "pc"}),
        ] {
            assert_eq!(
                post(body.clone()).await.status,
                StatusCode::BAD_REQUEST,
                "{body}"
            );
        }

        // A leaked key's flood: 300 at once, of a key that allows 40 a minute.
        let leaked = make(40, Offers::Desktop).await;
        let flood = futures_util::future::join_all(
            (0..300).map(|i| post(json!({"key": leaked, "hostname": format!("x-{i}")}))),
        );
        // Meanwhile a person's request that reads the store is answered.
        let same = h(&[("host", DEV_HOST), ("origin", "https://127.0.0.1:8443")]);
        let other = async {
            tokio::time::timeout(
                Duration::from_secs(10),
                call(&app, "GET", "/api/v1/targets", &same, None),
            )
            .await
            .expect("answered during the flood")
        };
        let (answers, other) = tokio::join!(flood, other);
        assert_eq!(other.status, StatusCode::OK, "{other:?}");
        let enrolled = answers
            .iter()
            .filter(|a| a.status == StatusCode::OK)
            .count();
        let limited: Vec<_> = answers
            .iter()
            .filter(|a| a.status == StatusCode::TOO_MANY_REQUESTS)
            .collect();
        assert!((1..=40).contains(&enrolled), "{enrolled} enrolled");
        assert_eq!(enrolled + limited.len(), 300);
        assert!(limited.iter().all(|a| {
            a.json["reason"] == "rate_limited"
                && a.json["retry_after"]
                    .as_i64()
                    .is_some_and(|s| (1..=60).contains(&s))
        }));
        // Once the flood is over, the key's minute holds: 40 at most, whatever the order.
        let mut more = 0;
        for i in 0..60 {
            if post(json!({"key": leaked, "hostname": format!("y-{i}")}))
                .await
                .status
                == StatusCode::OK
            {
                more += 1;
            }
        }
        assert_eq!(enrolled + more, 40, "the key's rate");
    }

    /// An enrolment while the store is busy (another connection holds its write lock past the
    /// busy timeout, as a burst of writers or a stalled commit does) is told to try again, 503
    /// `store_away` with its `retry_after`, not 500 "couldn't enrol it", which a computer's client
    /// takes as the end; and the same enrolment passes once the store
    /// is free.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_enrolment_while_the_store_is_busy_is_told_to_try_again() {
        use crate::app_api::tests::{call, dev_state, h};
        use salsa_control::client_keys::{KeyInput, Offers};
        let (state, _dir, _agent) = dev_state(&[]).await;
        let now = salsa_control::store::now();
        let input = KeyInput {
            folder: "floor-3".into(),
            offers: Offers::Desktop,
            shell_user: None,
            admit: false,
            cap: 10,
            per_minute: 10,
            expires_at: now + 3600,
        };
        let key = state
            .db
            .run(move |s| Ok(s.client_key_make(&input, "u-admin", now)?.unwrap()))
            .await
            .unwrap()
            .key
            .to_string();
        let app = crate::http::router(state.clone());
        let body = json!({"key": key, "hostname": "pc-1", "shell": false}).to_string();
        let headers = h(&[("content-type", "application/json")]);
        let post = || call(&app, "POST", "/client/enrol", &headers, Some(body.clone()));

        let holder = salsa_control::Store::open(&state.config.state_dir).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let busy = post().await;
        assert_eq!(busy.status, StatusCode::SERVICE_UNAVAILABLE, "{busy:?}");
        assert_eq!(
            (&busy.json["reason"], &busy.json["retry_after"]),
            (&json!("store_away"), &json!(1)),
            "{busy:?}"
        );
        assert_eq!(busy.json["error"], crate::api::STORE_AWAY);

        holder.execute_batch("ROLLBACK").unwrap();
        let a = post().await;
        assert_eq!(a.status, StatusCode::OK, "{a:?}");
        assert_eq!(a.json["target"], "pc-1", "nothing was written while busy");
    }

    #[test]
    fn download_names_are_plain() {
        assert!(download_name("salsa-client-linux-x86_64"));
        assert!(download_name("salsa-client-linux-aarch64"));
        assert!(!download_name("salsa-client-"));
        assert!(!download_name("salsa"));
        assert!(!download_name("salsa-client-../x"));
        assert!(!download_name("salsa-client-a/b"));
    }

    fn peer() -> SocketAddr {
        "192.0.2.1:1".parse().unwrap()
    }

    #[tokio::test]
    async fn a_link_replaced_ends_and_a_revoked_target_ends_its_streams() {
        let clients = Clients::default();
        assert!(
            clients
                .open("box", Stream::Desktop, "n1")
                .await
                .unwrap_err()
                .contains("isn't connected")
        );
        let first = clients.attach("box", "cl-1", 1, peer(), FilesOf::On);
        assert!(clients.connected("box"));
        let second = clients.attach("box", "cl-2", 2, peer(), FilesOf::On);
        assert!(first.cancel.is_cancelled());
        assert_eq!(first.why.get(), Some(&Ended::Replaced));
        // The first link's end doesn't take the second's place.
        clients.detach("box", first.id);
        assert!(clients.connected("box"));
        // A stream through another node's link ends with a revoke too.
        let (_rx, remote) = clients.expect("box", "st-x.n2");
        clients.revoke("box");
        assert!(second.cancel.is_cancelled() && remote.is_cancelled());
        assert_eq!(second.why.get(), Some(&Ended::Removed));
        assert!(!clients.connected("box"));
        assert!(clients.take_pending("st-x.n2", "box").is_none());
        clients.detach("box", second.id);
    }

    /// A link that says its build is recorded in the store by its own call, and
    /// offered the build the rollout gives it as it opens; one that says it couldn't take a build
    /// halts it on this node at once, and the next link is offered nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_link_says_its_build_and_is_offered_the_rollout_s() {
        use salsa_control::client_updates::{ClientBuild, Mode, Updates};
        let dir = tempfile::tempdir().unwrap();
        let state = dev_state(dir.path()).await;
        let sha = |c: char| c.to_string().repeat(64);
        let said = |failed: Option<String>| ClientSaid {
            version: "0.1.0".into(),
            build: sha('a'),
            platform: "linux-x86_64".into(),
            failed: failed.map(|b| (b, "it exited at its start (1)".into())),
        };
        let fleet: Vec<ClientBuild> = ["box-1", "box-2"]
            .iter()
            .map(|t| ClientBuild {
                target: (*t).into(),
                version: "0.1.0".into(),
                build: sha('a'),
                platform: "linux-x86_64".into(),
                seen_at: 1,
            })
            .collect();
        let build = crate::client_updates::Build {
            file: "salsa-client-linux-x86_64".into(),
            sha256: sha('b'),
            signature: Some("SIG".into()),
        };
        let choice = Updates {
            mode: Mode::On,
            build_key: Some("KEY".into()),
            ..Updates::default()
        };
        state
            .salsa_clients
            .updates
            .set(crate::client_updates::rollout(&choice, &[build], &fleet));
        for name in ["box-1", "box-2"] {
            client_target(&state, name).await;
        }
        let (mut from_edge, _to_edge) =
            link_halves_saying(&state, "box-1", Some(said(None)), FilesOf::On);
        let offer = tokio::time::timeout(Duration::from_secs(10), from_edge.recv())
            .await
            .unwrap()
            .unwrap();
        let Message::Text(offer) = offer else {
            panic!("{offer:?}");
        };
        let offer: serde_json::Value = serde_json::from_str(&offer).unwrap();
        assert_eq!(offer["update"]["build"], sha('b'));
        assert_eq!(offer["update"]["file"], "salsa-client-linux-x86_64");
        assert_eq!(offer["update"]["key"], "KEY");
        let builds = state.db.run(|s| s.client_builds()).await.unwrap();
        assert_eq!(builds.len(), 1);
        assert_eq!(
            (builds[0].target.as_str(), &builds[0].build),
            ("box-1", &sha('a'))
        );

        // box-2 couldn't take it: halted, here at once and in the store.
        let (mut second, _to_second) =
            link_halves_saying(&state, "box-2", Some(said(Some(sha('b')))), FilesOf::On);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while state
            .db
            .run(|s| s.client_updates())
            .await
            .unwrap()
            .halted
            .is_none()
        {
            assert!(std::time::Instant::now() < deadline, "not halted");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // What a link is sent in a while: pings alone, no offer.
        async fn offers(rx: &mut mpsc::UnboundedReceiver<Message>) -> Vec<Message> {
            let mut texts = Vec::new();
            let until = tokio::time::Instant::now() + Duration::from_millis(500);
            while let Ok(Some(m)) = tokio::time::timeout_at(until, rx.recv()).await {
                if matches!(m, Message::Text(_)) {
                    texts.push(m);
                }
            }
            texts
        }
        assert_eq!(
            offers(&mut second).await,
            [],
            "box-2 was offered the build it couldn't take"
        );
        // box-1, offered it before, is told the offer is taken back.
        assert_eq!(
            offers(&mut from_edge).await,
            [Message::Text(r#"{"update":null}"#.into())],
            "box-1's offer of the halted build wasn't taken back"
        );
        let (mut third, _to_third) =
            link_halves_saying(&state, "box-1", Some(said(None)), FilesOf::On);
        assert_eq!(
            offers(&mut third).await,
            [],
            "box-1 was offered the halted build"
        );
    }

    /// What the clients' events do to this node's link of a target. A link made
    /// on another node, or a newer one here, ends it (one link for a target), and its own event
    /// doesn't; an enrolment ends a link older than it, as `removed`, and not a newer one; a
    /// removal ends the streams through another node's link too.
    #[tokio::test]
    async fn the_clients_events_end_the_links_older_than_them() {
        let clients = Clients::default();
        let event = |seq, kind, node: &str, link: &str| ClientEvent {
            seq,
            target: "box".into(),
            kind,
            node: node.into(),
            link: link.into(),
        };
        let own = clients.attach("box", "cl-a", 10, peer(), FilesOf::On);
        clients.apply("n1", &event(10, ClientEventKind::Linked, "n1", "cl-a"));
        assert!(!own.cancel.is_cancelled(), "its own event ended it");
        // An older event of another node's link (read late) ends nothing.
        clients.apply("n1", &event(9, ClientEventKind::Linked, "n2", "cl-old"));
        clients.apply("n1", &event(8, ClientEventKind::Enrolled, "n2", ""));
        assert!(!own.cancel.is_cancelled());
        clients.apply("n1", &event(11, ClientEventKind::Linked, "n3", "cl-b"));
        assert!(own.cancel.is_cancelled());
        assert_eq!(own.why.get(), Some(&Ended::Replaced));
        assert!(!clients.connected("box"));

        let link = clients.attach("box", "cl-c", 13, peer(), FilesOf::On);
        clients.apply("n1", &event(12, ClientEventKind::Enrolled, "n2", ""));
        assert!(
            !link.cancel.is_cancelled(),
            "a link newer than the enrolment"
        );
        clients.apply("n1", &event(14, ClientEventKind::Enrolled, "n2", ""));
        assert_eq!(link.why.get(), Some(&Ended::Removed));

        let (_rx, remote) = clients.expect("box", "st-y.n1");
        clients.apply("n1", &event(15, ClientEventKind::Removed, "", ""));
        assert!(remote.is_cancelled());
        assert!(clients.take_pending("st-y.n1", "box").is_none());
    }

    /// A client's `failed` is told to another node only for a stream this link
    /// was asked for on its behalf, once, and not after the open gave up.
    #[tokio::test(start_paused = true)]
    async fn a_client_s_failed_is_told_only_for_a_stream_asked_elsewhere() {
        let mut elsewhere = Elsewhere::default();
        let (theirs, ours) = (stream_id("n2"), stream_id("n1"));
        elsewhere.asked(&theirs, "n1");
        elsewhere.asked(&ours, "n1");
        // Never asked: a forged id naming a node is no one's.
        assert_eq!(elsewhere.failed(&stream_id("n3")), None);
        assert_eq!(elsewhere.failed(&ours), None);
        assert_eq!(elsewhere.failed(&theirs).as_deref(), Some("n2"));
        assert_eq!(elsewhere.failed(&theirs), None, "told twice");
        let late = stream_id("n2");
        elsewhere.asked(&late, "n1");
        tokio::time::advance(OPEN_TIMEOUT).await;
        assert_eq!(elsewhere.failed(&late), None, "told after the open gave up");
    }

    #[test]
    fn a_stream_s_id_names_the_node_that_waits_for_it() {
        let id = stream_id("n-2");
        assert!(id.starts_with("st-") && id.len() == 3 + 32 + 4, "{id}");
        assert_eq!(stream_node(&id), Some("n-2"));
        assert_eq!(stream_node("st-0123"), None);
        assert_eq!(stream_node("st-0123.bad_name"), None);
    }

    #[tokio::test]
    async fn an_open_asks_the_link_and_times_out_without_a_stream() {
        use std::sync::Arc;
        let clients = Arc::new(Clients::default());
        let mut link = clients.attach("box", "cl-1", 1, peer(), FilesOf::On);
        tokio::time::pause();
        let opening = {
            let clients = clients.clone();
            tokio::spawn(
                async move { clients.open("box", Stream::Desktop, "n1").await.map(|_| ()) },
            )
        };
        let (id, stream) = link.opens.recv().await.unwrap();
        assert!(id.starts_with("st-") && id.ends_with(".n1"), "{id}");
        assert_eq!(stream, Stream::Desktop);
        // Another target's client can't take it.
        assert!(clients.take_pending(&id, "other").is_none());
        let e = opening.await.unwrap().unwrap_err();
        assert!(e.contains("didn't open a stream"), "{e}");
        assert!(clients.take_pending(&id, "box").is_none());

        // A shell is asked for on the same link, as an ssh stream, and is
        // the computer's target's to take.
        let opening = {
            let clients = clients.clone();
            tokio::spawn(async move { clients.open("box", Stream::Shell, "n1").await.map(|_| ()) })
        };
        let (id, stream) = link.opens.recv().await.unwrap();
        assert_eq!(stream, Stream::Shell);
        assert!(clients.take_pending(&id, "box").is_some());
        let e = opening.await.unwrap().unwrap_err();
        assert!(
            e.contains("has just gone") || e.contains("didn't open"),
            "{e}"
        );
    }

    /// A client is asked for its files only if it said it serves them: an older one would answer with
    /// its desktop. The refusal comes at once, with words for the person, and the other streams
    /// of the same link open as ever.
    #[tokio::test]
    async fn only_a_client_that_serves_files_is_asked_for_them() {
        let clients = Clients::default();
        for (said, code, words) in [
            ("", "client_old", "needs its update"),
            ("off", "client_off", "run --files on"),
        ] {
            let files = FilesOf::of(said);
            assert_eq!(files.as_str(), said);
            assert_eq!(files.why_not(), Some(code));
            let mut link = clients.attach("box", "cl-1", 1, peer(), files);
            let e = clients.open("box", Stream::Files, "n1").await.unwrap_err();
            assert!(e.contains(words), "{e}");
            assert!(link.opens.try_recv().is_err(), "{said:?}: it was asked");
            assert_eq!(clients.ask("box", "st-1", Stream::Shell).await, Asked::Yes);
        }
        let mut link = clients.attach("box", "cl-2", 2, peer(), FilesOf::of("on"));
        assert_eq!(clients.files("box"), Some(FilesOf::On));
        assert_eq!(clients.ask("box", "st-2", Stream::Files).await, Asked::Yes);
        let asked = link.opens.recv().await.unwrap();
        assert_eq!(asked, ("st-2".to_owned(), Stream::Files));
        assert_eq!(
            clients.ask("other", "st-3", Stream::Files).await,
            Asked::Gone
        );
    }

    /// What a client said is known from its link here, and from the store for a link elsewhere.
    #[tokio::test]
    async fn a_computer_s_files_are_known_with_no_stream_opened() {
        let dir = tempfile::tempdir().unwrap();
        let state = dev_state(dir.path()).await;
        client_target(&state, "box").await;
        assert_eq!(files_of(&state, "box").await.unwrap(), FilesOf::Gone);
        let (_from_edge, _to_edge) = link_halves_saying(&state, "box", None, FilesOf::Off);
        let deadline = Instant::now() + Duration::from_secs(10);
        while state.salsa_clients.links() < 1 {
            assert!(Instant::now() < deadline, "the link didn't open");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(files_of(&state, "box").await.unwrap(), FilesOf::Off);
    }

    /// The adapter of a desktop's own session, which reads what the computer sends, gets no stream
    /// of its files by asking: only a files connection does, for its own target, while it runs and
    /// the target's setting lets files go some way.
    #[tokio::test]
    async fn files_are_given_to_a_files_connection_alone() {
        let dir = tempfile::tempdir().unwrap();
        let state = dev_state(dir.path()).await;
        client_target(&state, "box").await;
        client_target(&state, "other").await;
        assert!(!may_move_files(&state, "s-1", "box").await);
        let leave = state.salsa_clients.may_ask_files("s-1", "box");
        assert!(may_move_files(&state, "s-1", "box").await);
        assert!(!may_move_files(&state, "s-1", "other").await);
        assert!(!may_move_files(&state, "s-2", "box").await);
        drop(leave);
        assert!(!may_move_files(&state, "s-1", "box").await);
        let _gone = state.salsa_clients.may_ask_files("s-1", "gone");
        assert!(!may_move_files(&state, "s-1", "gone").await);
    }

    /// A drained node tells each link that holds no stream of its own sessions to
    /// move, keeps one that does, and asks each stream it carries for another node to move.
    #[tokio::test]
    async fn a_drain_moves_idle_links_and_asks_carried_streams_to_move() {
        let clients = Arc::new(Clients::default());
        let idle = clients.attach("idle", "cl-1", 1, peer(), FilesOf::On);
        let busy = clients.attach("busy", "cl-2", 2, peer(), FilesOf::On);
        let held = clients.lock().links["busy"].streams.clone();
        let (ask, carried) = clients.carry();
        assert_eq!(clients.carried(), 1);
        clients.drain();
        assert!(idle.cancel.is_cancelled());
        assert_eq!(idle.why.get(), Some(&Ended::Moved));
        assert!(!busy.cancel.is_cancelled(), "its stream holds it");
        assert!(clients.connected("busy") && !clients.connected("idle"));
        tokio::time::timeout(Duration::from_secs(1), ask.notified())
            .await
            .expect("asked to move");
        drop(carried);
        assert_eq!(clients.carried(), 0);
        drop(held);
        clients.drain();
        assert!(busy.cancel.is_cancelled(), "idle once its stream ended");
    }

    /// The session's end of a moving stream. A continuation takes the old one's
    /// place: this end writes its marker last on the old one and the rest on the new one, and reads
    /// the old one up to the client's marker, then the new one; no byte is lost or doubled,
    /// whichever comes first.
    #[tokio::test]
    async fn a_stream_goes_on_on_its_continuation_with_no_byte_lost() {
        use std::pin::Pin;
        use std::task::{Context, Poll};
        struct Tx(Option<mpsc::UnboundedSender<Message>>);
        impl Sink<Message> for Tx {
            type Error = ();
            fn poll_ready(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), ()>> {
                Poll::Ready(Ok(()))
            }
            fn start_send(self: Pin<&mut Self>, m: Message) -> Result<(), ()> {
                self.0.as_ref().ok_or(())?.send(m).map_err(|_| ())
            }
            fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), ()>> {
                Poll::Ready(Ok(()))
            }
            fn poll_close(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), ()>> {
                self.0 = None;
                Poll::Ready(Ok(()))
            }
        }
        struct Rx(mpsc::UnboundedReceiver<Result<Message, axum::Error>>);
        impl futures_util::Stream for Rx {
            type Item = Result<Message, axum::Error>;
            fn poll_next(
                mut self: Pin<&mut Self>,
                cx: &mut Context<'_>,
            ) -> Poll<Option<Self::Item>> {
                self.0.poll_recv(cx)
            }
        }
        type Client = (
            mpsc::UnboundedSender<Result<Message, axum::Error>>,
            mpsc::UnboundedReceiver<Message>,
        );
        fn socket() -> ((Tx, Rx), Client) {
            let (to, rx) = mpsc::unbounded_channel();
            let (tx, from) = mpsc::unbounded_channel();
            ((Tx(Some(tx)), Rx(rx)), (to, from))
        }
        async fn next(c: &mut Client) -> Option<Message> {
            tokio::time::timeout(Duration::from_secs(5), c.1.recv())
                .await
                .unwrap()
        }
        let bin = |b: &[u8]| Message::Binary(axum::body::Bytes::copy_from_slice(b));
        let moved = || Message::Text(MOVED.into());
        for client_marker_first in [false, true] {
            let (old, mut old_client) = socket();
            let (new, mut new_client) = socket();
            let (moves_tx, moves) = mpsc::channel(1);
            let (near, mut far) = tokio::io::duplex(1 << 16);
            let task = tokio::spawn(relay(old, near, CancellationToken::new(), moves));
            old_client.0.send(Ok(bin(b"a"))).unwrap();
            let mut got = [0u8; 1];
            far.read_exact(&mut got).await.unwrap();
            assert_eq!(&got, b"a");
            if client_marker_first {
                old_client.0.send(Ok(bin(b"b"))).unwrap();
                old_client.0.send(Ok(moved())).unwrap();
            }
            // The client's bytes on the new one wait for its marker on the old one.
            new_client.0.send(Ok(bin(b"c"))).unwrap();
            moves_tx.send(new).await.unwrap();
            assert_eq!(next(&mut old_client).await, Some(moved()));
            far.write_all(b"1").await.unwrap();
            assert_eq!(next(&mut new_client).await, Some(bin(b"1")));
            if !client_marker_first {
                old_client.0.send(Ok(bin(b"b"))).unwrap();
                old_client.0.send(Ok(moved())).unwrap();
            }
            let mut got = [0u8; 2];
            far.read_exact(&mut got).await.unwrap();
            assert_eq!(&got, b"bc", "client marker first: {client_marker_first}");
            assert_eq!(next(&mut old_client).await, None, "the old one closed");
            drop(far);
            assert_eq!(next(&mut new_client).await, Some(Message::Close(None)));
            task.await.unwrap();
        }
    }

    /// A client target named `name`, as the inventory takes it.
    pub(crate) fn client_entry(name: &str) -> salsa_control::inventory::Entry {
        salsa_control::inventory::TargetInput {
            group: None,
            client: true,
            client_of: None,
            cert_sha256: None,
            cert_ca: None,
            clipboard: None,
            clipboard_max_bytes: None,
            clipboard_formats: None,
            clipboard_max_image_bytes: None,
            files: None,
            files_via: None,
            class: None,
            audio: None,
            session_hosts: Vec::new(),
            rdp_login: Default::default(),
            name: name.into(),
            kind: salsa_control::inventory::TargetKind::Vnc,
            host: None,
            port: None,
            url: None,
            headers: Vec::new(),
            user: String::new(),
            host_key_sha256: None,
            host_ca: None,
            max_sessions: None,
            sudo_path: None,
            password_ref: None,
            osc52: None,
            osc8_schemes: None,
            roles: Vec::new(),
            tags: Vec::new(),
        }
        .check()
        .unwrap()
    }

    /// A client target named `name` in `state`'s store.
    async fn client_target(state: &AppState, name: &str) {
        let entry = client_entry(name);
        state
            .db
            .run(move |s| Ok(s.add_target(&entry, true, 1).map(|_| ())))
            .await
            .unwrap()
            .unwrap();
    }

    /// Starts the edge's own link loop for `target` on in-memory halves, and a client's end that
    /// answers each ping as a client's does, counting them in `pings`.
    fn fake_link(
        state: &AppState,
        target: &str,
        pings: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) -> tokio::task::JoinHandle<()> {
        let (mut from_edge, to_edge) = link_halves(state, target);
        tokio::spawn(async move {
            while let Some(m) = from_edge.recv().await {
                if let Message::Ping(data) = m {
                    pings.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let _ = to_edge.send(Ok(Message::Pong(data)));
                }
            }
        })
    }

    /// Starts the edge's own link loop for `target` on in-memory halves: what it sends the
    /// client, and where the client's messages go.
    fn link_halves(
        state: &AppState,
        target: &str,
    ) -> (
        mpsc::UnboundedReceiver<Message>,
        mpsc::UnboundedSender<Result<Message, axum::Error>>,
    ) {
        link_halves_saying(state, target, None, FilesOf::On)
    }

    /// [`link_halves`], for a client that said `said` of its build.
    fn link_halves_saying(
        state: &AppState,
        target: &str,
        said: Option<ClientSaid>,
        files: FilesOf,
    ) -> (
        mpsc::UnboundedReceiver<Message>,
        mpsc::UnboundedSender<Result<Message, axum::Error>>,
    ) {
        let (to_client, from_edge) = mpsc::unbounded_channel::<Message>();
        let (to_edge, from_client) = mpsc::unbounded_channel::<Result<Message, axum::Error>>();
        let sink = futures_util::sink::unfold(to_client, |tx, m: Message| async move {
            tx.send(m)
                .map_err(|_| axum::Error::new("the client went"))?;
            Ok::<_, axum::Error>(tx)
        });
        let stream = futures_util::stream::unfold(from_client, |mut rx| async move {
            rx.recv().await.map(|m| (m, rx))
        });
        let (state, target) = (state.clone(), target.to_owned());
        tokio::spawn(async move {
            // Its turn among the links being opened, as `link` takes it.
            let turn = state.salsa_clients.link_turn().await.expect("a turn");
            run_link(
                state,
                Box::pin(sink),
                Box::pin(stream),
                target,
                peer(),
                (said, files),
                turn,
            )
            .await;
        });
        (from_edge, to_edge)
    }

    /// An edge with `--dev`'s config in `dir`.
    async fn dev_state(dir: &std::path::Path) -> AppState {
        let config = crate::EdgeConfig {
            web_root: Some(dir.to_path_buf()),
            state_dir: dir.join("state"),
            dev: true,
            ..crate::EdgeConfig::default()
        };
        let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
        crate::test_state(config, supervisor).await
    }

    /// Links open [`LINK_AT_ONCE`] at a time, in the order they came; one
    /// that waited [`LINK_WAIT`] for its turn is refused 503 with `Retry-After`, and a turn given
    /// back goes to the next.
    #[tokio::test(start_paused = true)]
    async fn links_open_a_few_at_a_time_and_one_that_waits_too_long_is_refused() {
        let clients = Clients::default();
        let mut held = Vec::new();
        for _ in 0..LINK_AT_ONCE {
            held.push(clients.link_turn().await.expect("a turn"));
        }
        // The next waits, then is refused.
        let started = Instant::now();
        assert!(
            clients.link_turn().await.is_none(),
            "a fifth turn beside four"
        );
        let busy = busy();
        assert_eq!(busy.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(busy.headers()[header::RETRY_AFTER], "1");
        assert!(started.elapsed() >= LINK_WAIT);
        // One waiting gets the turn given back.
        let waiting = tokio::spawn({
            let clients = std::sync::Arc::new(clients);
            let c = clients.clone();
            async move { (c.link_turn().await.is_some(), clients) }
        });
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!waiting.is_finished(), "a fifth link opened beside four");
        drop(held.pop());
        let (opened, _) = waiting.await.unwrap();
        assert!(opened, "the turn given back went to the link that waited");
    }

    /// A node that stops waits for its links, as the edge's shutdown waits for
    /// what its tracker holds, so that each is told to move (4003) before the process exits.
    #[tokio::test]
    async fn a_stopping_node_tells_each_link_to_move_before_it_is_done() {
        let dir = tempfile::tempdir().unwrap();
        let state = dev_state(dir.path()).await;
        client_target(&state, "box").await;
        let (mut from_edge, _to_edge) = link_halves(&state, "box");
        let deadline = Instant::now() + Duration::from_secs(10);
        while state.salsa_clients.links() < 1 {
            assert!(Instant::now() < deadline, "the link didn't open");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // The edge's shutdown, as `Edge::serve` does it.
        state.shutdown.cancel();
        state.tracker.close();
        tokio::time::timeout(Duration::from_secs(10), state.tracker.wait())
            .await
            .unwrap();
        let mut codes = Vec::new();
        while let Ok(m) = from_edge.try_recv() {
            if let Message::Close(frame) = m {
                codes.push(frame.map(|f| f.code));
            }
        }
        assert_eq!(
            codes,
            [Some(CLOSE_MOVED)],
            "the link's close when its node stopped"
        );
    }

    /// A thousand links held open and idle for a minute (the edge's own loop, its
    /// pings answered as a client's are) make no store call: the store is read and written as each
    /// opens, and then not until it ends. The count is of every call through the edge's pool.
    #[tokio::test(start_paused = true)]
    async fn a_thousand_idle_links_make_no_store_call_in_a_minute() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        const LINKS: usize = 1000;
        let dir = tempfile::tempdir().unwrap();
        let state = dev_state(dir.path()).await;
        for i in 0..LINKS {
            client_target(&state, &format!("box-{i}")).await;
        }
        let before = state.db.calls();
        let pings = std::sync::Arc::new(AtomicUsize::new(0));
        let clients: Vec<_> = (0..LINKS)
            .map(|i| fake_link(&state, &format!("box-{i}"), pings.clone()))
            .collect();
        // Each placed in the store as it opens: one call each. (The clock is the test's, which
        // runs ahead while the store is written: the deadline is the machine's.)
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while state.salsa_clients.links() < LINKS {
            assert!(
                std::time::Instant::now() < deadline,
                "the links didn't open"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let opened = state.db.calls();
        assert_eq!(opened - before, LINKS as u64, "one call as each link opens");

        // A minute, each ping answered.
        let (start, pinged) = (Instant::now(), pings.load(Ordering::Relaxed));
        while start.elapsed() < Duration::from_secs(61) {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        assert_eq!(state.salsa_clients.links(), LINKS, "every link still open");
        assert!(
            pings.load(Ordering::Relaxed) - pinged >= 3 * LINKS,
            "the links were pinged through the minute"
        );
        assert_eq!(
            state.db.calls(),
            opened,
            "store calls while {LINKS} links stood idle for a minute"
        );
        for client in clients {
            client.abort();
        }
    }
}
