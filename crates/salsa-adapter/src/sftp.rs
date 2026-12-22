//! An SFTP version 3 client (draft-ietf-secsh-filexfer-02), as OpenSSH's `sftp-server` speaks it,
//! with the extensions `posix-rename@openssh.com`, `fsync@openssh.com` and
//! `limits@openssh.com`.
//!
//! - **Transport:** any byte stream ([`Wire`]): an SSH channel's `sftp` subsystem, or a local
//!   `sftp-server`'s stdin and stdout in tests.
//! - **Pipelining:** [`Sftp::read_range`] and [`Sftp::write_all`] keep up to [`AHEAD`] requests in
//!   flight. A `READ` may return fewer bytes than asked for, so the rest is asked for again, and
//!   reading stops at the `EOF` status.
//! - **Sizes:** each read and write stays within the server's `limits@openssh.com`, when it offers
//!   them, and within 32 KiB otherwise.
//! - Paths are bytes, as SFTP sends them.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// The protocol version spoken.
pub const VERSION: u32 = 3;
/// Requests kept in flight by a pipelined read or write.
pub const AHEAD: usize = 16;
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
const FXP_REMOVE: u8 = 13;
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

/// A reply, after its id.
enum Reply {
    Status { code: u32, message: String },
    Handle(Vec<u8>),
    Data(Vec<u8>),
    Name(Vec<Vec<u8>>),
    Attrs(Attrs),
    Extended(Vec<u8>),
}

impl Reply {
    fn parse(kind: u8, r: &mut Reader<'_>) -> Result<Self> {
        Ok(match kind {
            FXP_STATUS => {
                let code = r.u32()?;
                // Some servers omit the message and language.
                let message = r
                    .string()
                    .map(|m| String::from_utf8_lossy(m).into_owned())
                    .unwrap_or_default();
                Self::Status { code, message }
            }
            FXP_HANDLE => Self::Handle(r.string()?.to_vec()),
            FXP_DATA => Self::Data(r.string()?.to_vec()),
            FXP_NAME => {
                let n = r.u32()?;
                let mut names = Vec::new();
                for _ in 0..n {
                    names.push(r.string()?.to_vec());
                    r.string()?; // the long name
                    Attrs::decode(r)?;
                }
                Self::Name(names)
            }
            FXP_ATTRS => Self::Attrs(Attrs::decode(r)?),
            FXP_EXTENDED_REPLY => Self::Extended(r.0.to_vec()),
            other => return Err(Error::Protocol(format!("a reply of type {other}"))),
        })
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
    extensions: Vec<String>,
    read_max: u32,
    write_max: u32,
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
            extensions: Vec::new(),
            read_max: DEFAULT_IO,
            write_max: DEFAULT_IO,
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
        id
    }

    async fn send(&mut self, packet: Vec<u8>) -> Result<()> {
        self.wire
            .send(&packet)
            .await
            .map_err(|e| Error::Closed(e.to_string()))
    }

    /// The next packet: its type and its payload.
    async fn packet(&mut self) -> Result<(u8, Vec<u8>)> {
        loop {
            let have = &self.buf[self.at..];
            if have.len() >= 4 {
                let len = u32::from_be_bytes([have[0], have[1], have[2], have[3]]) as usize;
                if len == 0 || len > MAX_PACKET {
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
            match self.wire.recv(&mut self.buf).await {
                Ok(true) => {}
                Ok(false) => return Err(Error::Closed("end of stream".into())),
                Err(e) => return Err(Error::Closed(e.to_string())),
            }
        }
    }

    /// The next reply and its id.
    async fn reply(&mut self) -> Result<(u32, Reply)> {
        let (kind, payload) = self.packet().await?;
        let mut r = Reader(&payload);
        let id = r.u32()?;
        Ok((id, Reply::parse(kind, &mut r)?))
    }

    /// Sends one request and waits for its reply.
    async fn call(&mut self, id: u32, packet: Vec<u8>) -> Result<Reply> {
        self.send(packet).await?;
        let (got, reply) = self.reply().await?;
        if got != id {
            return Err(Error::Protocol(format!(
                "a reply to request {got}, not {id}"
            )));
        }
        Ok(reply)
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
        match self.path_call(FXP_REALPATH, path).await? {
            Reply::Name(mut names) if names.len() == 1 => Ok(names.remove(0)),
            Reply::Name(_) => Err(Error::Protocol("REALPATH with other than one name".into())),
            other => Err(other.unexpected()),
        }
    }

    /// `OPEN` with `FXF_*` flags, and attributes for a new file.
    pub async fn open(&mut self, path: &[u8], flags: u32, attrs: &Attrs) -> Result<Handle> {
        let id = self.id();
        let mut p = Packet::request(FXP_OPEN, id);
        p.string(path);
        p.u32(flags);
        attrs.encode(&mut p);
        match self.call(id, p.finish()).await? {
            Reply::Handle(h) => Ok(Handle(h)),
            other => Err(other.unexpected()),
        }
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

    /// Reads the bytes `[from, to)`, or up to the end of the file, with up to [`AHEAD`] reads in
    /// flight. Fewer bytes come back only when the file ends first. `to` may be far past the end
    /// (`u64::MAX` reads to end-of-file): requests are made as they are sent, never planned ahead.
    pub async fn read_range(&mut self, h: &Handle, from: u64, to: u64) -> Result<Vec<u8>> {
        let chunk = u64::from(self.read_max);
        // The rest of short reads, asked for again before anything new.
        let mut retry: VecDeque<(u64, u32)> = VecDeque::new();
        // The next offset not yet asked for.
        let mut next = from;
        let mut pending: HashMap<u32, (u64, u32)> = HashMap::new();
        let mut got: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
        let mut eof: Option<u64> = None;
        loop {
            let mut batch = Vec::new();
            while pending.len() < AHEAD {
                let (off, len) = if let Some(r) = retry.pop_front() {
                    r
                } else if next < to && eof.is_none() {
                    let n = chunk.min(to - next);
                    let r = (next, n as u32);
                    next += n;
                    r
                } else {
                    break;
                };
                if eof.is_some_and(|e| off >= e) {
                    continue;
                }
                let (id, packet) = self.read_packet(h, off, len);
                pending.insert(id, (off, len));
                batch.extend_from_slice(&packet);
            }
            if !batch.is_empty() {
                self.send(batch).await?;
            }
            if pending.is_empty() {
                break;
            }
            let (id, reply) = self.reply().await?;
            let Some((off, len)) = pending.remove(&id) else {
                return Err(Error::Protocol(format!(
                    "a reply to request {id}, which isn't pending"
                )));
            };
            match reply {
                Reply::Data(data) if !data.is_empty() && data.len() <= len as usize => {
                    let n = data.len() as u32;
                    if n < len {
                        // A short read: ask for the rest next.
                        retry.push_back((off + u64::from(n), len - n));
                    }
                    got.insert(off, data);
                }
                Reply::Data(data) if data.is_empty() => {
                    eof = Some(eof.map_or(off, |e| e.min(off)));
                }
                Reply::Data(_) => return Err(Error::Protocol("more data than asked for".into())),
                Reply::Status { code: FX_EOF, .. } => {
                    eof = Some(eof.map_or(off, |e| e.min(off)));
                }
                other => return Err(other.unexpected()),
            }
        }
        let end = eof.map_or(to, |e| e.min(to));
        let mut out = Vec::with_capacity(got.values().map(Vec::len).sum());
        for (off, data) in got {
            if off >= end {
                break;
            }
            let have = from + out.len() as u64;
            if off != have {
                return Err(Error::Protocol(format!(
                    "a gap in the file's data at offset {have}"
                )));
            }
            let keep = data.len().min((end - off) as usize);
            out.extend_from_slice(&data[..keep]);
        }
        if (out.len() as u64) < end - from {
            return Err(Error::Protocol(format!(
                "a gap in the file's data at offset {}",
                from + out.len() as u64
            )));
        }
        Ok(out)
    }

    /// Writes `data` at `offset`, with up to [`AHEAD`] writes in flight.
    pub async fn write_all(&mut self, h: &Handle, offset: u64, data: &[u8]) -> Result<()> {
        let chunk = self.write_max as usize;
        let mut pieces = data.chunks(chunk).enumerate();
        let mut pending = 0usize;
        let mut first_error = None;
        loop {
            let mut batch = Vec::new();
            while pending < AHEAD && first_error.is_none() {
                let Some((i, piece)) = pieces.next() else {
                    break;
                };
                let id = self.id();
                let mut p = Packet::request(FXP_WRITE, id);
                p.string(&h.0);
                p.u64(offset + (i * chunk) as u64);
                p.string(piece);
                batch.extend_from_slice(&p.finish());
                pending += 1;
            }
            if !batch.is_empty() {
                self.send(batch).await?;
            }
            if pending == 0 {
                break;
            }
            let (_, reply) = self.reply().await?;
            pending -= 1;
            if let Err(e) = reply.ok() {
                first_error.get_or_insert(e);
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}
