//! An SFTP version 3 client (draft-ietf-secsh-filexfer-02), as OpenSSH's `sftp-server` speaks it,
//! with the extensions `posix-rename@openssh.com`, `fsync@openssh.com` and
//! `limits@openssh.com`.
//!
//! - **Transport:** any byte stream ([`Wire`]): an SSH channel's `sftp` subsystem, or a local
//!   `sftp-server`'s stdin and stdout in tests.
//! - **Pipelining:** [`Reading`] and [`Writing`] keep as many bytes of one file in flight as their
//!   [`Window`] lets them; [`Sftp::read_range`] and [`Sftp::write_all`] run one to its end. A `READ`
//!   may return fewer bytes than asked for, so the rest is asked for again, and reading stops at
//!   the `EOF` status.
//! - **The window** follows the connection: it grows while answers come as fast as they did with
//!   little in flight, and shrinks once they wait behind more than [`QUEUE`] of the transfer's own
//!   bytes. A terminal on the same connection waits behind those bytes too, so what it waits is
//!   bounded on a slow link, and a fast or a distant one is still filled.
//! - **Sizes:** each read and write stays within the server's `limits@openssh.com`, when it offers
//!   them, and within 32 KiB otherwise.
//! - Paths are bytes, as SFTP sends them.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io;
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// The protocol version spoken.
pub const VERSION: u32 = 3;
/// The most bytes of one transfer in flight, or read ahead of who takes them: 80 MB/s at a 50 ms
/// round trip.
pub const WINDOW_MAX: u64 = 4 * 1024 * 1024;
/// The fewest: two requests of the smallest size.
pub const WINDOW_MIN: u64 = 2 * DEFAULT_IO as u64;
/// The window a transfer starts with.
const WINDOW_START: u64 = 256 * 1024;
/// How long answers may wait behind the transfer's own bytes, beyond the connection's round trip,
/// before its window shrinks.
pub const QUEUE: Duration = Duration::from_millis(40);
/// The most requests in flight: each answer is a message or more in the SSH channel's queue, and a
/// full one holds up the connection's other channels.
const REQUESTS: usize = 64;
/// The read and write size without `limits@openssh.com`.
pub const DEFAULT_IO: u32 = 32 * 1024;
/// The largest reply accepted.
const MAX_PACKET: usize = 1024 * 1024 + 1024;

const FXP_INIT: u8 = 1;
const FXP_VERSION: u8 = 2;
const FXP_OPEN: u8 = 3;
const FXP_CLOSE: u8 = 4;
const FXP_READ: u8 = 5;
const FXP_WRITE: u8 = 6;
const FXP_LSTAT: u8 = 7;
const FXP_FSTAT: u8 = 8;
const FXP_FSETSTAT: u8 = 10;
const FXP_OPENDIR: u8 = 11;
const FXP_READDIR: u8 = 12;
const FXP_REMOVE: u8 = 13;
const FXP_MKDIR: u8 = 14;
const FXP_REALPATH: u8 = 16;
const FXP_STAT: u8 = 17;
const FXP_RENAME: u8 = 18;
const FXP_STATUS: u8 = 101;
const FXP_HANDLE: u8 = 102;
const FXP_DATA: u8 = 103;
const FXP_NAME: u8 = 104;
const FXP_ATTRS: u8 = 105;
const FXP_EXTENDED: u8 = 200;
const FXP_EXTENDED_REPLY: u8 = 201;

/// `SSH_FX_*` status codes.
pub const FX_OK: u32 = 0;
pub const FX_EOF: u32 = 1;
pub const FX_NO_SUCH_FILE: u32 = 2;
pub const FX_PERMISSION_DENIED: u32 = 3;
pub const FX_FAILURE: u32 = 4;

/// The most characters kept of the words a status comes with.
const MAX_WORDS: usize = 300;

/// `SSH_FXF_*` open flags.
pub const FXF_READ: u32 = 0x01;
pub const FXF_WRITE: u32 = 0x02;
pub const FXF_CREAT: u32 = 0x08;
pub const FXF_EXCL: u32 = 0x20;

const ATTR_SIZE: u32 = 0x01;
const ATTR_UIDGID: u32 = 0x02;
const ATTR_PERMISSIONS: u32 = 0x04;
const ATTR_ACMODTIME: u32 = 0x08;
const ATTR_EXTENDED: u32 = 0x8000_0000;

pub const POSIX_RENAME: &str = "posix-rename@openssh.com";
pub const FSYNC: &str = "fsync@openssh.com";
pub const LIMITS: &str = "limits@openssh.com";
/// A Salsa client's: the folder a person's files most likely go to, answered as `REALPATH` is.
pub const DEFAULT_FOLDER: &str = "default-folder@salsa";

/// The file type bits of `permissions`.
pub const S_IFMT: u32 = 0o170_000;
pub const S_IFREG: u32 = 0o100_000;
pub const S_IFDIR: u32 = 0o040_000;
pub const S_IFLNK: u32 = 0o120_000;

/// A byte stream to an SFTP server.
#[allow(async_fn_in_trait)]
pub trait Wire {
    /// Sends `data`.
    async fn send(&mut self, data: &[u8]) -> io::Result<()>;
    /// Appends the next bytes that arrive to `buf`; false at the end of the stream.
    async fn recv(&mut self, buf: &mut Vec<u8>) -> io::Result<bool>;
}

/// A reader and a writer, such as a child process's stdout and stdin.
pub struct Pipes<R, W> {
    pub reader: R,
    pub writer: W,
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Wire for Pipes<R, W> {
    async fn send(&mut self, data: &[u8]) -> io::Result<()> {
        self.writer.write_all(data).await?;
        self.writer.flush().await
    }

    async fn recv(&mut self, buf: &mut Vec<u8>) -> io::Result<bool> {
        buf.reserve(64 * 1024);
        Ok(self.reader.read_buf(buf).await? > 0)
    }
}

/// Why a request failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The server answered with this status (never `FX_OK`).
    Status { code: u32, message: String },
    /// The stream broke or ended.
    Closed(String),
    /// The server sent something this client doesn't understand.
    Protocol(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Status { code, message } if message.is_empty() => {
                write!(f, "SFTP status {code}")
            }
            Self::Status { message, .. } => f.write_str(message),
            Self::Closed(m) => write!(f, "the SFTP stream ended: {m}"),
            Self::Protocol(m) => write!(f, "the SFTP server sent {m}"),
        }
    }
}

impl Error {
    pub fn code(&self) -> Option<u32> {
        match self {
            Self::Status { code, .. } => Some(*code),
            _ => None,
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// File attributes. Only the fields the server sent are set.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Attrs {
    pub size: Option<u64>,
    pub uid_gid: Option<(u32, u32)>,
    pub permissions: Option<u32>,
    pub atime_mtime: Option<(u32, u32)>,
}

impl Attrs {
    /// The file type bits (`S_IFMT`), if the permissions were sent.
    pub fn file_type(&self) -> Option<u32> {
        self.permissions.map(|p| p & S_IFMT)
    }

    pub fn is_regular(&self) -> bool {
        self.file_type() == Some(S_IFREG)
    }

    pub fn is_folder(&self) -> bool {
        self.file_type() == Some(S_IFDIR)
    }

    pub fn mtime(&self) -> Option<u32> {
        self.atime_mtime.map(|(_, m)| m)
    }

    /// Only these permission bits.
    pub fn mode(permissions: u32) -> Self {
        Self {
            permissions: Some(permissions),
            ..Self::default()
        }
    }

    fn encode(&self, p: &mut Packet) {
        let mut flags = 0;
        if self.size.is_some() {
            flags |= ATTR_SIZE;
        }
        if self.uid_gid.is_some() {
            flags |= ATTR_UIDGID;
        }
        if self.permissions.is_some() {
            flags |= ATTR_PERMISSIONS;
        }
        if self.atime_mtime.is_some() {
            flags |= ATTR_ACMODTIME;
        }
        p.u32(flags);
        if let Some(size) = self.size {
            p.u64(size);
        }
        if let Some((uid, gid)) = self.uid_gid {
            p.u32(uid);
            p.u32(gid);
        }
        if let Some(perm) = self.permissions {
            p.u32(perm);
        }
        if let Some((a, m)) = self.atime_mtime {
            p.u32(a);
            p.u32(m);
        }
    }

    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let flags = r.u32()?;
        let mut a = Self::default();
        if flags & ATTR_SIZE != 0 {
            a.size = Some(r.u64()?);
        }
        if flags & ATTR_UIDGID != 0 {
            a.uid_gid = Some((r.u32()?, r.u32()?));
        }
        if flags & ATTR_PERMISSIONS != 0 {
            a.permissions = Some(r.u32()?);
        }
        if flags & ATTR_ACMODTIME != 0 {
            a.atime_mtime = Some((r.u32()?, r.u32()?));
        }
        if flags & ATTR_EXTENDED != 0 {
            for _ in 0..r.u32()? {
                r.string()?;
                r.string()?;
            }
        }
        Ok(a)
    }
}

/// An open file's handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handle(Vec<u8>);

/// A request being built: its length is filled in by [`Packet::finish`].
struct Packet(Vec<u8>);

impl Packet {
    fn new(kind: u8) -> Self {
        let mut v = Vec::with_capacity(64);
        v.extend_from_slice(&[0, 0, 0, 0, kind]);
        Self(v)
    }

    fn request(kind: u8, id: u32) -> Self {
        let mut p = Self::new(kind);
        p.u32(id);
        p
    }

    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }

    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }

    fn string(&mut self, s: &[u8]) {
        self.u32(s.len() as u32);
        self.0.extend_from_slice(s);
    }

    fn finish(mut self) -> Vec<u8> {
        let len = (self.0.len() - 4) as u32;
        self.0[..4].copy_from_slice(&len.to_be_bytes());
        self.0
    }
}

/// Reads a reply's fields.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.0.len() < n {
            return Err(Error::Protocol("a truncated packet".into()));
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }

    fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64> {
        let b = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(u64::from_be_bytes(a))
    }

    fn string(&mut self) -> Result<&'a [u8]> {
        let n = self.u32()? as usize;
        self.take(n)
    }
}

/// A name in a `NAME` reply, and its attributes: a symlink's own, in a folder's listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub name: Vec<u8>,
    pub attrs: Attrs,
}

/// A reply, after its id.
pub enum Reply {
    Status { code: u32, message: String },
    Handle(Vec<u8>),
    Data(Vec<u8>),
    Name(Vec<Named>),
    Attrs(Attrs),
    Extended(Vec<u8>),
}

/// A status's words for a message: the target wrote them, so they are one line of at most
/// [`MAX_WORDS`] characters, with none that hides or that turns the text around it.
fn printable(words: &str) -> String {
    let shown: String = words
        .chars()
        .filter(|c| {
            !matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}')
        })
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = shown.split_whitespace().collect::<Vec<_>>().join(" ");
    line.chars().take(MAX_WORDS).collect()
}

impl Reply {
    fn parse(kind: u8, r: &mut Reader<'_>) -> Result<Self> {
        Ok(match kind {
            FXP_STATUS => {
                let code = r.u32()?;
                // Some servers omit the message and language.
                let message = r
                    .string()
                    .map(|m| printable(&String::from_utf8_lossy(m)))
                    .unwrap_or_default();
                Self::Status { code, message }
            }
            FXP_HANDLE => Self::Handle(r.string()?.to_vec()),
            FXP_DATA => Self::Data(r.string()?.to_vec()),
            FXP_NAME => {
                let n = r.u32()?;
                let mut names = Vec::new();
                for _ in 0..n {
                    let name = r.string()?.to_vec();
                    r.string()?; // the long name
                    let attrs = Attrs::decode(r)?;
                    names.push(Named { name, attrs });
                }
                Self::Name(names)
            }
            FXP_ATTRS => Self::Attrs(Attrs::decode(r)?),
            FXP_EXTENDED_REPLY => Self::Extended(r.0.to_vec()),
            other => return Err(Error::Protocol(format!("a reply of type {other}"))),
        })
    }

    pub fn handle(self) -> Result<Handle> {
        match self {
            Self::Handle(h) => Ok(Handle(h)),
            other => Err(other.unexpected()),
        }
    }

    fn one_name(self) -> Result<Vec<u8>> {
        match self {
            Self::Name(mut names) if names.len() == 1 => Ok(names.remove(0).name),
            Self::Name(_) => Err(Error::Protocol("a path as other than one name".into())),
            other => Err(other.unexpected()),
        }
    }

    /// `Ok` for an `FX_OK` status; the status as an error otherwise.
    fn ok(self) -> Result<()> {
        match self {
            Self::Status { code: FX_OK, .. } => Ok(()),
            other => Err(other.unexpected()),
        }
    }

    /// The error for a reply the request didn't expect: a failed status, or a protocol error.
    fn unexpected(self) -> Error {
        match self {
            Self::Status { code: FX_OK, .. } => Error::Protocol("an unexpected OK status".into()),
            Self::Status { code, message } => Error::Status { code, message },
            _ => Error::Protocol("an unexpected reply".into()),
        }
    }
}

/// An SFTP session.
pub struct Sftp<W> {
    wire: W,
    /// Received bytes, from `at`.
    buf: Vec<u8>,
    at: usize,
    next_id: u32,
    /// The requests sent and not answered yet: a reply to any other is a broken server's.
    waiting: HashSet<u32>,
    extensions: Vec<String>,
    read_max: u32,
    write_max: u32,
    /// Requests to go with the next ones sent.
    outbox: Vec<u8>,
    /// Requests whose replies nobody waits for any more.
    stale: HashSet<u32>,
    /// Of those, the `OPEN`s whose files are to be closed.
    unwanted: HashSet<u32>,
    /// Replies that came while [`Self::call`] waited for another: [`Self::reply`] gives them.
    early: VecDeque<(u32, Reply)>,
    /// The stream broke, or what came on it made no sense: nothing more can be asked.
    broken: bool,
}

impl<W: Wire> Sftp<W> {
    /// Sends `INIT`, reads `VERSION` and its extensions, and asks for the server's limits when it
    /// offers them.
    pub async fn init(wire: W) -> Result<Self> {
        let mut s = Self {
            wire,
            buf: Vec::new(),
            at: 0,
            next_id: 0,
            waiting: HashSet::new(),
            extensions: Vec::new(),
            read_max: DEFAULT_IO,
            write_max: DEFAULT_IO,
            outbox: Vec::new(),
            stale: HashSet::new(),
            unwanted: HashSet::new(),
            early: VecDeque::new(),
            broken: false,
        };
        let mut p = Packet::new(FXP_INIT);
        p.u32(VERSION);
        s.send(p.finish()).await?;
        let (kind, payload) = s.packet().await?;
        if kind != FXP_VERSION {
            return Err(Error::Protocol(format!(
                "a packet of type {kind} instead of VERSION"
            )));
        }
        let mut r = Reader(&payload);
        let version = r.u32()?;
        if version != VERSION {
            return Err(Error::Protocol(format!("SFTP version {version}, not 3")));
        }
        while !r.0.is_empty() {
            let name = String::from_utf8_lossy(r.string()?).into_owned();
            r.string()?;
            s.extensions.push(name);
        }
        if s.has(LIMITS) {
            let id = s.id();
            let mut p = Packet::request(FXP_EXTENDED, id);
            p.string(LIMITS.as_bytes());
            match s.call(id, p.finish()).await? {
                Reply::Extended(data) => {
                    let mut r = Reader(&data);
                    let (packet, read, write) = (r.u64()?, r.u64()?, r.u64()?);
                    // Each read's or write's packet must fit within the packet limit too.
                    let fit = |n: u64| {
                        let n = if n == 0 { u64::from(DEFAULT_IO) } else { n };
                        let n = if packet > 1024 {
                            n.min(packet - 1024)
                        } else {
                            n
                        };
                        n.clamp(1024, 255 * 1024) as u32
                    };
                    s.read_max = fit(read);
                    s.write_max = fit(write);
                }
                other => return Err(other.unexpected()),
            }
        }
        Ok(s)
    }

    /// Whether the server offers the extension `name`.
    pub fn has(&self, name: &str) -> bool {
        self.extensions.iter().any(|n| n == name)
    }

    /// The largest read and write sizes in use.
    pub fn io_sizes(&self) -> (u32, u32) {
        (self.read_max, self.write_max)
    }

    fn id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.waiting.insert(id);
        id
    }

    /// Sends requests already built.
    pub async fn send(&mut self, mut packet: Vec<u8>) -> Result<()> {
        if !self.outbox.is_empty() {
            packet.splice(..0, std::mem::take(&mut self.outbox));
        }
        self.wire.send(&packet).await.map_err(|e| {
            self.broken = true;
            Error::Closed(e.to_string())
        })
    }

    /// The next packet: its type and its payload.
    async fn packet(&mut self) -> Result<(u8, Vec<u8>)> {
        loop {
            let have = &self.buf[self.at..];
            if have.len() >= 4 {
                let len = u32::from_be_bytes([have[0], have[1], have[2], have[3]]) as usize;
                if len == 0 || len > MAX_PACKET {
                    self.broken = true;
                    return Err(Error::Protocol(format!("a packet of {len} bytes")));
                }
                if have.len() >= 4 + len {
                    let kind = have[4];
                    let payload = have[5..4 + len].to_vec();
                    self.at += 4 + len;
                    if self.at == self.buf.len() {
                        self.buf.clear();
                        self.at = 0;
                    } else if self.at > 1024 * 1024 {
                        self.buf.drain(..self.at);
                        self.at = 0;
                    }
                    return Ok((kind, payload));
                }
            }
            let ended = match self.wire.recv(&mut self.buf).await {
                Ok(true) => continue,
                Ok(false) => "end of stream".into(),
                Err(e) => e.to_string(),
            };
            self.broken = true;
            return Err(Error::Closed(ended));
        }
    }

    /// The next reply someone waits for, as it comes from the wire, and its id.
    async fn fresh(&mut self) -> Result<(u32, Reply)> {
        loop {
            let (kind, payload) = self.packet().await?;
            let mut r = Reader(&payload);
            let parsed = r.u32().and_then(|id| Ok((id, Reply::parse(kind, &mut r)?)));
            match parsed {
                Ok((id, _)) if !self.waiting.remove(&id) => {
                    self.broken = true;
                    return Err(not_pending(id));
                }
                Ok((id, reply)) if self.stale.remove(&id) => {
                    if self.unwanted.remove(&id)
                        && let Ok(h) = reply.handle()
                    {
                        self.queue_close(h);
                    }
                }
                Ok(reply) => return Ok(reply),
                Err(e) => {
                    self.broken = true;
                    return Err(e);
                }
            }
        }
    }

    /// The next reply to a request sent with [`Self::send`], and the request's id. It may be
    /// dropped while it waits and called again: nothing is lost, as the wires' `recv` loses nothing.
    pub async fn reply(&mut self) -> Result<(u32, Reply)> {
        match self.early.pop_front() {
            Some(early) => Ok(early),
            None => self.fresh().await,
        }
    }

    /// The replies to `ids` are no longer waited for: each is dropped when it comes.
    pub fn forget(&mut self, ids: impl IntoIterator<Item = u32>) {
        for id in ids {
            let had = self.early.len();
            self.early.retain(|(early, _)| *early != id);
            if self.early.len() == had {
                self.stale.insert(id);
            }
        }
    }

    /// A reply that came while another request was waited for, if there is one.
    pub fn early(&mut self) -> Option<(u32, Reply)> {
        self.early.pop_front()
    }

    /// The file the `OPEN` `id` opens is no longer wanted: it is closed once its handle comes.
    pub async fn close_when_open(&mut self, id: u32) {
        let early = self.early.iter().position(|(e, _)| *e == id);
        match early.and_then(|i| self.early.remove(i)) {
            Some((_, reply)) => {
                if let Ok(h) = reply.handle() {
                    let _ = self.let_go(h).await;
                }
            }
            None => {
                self.unwanted.insert(id);
                self.stale.insert(id);
            }
        }
    }

    /// Waits for the replies nobody else waits for, so that another user can have the session;
    /// false when it is of no more use.
    pub async fn settle(&mut self) -> bool {
        while !self.broken && !self.stale.is_empty() {
            let Ok((kind, payload)) = self.packet().await else {
                return false;
            };
            let mut r = Reader(&payload);
            let Ok(id) = r.u32() else {
                return false;
            };
            if !self.waiting.remove(&id) {
                return false;
            }
            self.stale.remove(&id);
            if self.unwanted.remove(&id)
                && let Ok(h) = Reply::parse(kind, &mut r).and_then(Reply::handle)
            {
                self.queue_close(h);
                if self.send(Vec::new()).await.is_err() {
                    return false;
                }
            }
        }
        !self.broken
    }

    /// The stream, to be closed.
    pub fn into_wire(self) -> W {
        self.wire
    }

    /// Sends one request and waits for its reply. Replies to others wait for [`Self::reply`].
    async fn call(&mut self, id: u32, packet: Vec<u8>) -> Result<Reply> {
        self.send(packet).await?;
        loop {
            let (got, reply) = self.fresh().await?;
            if got == id {
                return Ok(reply);
            }
            self.early.push_back((got, reply));
        }
    }

    async fn path_call(&mut self, kind: u8, path: &[u8]) -> Result<Reply> {
        let id = self.id();
        let mut p = Packet::request(kind, id);
        p.string(path);
        self.call(id, p.finish()).await
    }

    async fn attrs_call(&mut self, kind: u8, arg: &[u8]) -> Result<Attrs> {
        match self.path_call(kind, arg).await? {
            Reply::Attrs(a) => Ok(a),
            other => Err(other.unexpected()),
        }
    }

    /// `STAT`: symlinks followed.
    pub async fn stat(&mut self, path: &[u8]) -> Result<Attrs> {
        self.attrs_call(FXP_STAT, path).await
    }

    /// `LSTAT`: symlinks not followed.
    pub async fn lstat(&mut self, path: &[u8]) -> Result<Attrs> {
        self.attrs_call(FXP_LSTAT, path).await
    }

    /// `FSTAT` of an open file.
    pub async fn fstat(&mut self, h: &Handle) -> Result<Attrs> {
        self.attrs_call(FXP_FSTAT, &h.0).await
    }

    /// `FSETSTAT`: sets the attributes given.
    pub async fn fsetstat(&mut self, h: &Handle, attrs: &Attrs) -> Result<()> {
        let id = self.id();
        let mut p = Packet::request(FXP_FSETSTAT, id);
        p.string(&h.0);
        attrs.encode(&mut p);
        self.call(id, p.finish()).await?.ok()
    }

    /// `REALPATH`: the canonical absolute path, symlinks resolved. A missing last component comes
    /// back unchanged.
    pub async fn realpath(&mut self, path: &[u8]) -> Result<Vec<u8>> {
        self.path_call(FXP_REALPATH, path).await?.one_name()
    }

    /// Where a person's browsing starts: the folder a Salsa client's file server names with its
    /// extension [`DEFAULT_FOLDER`], or the account's home folder.
    pub async fn default_folder(&mut self) -> Result<Vec<u8>> {
        if !self.has(DEFAULT_FOLDER) {
            return self.realpath(b".").await;
        }
        let id = self.id();
        let mut p = Packet::request(FXP_EXTENDED, id);
        p.string(DEFAULT_FOLDER.as_bytes());
        self.call(id, p.finish()).await?.one_name()
    }

    /// `OPEN` with `FXF_*` flags, and attributes for a new file.
    pub async fn open(&mut self, path: &[u8], flags: u32, attrs: &Attrs) -> Result<Handle> {
        let (id, packet) = self.open_packet(path, flags, attrs);
        self.call(id, packet).await?.handle()
    }

    /// An `OPEN` to be sent with others.
    pub fn open_packet(&mut self, path: &[u8], flags: u32, attrs: &Attrs) -> (u32, Vec<u8>) {
        let id = self.id();
        let mut p = Packet::request(FXP_OPEN, id);
        p.string(path);
        p.u32(flags);
        attrs.encode(&mut p);
        (id, p.finish())
    }

    /// A `STAT` to be sent with others.
    fn stat_packet(&mut self, path: &[u8]) -> (u32, Vec<u8>) {
        let id = self.id();
        let mut p = Packet::request(FXP_STAT, id);
        p.string(path);
        (id, p.finish())
    }

    /// `STAT` of each of `paths`, many in flight: `None` for one that can't be read.
    pub async fn stat_all(&mut self, paths: &[Vec<u8>]) -> Result<Vec<Option<Attrs>>> {
        let mut found = vec![None; paths.len()];
        let mut pending = HashMap::new();
        let mut next = 0;
        loop {
            let mut batch = Vec::new();
            while next < paths.len() && pending.len() < REQUESTS {
                let (id, packet) = self.stat_packet(&paths[next]);
                pending.insert(id, next);
                batch.extend_from_slice(&packet);
                next += 1;
            }
            if !batch.is_empty() {
                self.send(batch).await?;
            }
            if pending.is_empty() {
                return Ok(found);
            }
            let (id, reply) = self.fresh().await?;
            let Some(i) = pending.remove(&id) else {
                self.early.push_back((id, reply));
                continue;
            };
            if let Reply::Attrs(a) = reply {
                found[i] = Some(a);
            }
        }
    }

    pub async fn open_folder(&mut self, path: &[u8]) -> Result<Handle> {
        self.path_call(FXP_OPENDIR, path).await?.handle()
    }

    /// The names in the open folder `h`, `.` and `..` left out, and whether there were more than
    /// `max`. A large folder's requests go several at a time: a server sends about a hundred names
    /// to each. A server that sends none, and no end either, has ended it.
    pub async fn read_folder(&mut self, h: &Handle, max: usize) -> Result<(Vec<Named>, bool)> {
        let mut names = Vec::new();
        let mut pending = HashSet::new();
        let (mut ahead, mut ended, mut given) = (1, false, 0);
        let result = loop {
            let mut batch = Vec::new();
            while !ended && pending.len() < ahead {
                let id = self.id();
                let mut p = Packet::request(FXP_READDIR, id);
                p.string(&h.0);
                batch.extend_from_slice(&p.finish());
                pending.insert(id);
            }
            if !batch.is_empty()
                && let Err(e) = self.send(batch).await
            {
                break Err(e);
            }
            if pending.is_empty() {
                break Ok(false);
            }
            let (id, reply) = match self.fresh().await {
                Ok(r) => r,
                Err(e) => break Err(e),
            };
            if !pending.remove(&id) {
                self.early.push_back((id, reply));
                continue;
            }
            match reply {
                Reply::Name(more) => {
                    ended |= more.is_empty();
                    given += more.len();
                    names.extend(
                        more.into_iter()
                            .filter(|n| !matches!(n.name.as_slice(), b"" | b"." | b"..")),
                    );
                    // `.` and `..` are two of those given.
                    if names.len() > max || given > max + 2 {
                        names.truncate(max);
                        break Ok(true);
                    }
                    ahead = (ahead * 2).min(8);
                }
                Reply::Status { code: FX_EOF, .. } => ended = true,
                other => break Err(other.unexpected()),
            }
        };
        self.forget(pending);
        result.map(|cut| (names, cut))
    }

    pub async fn make_folder(&mut self, path: &[u8], attrs: &Attrs) -> Result<()> {
        let id = self.id();
        let mut p = Packet::request(FXP_MKDIR, id);
        p.string(path);
        attrs.encode(&mut p);
        self.call(id, p.finish()).await?.ok()
    }

    /// Closes `h` without waiting for the answer.
    pub async fn let_go(&mut self, h: Handle) -> Result<()> {
        self.queue_close(h);
        self.send(Vec::new()).await
    }

    /// [`Self::let_go`], with the next requests sent.
    fn queue_close(&mut self, h: Handle) {
        let id = self.id();
        let mut p = Packet::request(FXP_CLOSE, id);
        p.string(&h.0);
        self.stale.insert(id);
        self.outbox.extend_from_slice(&p.finish());
    }

    pub async fn close(&mut self, h: Handle) -> Result<()> {
        self.path_call(FXP_CLOSE, &h.0).await?.ok()
    }

    pub async fn remove(&mut self, path: &[u8]) -> Result<()> {
        self.path_call(FXP_REMOVE, path).await?.ok()
    }

    /// Plain `RENAME`: OpenSSH never replaces an existing file with it.
    pub async fn rename(&mut self, from: &[u8], to: &[u8]) -> Result<()> {
        let id = self.id();
        let mut p = Packet::request(FXP_RENAME, id);
        p.string(from);
        p.string(to);
        self.call(id, p.finish()).await?.ok()
    }

    /// `posix-rename@openssh.com`: replaces `to` atomically.
    pub async fn posix_rename(&mut self, from: &[u8], to: &[u8]) -> Result<()> {
        let id = self.id();
        let mut p = Packet::request(FXP_EXTENDED, id);
        p.string(POSIX_RENAME.as_bytes());
        p.string(from);
        p.string(to);
        self.call(id, p.finish()).await?.ok()
    }

    /// `fsync@openssh.com`.
    pub async fn fsync(&mut self, h: &Handle) -> Result<()> {
        let id = self.id();
        let mut p = Packet::request(FXP_EXTENDED, id);
        p.string(FSYNC.as_bytes());
        p.string(&h.0);
        self.call(id, p.finish()).await?.ok()
    }

    fn read_packet(&mut self, h: &Handle, offset: u64, len: u32) -> (u32, Vec<u8>) {
        let id = self.id();
        let mut p = Packet::request(FXP_READ, id);
        p.string(&h.0);
        p.u64(offset);
        p.u32(len);
        (id, p.finish())
    }

    /// Reads the bytes `[from, to)`, or up to the end of the file. Fewer bytes come back only when
    /// the file ends first. `to` may be far past the end (`u64::MAX` reads to end-of-file):
    /// requests are made as they are sent, never planned ahead.
    pub async fn read_range(&mut self, h: &Handle, from: u64, to: u64) -> Result<Vec<u8>> {
        let mut window = Window::default();
        let mut reading = Reading::new(h.clone(), from, to);
        let mut out = Vec::new();
        loop {
            while let Some(data) = reading.take(usize::MAX) {
                if data.is_empty() {
                    return Ok(out);
                }
                out.extend_from_slice(&data);
            }
            let batch = reading.asks(self, &mut window, 0);
            if !batch.is_empty() {
                self.send(batch).await?;
            }
            let (id, reply) = self.reply().await?;
            match reading.heard(id, reply, &mut window) {
                Ok(true) => {}
                Ok(false) => return Err(not_pending(id)),
                Err(e) => {
                    self.forget(reading.stop().1);
                    return Err(e);
                }
            }
        }
    }

    /// Writes `data` at `offset`.
    pub async fn write_all(&mut self, h: &Handle, offset: u64, data: &[u8]) -> Result<()> {
        let mut window = Window::default();
        let mut writing = Writing::new(h.clone(), offset);
        writing.push(data.to_vec());
        let end = offset + data.len() as u64;
        while writing.written() < end {
            let batch = writing.sends(self, &mut window);
            if !batch.is_empty() {
                self.send(batch).await?;
            }
            let (id, reply) = self.reply().await?;
            match writing.heard(id, reply, &mut window) {
                Ok(true) => {}
                Ok(false) => return Err(not_pending(id)),
                Err(e) => {
                    self.forget(writing.pending());
                    return Err(e);
                }
            }
        }
        Ok(())
    }
}

fn not_pending(id: u32) -> Error {
    Error::Protocol(format!("a reply to request {id}, which isn't pending"))
}

/// How many bytes a transfer may have in flight, by how long its answers take (the module's
/// "The window"). It is judged once a round: the time the bytes in flight at its start take to be
/// answered. A round's fastest answer counts, so one slow read of a disk shrinks nothing.
#[derive(Debug)]
pub struct Window {
    bytes: u64,
    in_flight: u64,
    /// The fastest answer yet.
    base: Option<Duration>,
    /// The fastest of this round.
    round: Option<Duration>,
    /// The bytes still to be answered until the round ends.
    left: u64,
    /// Whether the window held something back this round.
    full: bool,
    /// Whether it has shrunk once: it doubles until then, and grows by a quarter after.
    settled: bool,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            bytes: WINDOW_START,
            in_flight: 0,
            base: None,
            round: None,
            left: WINDOW_START,
            full: false,
            settled: false,
        }
    }
}

impl Window {
    /// The bytes that may be in flight, or read ahead, now.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// The size of one request: small while little may be in flight, so that there are several.
    fn piece(&self, max: u32) -> u32 {
        let n = (self.bytes / 8).clamp(u64::from(DEFAULT_IO), u64::from(u32::MAX)) as u32;
        n.min(max)
    }

    /// `n` bytes in flight are no longer waited for.
    pub fn gave_up(&mut self, n: u64) {
        self.in_flight = self.in_flight.saturating_sub(n);
        self.left = self.left.min(self.in_flight.max(1));
    }

    fn sent(&mut self, n: u32) {
        self.in_flight += u64::from(n);
    }

    fn answered(&mut self, n: u32, took: Duration) {
        self.in_flight = self.in_flight.saturating_sub(u64::from(n));
        let fastest = |t: Option<Duration>| Some(t.map_or(took, |t| t.min(took)));
        self.base = fastest(self.base);
        self.round = fastest(self.round);
        self.left = self.left.saturating_sub(u64::from(n));
        if self.left > 0 {
            return;
        }
        let (base, round) = (self.base.unwrap_or(took), self.round.unwrap_or(took));
        let aim = base + QUEUE;
        if round > aim {
            let share = aim.as_secs_f64() / round.as_secs_f64();
            self.bytes = ((self.bytes as f64 * share) as u64).max(WINDOW_MIN);
            self.settled = true;
        } else if self.full && round < base + QUEUE / 2 {
            let more = if self.settled {
                self.bytes / 4
            } else {
                self.bytes
            };
            self.bytes = (self.bytes + more).min(WINDOW_MAX);
        }
        self.round = None;
        self.full = false;
        self.left = self.in_flight.max(1);
    }
}

/// A file read from one offset on, in order, ahead of who takes its bytes. Its owner sends what
/// [`Self::asks`] gives, hands every reply to [`Self::heard`] as it comes (a reply left in the SSH
/// channel's queue holds up the whole connection), and takes the bytes when it wants them: no more
/// than the window is ever held.
#[derive(Debug)]
pub struct Reading {
    handle: Handle,
    /// The next byte to give.
    at: u64,
    /// The next byte not yet asked for.
    next: u64,
    /// Where it ends: as asked, or sooner once the file's end is known.
    end: u64,
    /// The rest of short reads, asked for again before anything new.
    again: VecDeque<(u64, u32)>,
    pending: HashMap<u32, (u64, u32, Instant)>,
    got: BTreeMap<u64, Vec<u8>>,
}

impl Reading {
    /// The bytes `[from, to)` of the file, or to its end.
    pub fn new(handle: Handle, from: u64, to: u64) -> Self {
        Self {
            handle,
            at: from,
            next: from,
            end: to.max(from),
            again: VecDeque::new(),
            pending: HashMap::new(),
            got: BTreeMap::new(),
        }
    }

    /// The bytes it holds or has asked for.
    pub fn held(&self) -> u64 {
        self.next.min(self.end).saturating_sub(self.at)
    }

    /// The requests to send now, with `elsewhere` bytes of the window held by others: empty when
    /// the window is full or everything is asked for.
    pub fn asks<W: Wire>(
        &mut self,
        s: &mut Sftp<W>,
        window: &mut Window,
        elsewhere: u64,
    ) -> Vec<u8> {
        let mut batch = Vec::new();
        while self.pending.len() < REQUESTS {
            let (off, len) = if let Some(r) = self.again.pop_front() {
                if r.0 >= self.end {
                    continue;
                }
                r
            } else if self.next < self.end {
                let n = u64::from(window.piece(s.read_max)).min(self.end - self.next);
                let held = self.held() + elsewhere;
                // One request goes however small the window, unless others hold some of it.
                if held + n > window.bytes && held > 0 {
                    window.full = true;
                    break;
                }
                let r = (self.next, n as u32);
                self.next += n;
                r
            } else {
                break;
            };
            let (id, packet) = s.read_packet(&self.handle, off, len);
            self.pending.insert(id, (off, len, Instant::now()));
            window.sent(len);
            batch.extend_from_slice(&packet);
        }
        batch
    }

    /// Whether it waits for a reply.
    pub fn waits(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Whether it waits for the reply to request `id`.
    pub fn is_pending(&self, id: u32) -> bool {
        self.pending.contains_key(&id)
    }

    /// The bytes it waits for.
    pub fn in_flight(&self) -> u64 {
        self.pending.values().map(|(_, n, _)| u64::from(*n)).sum()
    }

    /// Takes the reply to request `id`; false when it isn't this file's.
    pub fn heard(&mut self, id: u32, reply: Reply, window: &mut Window) -> Result<bool> {
        let Some((off, len, sent)) = self.pending.remove(&id) else {
            return Ok(false);
        };
        window.answered(len, sent.elapsed());
        match reply {
            Reply::Data(data) if data.len() > len as usize => {
                return Err(Error::Protocol("more data than asked for".into()));
            }
            Reply::Data(data) if !data.is_empty() => {
                let n = data.len() as u32;
                if n < len {
                    self.again.push_back((off + u64::from(n), len - n));
                }
                if off < self.end {
                    self.got.insert(off, data);
                }
            }
            Reply::Data(_) | Reply::Status { code: FX_EOF, .. } => {
                self.end = self.end.min(off);
            }
            other => return Err(other.unexpected()),
        }
        Ok(true)
    }

    /// The next bytes, at most `max`: as many as `max` when the file has them, fewer at its end,
    /// and none once it has ended. `None` while they are still on their way.
    pub fn take(&mut self, max: usize) -> Option<Vec<u8>> {
        if self.at >= self.end {
            return Some(Vec::new());
        }
        let whole = (self.end - self.at).min(max as u64);
        let mut have = 0;
        for (off, data) in &self.got {
            if *off != self.at + have || have >= whole {
                break;
            }
            have += data.len() as u64;
        }
        // With no limit, what is there is enough.
        if have == 0 || (max != usize::MAX && have < whole) {
            return None;
        }
        let n = have.min(whole) as usize;
        let mut out = Vec::with_capacity(n);
        while out.len() < n {
            let (off, mut data) = self.got.pop_first()?;
            let keep = n - out.len();
            if data.len() > keep {
                let rest = data.split_off(keep);
                self.got.insert(off + keep as u64, rest);
            }
            out.append(&mut data);
        }
        self.at += n as u64;
        Some(out)
    }

    /// It ends here: the file to close, and the requests whose replies are still to come, for
    /// [`Sftp::forget`].
    pub fn stop(self) -> (Handle, Vec<u32>) {
        (self.handle, self.pending.into_keys().collect())
    }
}

/// A file written from one offset on, in order.
#[derive(Debug)]
pub struct Writing {
    handle: Handle,
    /// Bytes not yet sent, in order, and how much of the first is.
    queue: VecDeque<Vec<u8>>,
    used: usize,
    /// The next byte to send.
    next: u64,
    /// By id: a request's offset, its bytes, and when it went.
    pending: HashMap<u32, (u64, u32, Instant)>,
}

impl Writing {
    pub fn new(handle: Handle, from: u64) -> Self {
        Self {
            handle,
            queue: VecDeque::new(),
            used: 0,
            next: from,
            pending: HashMap::new(),
        }
    }

    /// Queues the file's next bytes: its owner bounds how many.
    pub fn push(&mut self, data: Vec<u8>) {
        if !data.is_empty() {
            self.queue.push_back(data);
        }
    }

    /// The requests to send now: empty when the window is full or nothing is queued.
    pub fn sends<W: Wire>(&mut self, s: &mut Sftp<W>, window: &mut Window) -> Vec<u8> {
        let mut batch = Vec::new();
        while let Some(front) = self.queue.front()
            && self.pending.len() < REQUESTS
        {
            let n = (front.len() - self.used).min(window.piece(s.write_max) as usize);
            if window.in_flight > 0 && window.in_flight + n as u64 > window.bytes {
                window.full = true;
                break;
            }
            let id = s.id();
            let mut p = Packet::request(FXP_WRITE, id);
            p.string(&self.handle.0);
            p.u64(self.next);
            p.string(&front[self.used..self.used + n]);
            batch.extend_from_slice(&p.finish());
            self.pending
                .insert(id, (self.next, n as u32, Instant::now()));
            window.sent(n as u32);
            self.next += n as u64;
            self.used += n;
            if self.used == front.len() {
                self.queue.pop_front();
                self.used = 0;
            }
        }
        batch
    }

    /// Whether it waits for a reply.
    pub fn waits(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Takes the reply to request `id`; false when it isn't this file's, and the error of a write
    /// that failed.
    pub fn heard(&mut self, id: u32, reply: Reply, window: &mut Window) -> Result<bool> {
        let Some((_, len, sent)) = self.pending.remove(&id) else {
            return Ok(false);
        };
        window.answered(len, sent.elapsed());
        reply.ok().map(|()| true)
    }

    /// Every byte below this is written.
    pub fn written(&self) -> u64 {
        self.pending
            .values()
            .map(|(off, _, _)| *off)
            .min()
            .unwrap_or(self.next)
    }

    /// The requests whose replies are still to come, for [`Sftp::forget`].
    pub fn pending(&self) -> Vec<u32> {
        self.pending.keys().copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `rounds` of a window over a link with this round trip, which carries `rate` bytes a
    /// second and always has bytes to carry: what each answer waits.
    fn over(window: &mut Window, rounds: usize, trip: Duration, rate: f64) {
        for _ in 0..rounds {
            let n = window.piece(255 * 1024);
            let mut flying = 0;
            while window.in_flight + u64::from(n) <= window.bytes {
                window.sent(n);
                flying += 1;
            }
            window.full = true;
            let queued = Duration::from_secs_f64(window.in_flight as f64 / rate);
            for _ in 0..flying {
                window.answered(n, trip.max(queued));
            }
        }
    }

    #[test]
    fn a_window_fills_a_distant_link_and_keeps_a_slow_one_s_queue_short() {
        let (trip, mb) = (Duration::from_millis(50), 1024.0 * 1024.0);
        let mut w = Window::default();
        over(&mut w, 30, trip, 1000.0 * mb);
        assert_eq!(w.bytes(), WINDOW_MAX);
        // The link gets slow: what is queued on it is soon no more than QUEUE's worth.
        over(&mut w, 30, trip, 4.0 * mb);
        let waits = w.bytes() as f64 / (4.0 * mb);
        assert!(waits < (trip + QUEUE).as_secs_f64() * 1.05, "{waits}");
        // Never less than two requests, however slow.
        over(&mut w, 60, trip, 0.01 * mb);
        assert_eq!(w.bytes(), WINDOW_MIN);
        // And back.
        over(&mut w, 30, trip, 1000.0 * mb);
        assert_eq!(w.bytes(), WINDOW_MAX);
    }

    /// A server that answers each request as `answer` says: the request's type and id in, packets
    /// out.
    struct Scripted<F> {
        answer: F,
        out: VecDeque<Vec<u8>>,
    }

    impl<F: FnMut(u8, u32) -> Vec<Vec<u8>>> Wire for Scripted<F> {
        async fn send(&mut self, mut data: &[u8]) -> io::Result<()> {
            while !data.is_empty() {
                let len = u32::from_be_bytes(data[..4].try_into().unwrap()) as usize;
                let id = u32::from_be_bytes(data[5..9].try_into().unwrap());
                self.out.extend((self.answer)(data[4], id));
                data = &data[4 + len..];
            }
            Ok(())
        }

        async fn recv(&mut self, buf: &mut Vec<u8>) -> io::Result<bool> {
            let Some(packet) = self.out.pop_front() else {
                return Ok(false);
            };
            buf.extend_from_slice(&packet);
            Ok(true)
        }
    }

    async fn scripted<F: FnMut(u8, u32) -> Vec<Vec<u8>>>(mut answer: F) -> Sftp<impl Wire> {
        let answer = move |kind, id| match kind {
            FXP_INIT => vec![Packet::request(FXP_VERSION, 3).finish()],
            _ => answer(kind, id),
        };
        let out = VecDeque::new();
        Sftp::init(Scripted { answer, out }).await.unwrap()
    }

    /// A NAME reply to `id` with these names.
    fn name_reply(id: u32, names: &[&[u8]]) -> Vec<u8> {
        let mut p = Packet::request(FXP_NAME, id);
        p.u32(names.len() as u32);
        for name in names {
            p.string(name);
            p.string(b"");
            Attrs::default().encode(&mut p);
        }
        p.finish()
    }

    #[tokio::test]
    async fn a_status_s_words_are_one_short_line_with_nothing_hidden() {
        let long = "é".repeat(5000);
        for (sent, want) in [
            ("  locked:\r\n\tunlock it \0", "locked: unlock it"),
            ("a\u{202e}b\u{200b}c\u{1b}[31m", "abc [31m"),
            (" \n ", ""),
            (long.as_str(), &long[..2 * MAX_WORDS]),
        ] {
            let mut s = scripted(|_, id| {
                let mut p = Packet::request(FXP_STATUS, id);
                p.u32(FX_FAILURE);
                p.string(sent.as_bytes());
                p.string(b"");
                vec![p.finish()]
            })
            .await;
            let Err(Error::Status { code, message }) = s.stat(b"/x").await else {
                panic!("not a status");
            };
            assert_eq!((code, message.as_str()), (FX_FAILURE, want));
        }
    }

    /// A reply nobody asked for ends the session: it is never kept, however many come.
    #[tokio::test]
    async fn a_reply_to_no_request_breaks_the_session() {
        let mut s = scripted(|_, id| {
            let mut p = Packet::request(FXP_DATA, id + 1000);
            p.string(&[0; 1024]);
            vec![p.finish(); 64]
        })
        .await;
        let refused = s.stat(b"/").await.unwrap_err();
        assert!(matches!(refused, Error::Protocol(_)), "{refused}");
        assert!(s.broken && s.early.is_empty());
        // The same of a second reply to one request, which is done with.
        let mut s = scripted(|_, id| vec![name_reply(id, &[b"/home"]); 2]).await;
        assert_eq!(s.realpath(b".").await.unwrap(), b"/home");
        assert!(matches!(s.realpath(b".").await, Err(Error::Protocol(_))));
    }

    /// A folder whose server never says it ends is ended for it.
    #[tokio::test]
    async fn a_folder_without_an_end_is_ended() {
        for (names, cut) in [(&[][..], false), (&[&b"."[..]][..], true)] {
            let mut s = scripted(|kind, id| match kind {
                FXP_OPENDIR => {
                    let mut p = Packet::request(FXP_HANDLE, id);
                    p.string(b"h");
                    vec![p.finish()]
                }
                _ => vec![name_reply(id, names)],
            })
            .await;
            let h = s.open_folder(b"/").await.unwrap();
            let (found, was_cut) = s.read_folder(&h, 100).await.unwrap();
            assert!(found.is_empty());
            assert_eq!(was_cut, cut);
        }
    }
}
