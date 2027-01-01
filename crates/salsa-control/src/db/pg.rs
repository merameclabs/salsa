//! A Postgres connection, as the seam needs one: synchronous, as SQLite's is (a call blocks its
//! thread and may come from any, an async worker's too, with no runtime of its own), over TCP or
//! a Unix socket, speaking the wire protocol through `postgres-protocol`. No libpq.
//!
//! **One writer at a time, as on SQLite.** Whatever the store's modules do in a transaction was
//! written for a store that lets one writer in (`BEGIN IMMEDIATE`): the audit chain's append
//! reads the head and writes the next entry, a code that is good once is read and then marked.
//! Several nodes write to one Postgres at once, so every write here takes the store's writer
//! lock first, a transaction-scoped advisory lock: an immediate transaction as it begins, a
//! deferred one at its first write, and a write outside any transaction in a transaction of its
//! own (sent with the lock and the commit in one round trip). A read takes none. A write its rows'
//! own locks make safe takes none either, by its caller's say: one statement written
//! [`Client::execute_unlocked`], and those of an unlocked transaction
//! ([`TransactionBehavior::Unlocked`], at `READ COMMITTED`).
//!
//! **A statement that fails leaves its transaction usable, as on SQLite.** Postgres aborts the
//! whole transaction; each statement inside one runs in a savepoint, rolled back alone when it
//! fails.
//!
//! **A deferred transaction reads one snapshot** (`REPEATABLE READ`), as SQLite's does; a write
//! in it over a row changed since fails busy, as SQLite's does.
//!
//! Waiting for the writer lock is bounded by `lock_timeout`, the store's busy timeout, and ends
//! as a busy error.
//!
//! **A connection that fails is lost for good** ([`Client::is_lost`]): an I/O error, an answer out
//! of step, or a server that sends nothing for [`READ_TIMEOUT`] (a network that drops packets
//! rather than refusing them). Its caller drops it and opens a new one, so that a node carries on
//! by itself once Postgres is back. A connection the server closed while it
//! sat idle (a restart) is lost too, found before anything is sent on it.
//!
//! **TLS, verified or not at all.** Given `[store] ca_file` ([`Ca`]), the client asks for TLS
//! (`SSLRequest`), refuses a server that won't, and verifies the server's certificate against
//! that CA and the URL's host name (rustls). Its SCRAM login is then bound to the channel
//! (`SCRAM-SHA-256-PLUS`, `tls-server-end-point`) when the server offers it. A URL's `sslmode`
//! of `require` or `verify-full` asks for `ca_file`: there is no TLS here that trusts any
//! certificate.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use bytes::BytesMut;
use fallible_iterator::FallibleIterator;
use postgres_protocol::authentication::sasl::{
    ChannelBinding, SCRAM_SHA_256, SCRAM_SHA_256_PLUS, ScramSha256,
};
use postgres_protocol::message::backend::{ErrorFields, Message};
use postgres_protocol::message::frontend;

use super::translate::translate;
use super::types::{Value, ValueRef};
use super::{Error, ErrorKind, Result, TransactionBehavior};

/// How long connecting may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest the server may send nothing while an answer is due, or take a write: past it the
/// call fails and the connection is lost. Never less than twice the busy timeout, so that a wait
/// for the writer lock ends as busy first.
pub(super) const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// The prepared statements a connection keeps: the least recently used goes first.
const STATEMENTS: usize = 256;
/// The first key of the writer lock (`SALS`); the second is the schema's.
const LOCK_CLASS: i32 = 0x5341_4c53;
/// The savepoint each statement inside a transaction runs in.
const SAVEPOINT: &str = "salsa_statement";
/// Before and after a statement planned for its values ([`Client::query_for_values`]).
const CUSTOM_PLAN: &str = "SET plan_cache_mode = force_custom_plan";
const CACHED_PLAN: &str = "RESET plan_cache_mode";

/// Where a store on Postgres is. Its `Debug` leaves the password out.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Config {
    pub host: Host,
    pub user: String,
    pub password: Option<String>,
    pub database: String,
    /// The schema the store's tables are in: the database's default (`public`) when `None`.
    pub schema: Option<String>,
    pub read_only: bool,
    /// How long a write waits for the writer lock.
    pub busy_timeout: Duration,
    /// How long the server may send nothing while an answer is due ([`READ_TIMEOUT`]).
    pub read_timeout: Duration,
    /// What the URL's `sslmode` asks for.
    pub sslmode: SslMode,
    /// `[store] ca_file`'s CAs: given, the connection is TLS, verified against them.
    pub ca: Option<Ca>,
}

/// The URL's `sslmode`, as libpq names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SslMode {
    /// None given: TLS when `[store] ca_file` is.
    Unset,
    Disable,
    Allow,
    Prefer,
    Require,
    VerifyCa,
    VerifyFull,
}

impl SslMode {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "disable" => Self::Disable,
            "allow" => Self::Allow,
            "prefer" => Self::Prefer,
            "require" => Self::Require,
            "verify-ca" => Self::VerifyCa,
            "verify-full" => Self::VerifyFull,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Unset => "",
            Self::Disable => "disable",
            Self::Allow => "allow",
            Self::Prefer => "prefer",
            Self::Require => "require",
            Self::VerifyCa => "verify-ca",
            Self::VerifyFull => "verify-full",
        }
    }
}

/// `[store] ca_file`: the CAs whose certificate a store over TLS must show, read once (before a
/// process's sandbox), with the TLS client's settings made from them.
#[derive(Clone)]
pub struct Ca {
    file: PathBuf,
    certs: Vec<rustls::pki_types::CertificateDer<'static>>,
    tls: Arc<rustls::ClientConfig>,
}

impl PartialEq for Ca {
    fn eq(&self, other: &Self) -> bool {
        self.file == other.file && self.certs == other.certs
    }
}

impl Eq for Ca {}

impl std::fmt::Debug for Ca {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Ca").field(&self.file).finish()
    }
}

impl Ca {
    /// Reads `file`, one or more PEM certificates. The error starts `[store] ca_file FILE`.
    pub fn read(file: &Path) -> std::result::Result<Self, String> {
        let certs = crate::oidc::read_roots(file, "[store] ca_file")?;
        let mut roots = rustls::RootCertStore::empty();
        for cert in &certs {
            roots
                .add(cert.clone())
                .map_err(|e| format!("[store] ca_file {}: {e}", file.display()))?;
        }
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS for the store: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
        Ok(Self {
            file: file.to_path_buf(),
            certs,
            tls: Arc::new(tls),
        })
    }

    /// The file it was read from.
    pub fn file(&self) -> &Path {
        &self.file
    }
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("host", &self.host)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "…"))
            .field("database", &self.database)
            .field("schema", &self.schema)
            .field("read_only", &self.read_only)
            .field("busy_timeout", &self.busy_timeout)
            .field("read_timeout", &self.read_timeout)
            .field("sslmode", &self.sslmode)
            .field("ca", &self.ca)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Host {
    Tcp(String, u16),
    /// The directory of the server's socket, and its port (the socket's name).
    Unix(PathBuf, u16),
}

impl Config {
    /// `postgres://USER[:PASSWORD]@HOST[:PORT]/DATABASE`, as libpq reads one: a host that starts
    /// with `/` (written `%2F`) is the directory of a Unix socket, and `?host=` and `?port=`
    /// say the same. `sslmode` is read; whether it goes with `[store] ca_file` is [`Self::tls`]'s.
    pub fn parse(url: &str) -> std::result::Result<Self, String> {
        let rest = url
            .strip_prefix("postgres://")
            .or_else(|| url.strip_prefix("postgresql://"))
            .ok_or("the store's URL must start postgres://")?;
        let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (userinfo, hostport) = match authority.rsplit_once('@') {
            Some((u, h)) => (Some(u), h),
            None => (None, authority),
        };
        let (user, password) = match userinfo {
            Some(u) => match u.split_once(':') {
                Some((user, password)) => {
                    (decode(user, "user")?, Some(decode(password, "password")?))
                }
                None => (decode(u, "user")?, None),
            },
            None => (String::new(), None),
        };
        if user.is_empty() {
            return Err("the store's URL names no user (postgres://USER@HOST/DATABASE)".into());
        }
        let (mut host, mut port) = if let Some(v6) = hostport.strip_prefix('[') {
            let (host, after) = v6
                .split_once(']')
                .ok_or("the store's URL has an unclosed [")?;
            (host.to_owned(), after.strip_prefix(':').map(str::to_owned))
        } else {
            match hostport.rsplit_once(':') {
                Some((h, p)) => (decode(h, "host")?, Some(p.to_owned())),
                None => (decode(hostport, "host")?, None),
            }
        };
        let mut schema = None;
        let mut sslmode = SslMode::Unset;
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let value = decode(value, key)?;
            match key {
                "host" => host = value,
                "port" => port = Some(value),
                "schema" => schema = Some(value),
                "sslmode" => {
                    sslmode = SslMode::parse(&value).ok_or_else(|| {
                        format!("the store's URL has sslmode={value}, which Postgres doesn't know")
                    })?;
                }
                "sslrootcert" => {
                    return Err(
                        "the store's URL names its CA (sslrootcert): give it as [store] ca_file"
                            .into(),
                    );
                }
                other => {
                    return Err(format!(
                        "the store's URL has a parameter this salsa doesn't know: {other}"
                    ));
                }
            }
        }
        if host.is_empty() {
            return Err("the store's URL names no host".into());
        }
        let port: u16 = match port {
            Some(p) => p
                .parse()
                .map_err(|_| format!("the store's URL has a bad port: {p}"))?,
            None => 5432,
        };
        let database = decode(path, "database")?;
        if let Some(schema) = &schema
            && !is_identifier(schema)
        {
            return Err(format!("the store's URL has a bad schema: {schema}"));
        }
        Ok(Self {
            host: if host.starts_with('/') {
                Host::Unix(PathBuf::from(host), port)
            } else {
                Host::Tcp(host, port)
            },
            database: if database.is_empty() {
                user.clone()
            } else {
                database
            },
            user,
            password,
            schema,
            read_only: false,
            busy_timeout: Duration::from_millis(5000),
            read_timeout: READ_TIMEOUT,
            sslmode,
            ca: None,
        })
    }

    /// The CA a connection verifies the server's certificate against, when it is TLS: `[store]
    /// ca_file`'s. Refused: an `sslmode` that asks for TLS with no `ca_file` (this client trusts
    /// no certificate it can't verify), one that would let a server that refuses TLS in when
    /// `ca_file` asks for it, `verify-ca` (which skips the host name), and TLS to a Unix socket,
    /// where Postgres speaks none.
    pub fn tls(&self) -> std::result::Result<Option<&Ca>, String> {
        let mode = self.sslmode.name();
        let tls = match (self.sslmode, &self.ca) {
            (SslMode::VerifyCa, _) => {
                return Err(
                    "the store's URL has sslmode=verify-ca, which checks the CA and not \
                     the host name: this salsa checks both, sslmode=verify-full"
                        .into(),
                );
            }
            (SslMode::Unset | SslMode::Require | SslMode::VerifyFull, Some(ca)) => Some(ca),
            (SslMode::Disable | SslMode::Allow | SslMode::Prefer, Some(_)) => {
                return Err(format!(
                    "[store] ca_file asks for TLS, and the store's URL has sslmode={mode}, which \
                     would let a server that refuses TLS in: leave sslmode out, or make it \
                     verify-full"
                ));
            }
            (SslMode::Require | SslMode::VerifyFull, None) => {
                return Err(format!(
                    "the store's URL has sslmode={mode}, which needs [store] ca_file: the CA \
                     that signed the server's certificate, which this salsa verifies with the \
                     URL's host name"
                ));
            }
            (_, None) => None,
        };
        if tls.is_some()
            && let Host::Unix(dir, _) = &self.host
        {
            return Err(format!(
                "the store's URL names a Unix socket ({}), where Postgres speaks no TLS: name \
                 the server's host for TLS, or leave ca_file out",
                dir.display()
            ));
        }
        Ok(tls)
    }

    /// The store, as an error names it: the URL's parts, without the password.
    pub fn label(&self) -> String {
        let host = match &self.host {
            Host::Tcp(h, p) => format!("{h}:{p}"),
            Host::Unix(dir, _) => dir.display().to_string(),
        };
        let schema = self
            .schema
            .as_ref()
            .map_or(String::new(), |s| format!(" (schema {s})"));
        format!("postgres://{}@{host}/{}{schema}", self.user, self.database)
    }
}

/// A lowercase identifier that needs no quotes.
pub(super) fn is_identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 63
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && !s.as_bytes()[0].is_ascii_digit()
}

/// `s`, the URL's `part`, with its `%XX` escapes read. An error names the part and never its
/// text: the part may be the password.
fn decode(s: &str, part: &str) -> std::result::Result<String, String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .ok_or_else(|| format!("the store's URL has a bad escape in its {part}"))?;
            out.push(hex);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| format!("the store's URL isn't UTF-8 in its {part}"))
}

enum Stream {
    Tcp(std::net::TcpStream),
    Unix(std::os::unix::net::UnixStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, std::net::TcpStream>>),
}

impl Stream {
    /// How long a read or a write may wait.
    fn set_timeout(&self, timeout: Duration) -> std::io::Result<()> {
        match self {
            Self::Tcp(s) => {
                s.set_read_timeout(Some(timeout))?;
                s.set_write_timeout(Some(timeout))
            }
            Self::Unix(s) => {
                s.set_read_timeout(Some(timeout))?;
                s.set_write_timeout(Some(timeout))
            }
            Self::Tls(s) => {
                s.sock.set_read_timeout(Some(timeout))?;
                s.sock.set_write_timeout(Some(timeout))
            }
        }
    }

    /// Whether the server has closed the stream or sent something unasked, which an idle
    /// connection never gets but for its end (a `FATAL` as the server shuts down, then EOF).
    /// It doesn't wait. What it reads is dropped: such a stream isn't used again.
    fn closed_or_spoken(&mut self) -> bool {
        let mut byte = [0u8; 1];
        // The read, then blocking again for the calls to come (a stream that won't is lost).
        let (read, blocking) = match self {
            Self::Tcp(s) => (
                s.set_nonblocking(true).and_then(|()| s.read(&mut byte)),
                s.set_nonblocking(false),
            ),
            Self::Unix(s) => (
                s.set_nonblocking(true).and_then(|()| s.read(&mut byte)),
                s.set_nonblocking(false),
            ),
            // Through TLS: what the server sent is decrypted first, so a `FATAL` reads as a byte
            // and a close as EOF; a TLS record that holds no data (a session ticket) is taken in
            // and the read goes on to `WouldBlock`.
            Self::Tls(s) => (
                s.sock
                    .set_nonblocking(true)
                    .and_then(|()| s.read(&mut byte)),
                s.sock.set_nonblocking(false),
            ),
        };
        !matches!(read, Err(e) if e.kind() == std::io::ErrorKind::WouldBlock) || blocking.is_err()
    }

    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Tcp(s) => s.read(buf),
            Self::Unix(s) => s.read(buf),
            Self::Tls(s) => s.read(buf),
        }
    }

    fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
        match self {
            Self::Tcp(s) => s.write_all(buf),
            Self::Unix(s) => s.write_all(buf),
            Self::Tls(s) => {
                s.write_all(buf)?;
                s.flush()
            }
        }
    }
}

/// Asks the server at `host:port` for TLS on `tcp`, and makes the handshake, verifying its
/// certificate against `ca` and `host`. A server that answers neither in [`CONNECT_TIMEOUT`]
/// is refused as one that isn't there.
fn start_tls(
    mut tcp: std::net::TcpStream,
    host: &str,
    port: u16,
    ca: &Ca,
) -> Result<rustls::StreamOwned<rustls::ClientConnection, std::net::TcpStream>> {
    let at = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let failed = |why: String| Error::Connection(format!("TLS to Postgres at {at}: {why}"));
    tcp.set_read_timeout(Some(CONNECT_TIMEOUT)).map_err(io)?;
    tcp.set_write_timeout(Some(CONNECT_TIMEOUT)).map_err(io)?;
    let mut request = BytesMut::new();
    frontend::ssl_request(&mut request);
    tcp.write_all(&request).map_err(io)?;
    // One byte, read alone: what the server sends after it is the handshake's, never a message
    // of the protocol that a man in the middle slipped in before it (CVE-2021-23222).
    let mut answer = [0u8; 1];
    tcp.read_exact(&mut answer)
        .map_err(|e| failed(format!("it didn't answer the request for TLS ({e})")))?;
    match answer[0] {
        b'S' => {}
        b'N' => {
            return Err(failed(
                "it doesn't speak TLS (it refused the request for it), and [store] ca_file asks \
                 for TLS: turn ssl on in its postgresql.conf"
                    .into(),
            ));
        }
        _ => {
            return Err(failed(
                "it answered the request for TLS with what isn't Postgres's answer".into(),
            ));
        }
    }
    let name = rustls::pki_types::ServerName::try_from(host.to_owned())
        .map_err(|_| failed(format!("{host} isn't a host name TLS can verify")))?;
    let mut conn =
        rustls::ClientConnection::new(ca.tls.clone(), name).map_err(|e| failed(e.to_string()))?;
    while conn.is_handshaking() {
        conn.complete_io(&mut tcp)
            .map_err(|e| failed(tls_refusal(&e, host, ca)))?;
    }
    tcp.set_read_timeout(None).map_err(io)?;
    tcp.set_write_timeout(None).map_err(io)?;
    Ok(rustls::StreamOwned::new(conn, tcp))
}

/// Why a handshake failed, as a person would say it: a certificate the CA didn't sign, or one
/// for another host name.
fn tls_refusal(e: &std::io::Error, host: &str, ca: &Ca) -> String {
    use rustls::CertificateError as C;
    let ca_file = ca.file.display();
    match e
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
    {
        Some(rustls::Error::InvalidCertificate(why)) => match why {
            C::UnknownIssuer | C::BadSignature => {
                format!("its certificate isn't signed by a CA of [store] ca_file ({ca_file})")
            }
            C::NotValidForName => format!("its certificate is for another host name, not {host}"),
            C::NotValidForNameContext { presented, .. } => format!(
                "its certificate is for another host name ({}), not {host}",
                presented
                    .iter()
                    .map(|name| bare_name(name))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            C::Expired | C::ExpiredContext { .. } => "its certificate has expired".into(),
            C::NotValidYet | C::NotValidYetContext { .. } => {
                "its certificate isn't valid yet".into()
            }
            other => format!("its certificate is refused: {other:?}"),
        },
        Some(other) => other.to_string(),
        None => e.to_string(),
    }
}

/// A name a certificate presents, as rustls writes it (`DnsName("db.example")`,
/// `IpAddress(10.0.0.5)`), without its kind.
fn bare_name(name: &str) -> &str {
    name.split_once('(')
        .and_then(|(_, rest)| rest.strip_suffix(')'))
        .map_or(name, |inner| inner.trim_matches('"'))
}

/// The certificate's hash for `tls-server-end-point` (RFC 5929, 4.1): by the hash of its
/// signature's algorithm, and SHA-256 for MD5 and SHA-1. `None` for an algorithm with no hash of
/// its own (Ed25519), which the binding doesn't define.
fn end_point_hash(cert: &[u8]) -> Option<Vec<u8>> {
    use sha2::Digest;
    let (_, parsed) = x509_parser::parse_x509_certificate(cert).ok()?;
    let oid = parsed.signature_algorithm.algorithm.to_id_string();
    Some(match oid.as_str() {
        // sha384WithRSAEncryption, ecdsa-with-SHA384.
        "1.2.840.113549.1.1.12" | "1.2.840.10045.4.3.3" => sha2::Sha384::digest(cert).to_vec(),
        // sha512WithRSAEncryption, ecdsa-with-SHA512.
        "1.2.840.113549.1.1.13" | "1.2.840.10045.4.3.4" => sha2::Sha512::digest(cert).to_vec(),
        // Ed25519, Ed448.
        "1.3.101.112" | "1.3.101.113" => return None,
        // RSA-PSS names its hash in its parameters: SHA-256 is what servers' certificates use.
        _ => sha2::Sha256::digest(cert).to_vec(),
    })
}

/// Where the connection stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tx {
    /// Outside a transaction: each statement is its own.
    None,
    /// In a deferred transaction, which takes the writer lock at its first write.
    Deferred { locked: bool },
    /// In an immediate transaction, which holds the writer lock.
    Immediate,
    /// In an unlocked transaction, whose writes take no writer lock.
    Unlocked,
}

/// A statement the server has parsed.
struct Prepared {
    name: String,
    /// The type of each parameter, as the server inferred it.
    params: Vec<u32>,
    /// Whether the statement skips each parameter's number: its value isn't sent.
    skipped: Vec<bool>,
    /// The type of each column of its rows.
    columns: Vec<u32>,
    write: bool,
}

pub(super) struct Client {
    stream: Stream,
    inbox: BytesMut,
    outbox: BytesMut,
    /// By the statement as the module wrote it, with when it was last used.
    statements: HashMap<String, (Arc<Prepared>, u64)>,
    named: u64,
    clock: u64,
    tx: Tx,
    /// The transaction is whole ([`Client::make_whole`]): its statements run without a savepoint.
    whole: bool,
    lock: String,
    /// The server certificate's hash for a SCRAM login bound to the TLS channel: `Some` on TLS.
    binding: Option<Vec<u8>>,
    /// Whether the login was bound to the channel (`SCRAM-SHA-256-PLUS`).
    bound: bool,
    /// Set when the connection can't be used again: an I/O error, an answer out of step, or
    /// none in time.
    broken: bool,
    /// How long the server may send nothing while an answer is due.
    read_timeout: Duration,
}

/// What a round of messages up to `ReadyForQuery` gave.
#[derive(Default)]
struct Round {
    error: Option<Error>,
    rows: Vec<Vec<Value>>,
    changed: usize,
    /// The last command's tag (`COMMIT`, `INSERT 0 1`).
    tag: String,
    params: Vec<u32>,
    columns: Vec<u32>,
}

// Postgres's type ids.
const BOOL: u32 = 16;
const BYTEA: u32 = 17;
const CHAR: u32 = 18;
const NAME: u32 = 19;
const INT8: u32 = 20;
const INT2: u32 = 21;
const INT4: u32 = 23;
const TEXT: u32 = 25;
const OID: u32 = 26;
const FLOAT4: u32 = 700;
const FLOAT8: u32 = 701;
const UNKNOWN: u32 = 705;
const BPCHAR: u32 = 1042;
const VARCHAR: u32 = 1043;
const NUMERIC: u32 = 1700;

/// Whether a column of type `oid` is asked for in binary; the rest come as text.
fn binary(oid: u32) -> bool {
    matches!(
        oid,
        BOOL | BYTEA
            | CHAR
            | NAME
            | INT8
            | INT2
            | INT4
            | TEXT
            | OID
            | FLOAT4
            | FLOAT8
            | BPCHAR
            | VARCHAR
    )
}

fn io(e: std::io::Error) -> Error {
    Error::Connection(format!("the connection to Postgres failed: {e}"))
}

/// Whether a read or a write that failed ran out of time.
fn timed_out(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    )
}

impl Client {
    pub fn connect(config: &Config) -> Result<Self> {
        let ca = config.tls().map_err(Error::Connection)?;
        let mut binding = None;
        let stream = match &config.host {
            Host::Unix(dir, port) => {
                let path = dir.join(format!(".s.PGSQL.{port}"));
                Stream::Unix(std::os::unix::net::UnixStream::connect(&path).map_err(|e| {
                    Error::Connection(format!("connecting to {}: {e}", path.display()))
                })?)
            }
            Host::Tcp(host, port) => {
                use std::net::ToSocketAddrs;
                let unreachable = |e: std::io::Error| {
                    Error::Connection(format!("connecting to {host}:{port}: {e}"))
                };
                let mut last = None;
                let mut stream = None;
                for addr in (host.as_str(), *port)
                    .to_socket_addrs()
                    .map_err(unreachable)?
                {
                    match std::net::TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
                        Ok(s) => {
                            stream = Some(s);
                            break;
                        }
                        Err(e) => last = Some(e),
                    }
                }
                let stream = stream.ok_or_else(|| {
                    unreachable(last.unwrap_or_else(|| std::io::Error::other("no address")))
                })?;
                stream.set_nodelay(true).map_err(io)?;
                match ca {
                    None => Stream::Tcp(stream),
                    Some(ca) => {
                        let tls = start_tls(stream, host, *port, ca)?;
                        binding = tls
                            .conn
                            .peer_certificates()
                            .and_then(|certs| certs.first())
                            .and_then(|cert| end_point_hash(cert));
                        Stream::Tls(Box::new(tls))
                    }
                }
            }
        };
        let read_timeout = config
            .read_timeout
            .max(config.busy_timeout.saturating_mul(2));
        stream.set_timeout(read_timeout).map_err(io)?;
        let mut client = Self {
            stream,
            inbox: BytesMut::with_capacity(8192),
            outbox: BytesMut::with_capacity(1024),
            statements: HashMap::new(),
            named: 0,
            clock: 0,
            tx: Tx::None,
            whole: false,
            lock: format!(
                "SELECT pg_advisory_xact_lock({LOCK_CLASS}, {})",
                config.schema.as_deref().map_or(0, schema_key)
            ),
            binding,
            bound: false,
            broken: false,
            read_timeout,
        };
        let busy = config.busy_timeout.as_millis().max(1).to_string();
        let mut params = vec![
            ("user", config.user.as_str()),
            ("database", config.database.as_str()),
            ("client_encoding", "UTF8"),
            ("application_name", "salsa"),
            ("lock_timeout", busy.as_str()),
        ];
        if let Some(schema) = &config.schema {
            params.push(("search_path", schema.as_str()));
        }
        if config.read_only {
            params.push(("default_transaction_read_only", "on"));
        }
        frontend::startup_message(params, &mut client.outbox).map_err(io)?;
        client.flush()?;
        client.authenticate(config)?;
        Ok(client)
    }

    fn authenticate(&mut self, config: &Config) -> Result<()> {
        let password = || {
            config.password.as_deref().ok_or_else(|| {
                Error::Connection(format!(
                    "Postgres asks {} for a password, and the store's URL has none",
                    config.user
                ))
            })
        };
        let mut scram: Option<ScramSha256> = None;
        loop {
            match self.read_message()? {
                Message::AuthenticationOk => {}
                Message::AuthenticationCleartextPassword => {
                    frontend::password_message(password()?.as_bytes(), &mut self.outbox)
                        .map_err(io)?;
                    self.flush()?;
                }
                Message::AuthenticationMd5Password(body) => {
                    let hash = postgres_protocol::authentication::md5_hash(
                        config.user.as_bytes(),
                        password()?.as_bytes(),
                        body.salt(),
                    );
                    frontend::password_message(hash.as_bytes(), &mut self.outbox).map_err(io)?;
                    self.flush()?;
                }
                Message::AuthenticationSasl(body) => {
                    let (mut plain, mut plus) = (false, false);
                    let mut mechanisms = body.mechanisms();
                    while let Some(m) = mechanisms.next().map_err(io)? {
                        plain |= m == SCRAM_SHA_256;
                        plus |= m == SCRAM_SHA_256_PLUS;
                    }
                    // Bound to the channel when both sides can; else saying whether this side
                    // could, so that a server whose offer of the bound login was taken away on
                    // the way refuses the login (RFC 5802, 6).
                    let (mechanism, binding) = match &self.binding {
                        Some(hash) if plus => (
                            SCRAM_SHA_256_PLUS,
                            ChannelBinding::tls_server_end_point(hash.clone()),
                        ),
                        Some(_) if plain => (SCRAM_SHA_256, ChannelBinding::unrequested()),
                        _ if plain => (SCRAM_SHA_256, ChannelBinding::unsupported()),
                        _ => {
                            return Err(Error::Connection(
                                "Postgres offers no SCRAM-SHA-256 login".into(),
                            ));
                        }
                    };
                    self.bound = mechanism == SCRAM_SHA_256_PLUS;
                    let exchange = ScramSha256::new(password()?.as_bytes(), binding);
                    frontend::sasl_initial_response(
                        mechanism,
                        exchange.message(),
                        &mut self.outbox,
                    )
                    .map_err(io)?;
                    self.flush()?;
                    scram = Some(exchange);
                }
                Message::AuthenticationSaslContinue(body) => {
                    let exchange = scram.as_mut().ok_or_else(out_of_step)?;
                    exchange.update(body.data()).map_err(io)?;
                    frontend::sasl_response(exchange.message(), &mut self.outbox).map_err(io)?;
                    self.flush()?;
                }
                Message::AuthenticationSaslFinal(body) => {
                    scram
                        .as_mut()
                        .ok_or_else(out_of_step)?
                        .finish(body.data())
                        .map_err(io)?;
                }
                Message::ErrorResponse(body) => return Err(refusal(body.fields())),
                Message::ReadyForQuery(_) => return Ok(()),
                Message::ParameterStatus(_)
                | Message::BackendKeyData(_)
                | Message::NoticeResponse(_) => {}
                _ => {
                    return Err(Error::Connection(
                        "Postgres asks for a login this salsa doesn't know".into(),
                    ));
                }
            }
        }
    }

    /// Whether the login was bound to the TLS channel (`SCRAM-SHA-256-PLUS`).
    #[cfg(test)]
    pub fn channel_bound(&self) -> bool {
        self.bound
    }

    fn flush(&mut self) -> Result<()> {
        let sent = self.stream.write_all(&self.outbox);
        self.outbox.clear();
        sent.map_err(|e| {
            self.broken = true;
            if timed_out(&e) {
                return self.no_answer();
            }
            io(e)
        })
    }

    /// The error of a server that took nothing or sent nothing for the read timeout.
    fn no_answer(&self) -> Error {
        Error::Connection(format!(
            "Postgres didn't answer within {} s",
            self.read_timeout.as_secs_f64()
        ))
    }

    /// Whether the connection can't be used again: it failed, or the server has closed it (or
    /// spoken out of turn) since its last answer. The caller drops it and connects anew.
    pub fn is_lost(&mut self) -> bool {
        // Bytes after the last answer's `ReadyForQuery` came unasked, whether already read (in the
        // same read as that answer) or still on the socket.
        if !self.broken && (!self.inbox.is_empty() || self.stream.closed_or_spoken()) {
            self.broken = true;
        }
        self.broken
    }

    fn read_message(&mut self) -> Result<Message> {
        loop {
            match Message::parse(&mut self.inbox) {
                Ok(Some(message)) => return Ok(message),
                Ok(None) => {}
                Err(e) => {
                    self.broken = true;
                    return Err(io(e));
                }
            }
            let mut chunk = [0u8; 16384];
            match self.stream.read(&mut chunk) {
                Ok(0) => {
                    self.broken = true;
                    return Err(Error::Connection("Postgres closed the connection".into()));
                }
                Ok(n) => self.inbox.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) if timed_out(&e) => {
                    self.broken = true;
                    return Err(self.no_answer());
                }
                Err(e) => {
                    self.broken = true;
                    return Err(io(e));
                }
            }
        }
    }

    /// Reads the answers to what was sent, up to the next `ReadyForQuery`. `columns` are the
    /// types of the rows expected (none for a simple query, whose rows are dropped). An answer
    /// this client can't read loses the connection: the rest of it is still to come, and would
    /// be read as the next statement's.
    fn round(&mut self, columns: &[u32]) -> Result<Round> {
        let round = self.read_round(columns);
        if round.is_err() {
            self.broken = true;
        }
        round
    }

    fn read_round(&mut self, columns: &[u32]) -> Result<Round> {
        let mut round = Round::default();
        loop {
            match self.read_message()? {
                Message::ReadyForQuery(_) => return Ok(round),
                Message::ErrorResponse(body) => {
                    if round.error.is_none() {
                        round.error = Some(refusal(body.fields()));
                    }
                }
                Message::DataRow(body) => {
                    if columns.is_empty() {
                        continue;
                    }
                    let buffer = body.buffer();
                    let mut row = Vec::with_capacity(columns.len());
                    let mut ranges = body.ranges();
                    let mut i = 0;
                    while let Some(range) = ranges.next().map_err(io)? {
                        let oid = columns.get(i).copied().ok_or_else(out_of_step)?;
                        row.push(match range {
                            None => Value::Null,
                            Some(range) => decode_value(oid, &buffer[range])?,
                        });
                        i += 1;
                    }
                    round.rows.push(row);
                }
                Message::CommandComplete(body) => {
                    let tag = body.tag().map_err(io)?;
                    round.changed = tag
                        .rsplit(' ')
                        .next()
                        .and_then(|n| n.parse().ok())
                        .unwrap_or(0);
                    round.tag = tag.to_owned();
                }
                Message::ParameterDescription(body) => {
                    round.params = body.parameters().collect().map_err(io)?;
                }
                Message::RowDescription(body) => {
                    round.columns = body
                        .fields()
                        .map(|f| Ok(f.type_oid()))
                        .collect()
                        .map_err(io)?;
                }
                Message::ParseComplete
                | Message::BindComplete
                | Message::CloseComplete
                | Message::NoData
                | Message::EmptyQueryResponse
                | Message::PortalSuspended
                | Message::NoticeResponse(_)
                | Message::ParameterStatus(_)
                | Message::NotificationResponse(_) => {}
                _ => return Err(out_of_step()),
            }
        }
    }

    fn usable(&self) -> Result<()> {
        if self.broken {
            return Err(Error::Connection(
                "the connection to Postgres is lost".into(),
            ));
        }
        Ok(())
    }

    /// One or more statements with no parameters, their rows dropped (a simple query).
    fn simple(&mut self, sql: &str) -> Result<Round> {
        self.usable()?;
        frontend::query(sql, &mut self.outbox).map_err(io)?;
        self.flush()?;
        self.round(&[])
    }

    /// The statement `sql`, parsed: from the cache, or by the server now.
    fn prepare(&mut self, sql: &str) -> Result<Arc<Prepared>> {
        self.clock += 1;
        if let Some((prepared, used)) = self.statements.get_mut(sql) {
            *used = self.clock;
            return Ok(prepared.clone());
        }
        self.usable()?;
        let translated = translate(sql).map_err(|m| Error::Database(ErrorKind::Other, m))?;
        let mut closes = 0;
        if self.statements.len() >= STATEMENTS
            && let Some(oldest) = self
                .statements
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(sql, _)| sql.clone())
            && let Some((gone, _)) = self.statements.remove(&oldest)
        {
            frontend::close(b'S', &gone.name, &mut self.outbox).map_err(io)?;
            frontend::sync(&mut self.outbox);
            closes = 1;
        }
        self.named += 1;
        let name = format!("s{}", self.named);
        // A parameter the statement skips is typed here (the server can't infer it) and sent NULL.
        let types = translated
            .params
            .iter()
            .map(|read| if *read { 0 } else { TEXT });
        frontend::parse(&name, &translated.sql, types, &mut self.outbox).map_err(io)?;
        frontend::describe(b'S', &name, &mut self.outbox).map_err(io)?;
        frontend::sync(&mut self.outbox);
        self.flush()?;
        for _ in 0..closes {
            self.round(&[])?;
        }
        let round = self.round(&[])?;
        if let Some(error) = round.error {
            // A statement Postgres won't take: with the statement, as SQLite's own error has it.
            return Err(match error {
                Error::Database(kind, message) => {
                    Error::Database(kind, format!("{message} in {}", translated.sql))
                }
                other => other,
            });
        }
        let prepared = Arc::new(Prepared {
            name,
            skipped: translated.params.iter().map(|read| !read).collect(),
            params: round.params,
            columns: round.columns,
            write: translated.write,
        });
        self.statements
            .insert(sql.to_owned(), (prepared.clone(), self.clock));
        Ok(prepared)
    }

    /// Runs the statement `sql` with `params`: its rows, and how many rows it changed.
    pub fn query(
        &mut self,
        sql: &str,
        params: &[ValueRef<'_>],
    ) -> Result<(Vec<Vec<Value>>, usize)> {
        self.run(sql, params, false, true)
    }

    /// [`Client::query`] of a write without the writer lock: outside a transaction, its own
    /// transaction alone (one statement for the server, where a locked one is four).
    pub fn execute_unlocked(&mut self, sql: &str, params: &[ValueRef<'_>]) -> Result<usize> {
        Ok(self.run(sql, params, false, false)?.1)
    }

    /// [`Client::query`], planned for `params`. From its sixth run the server plans a statement
    /// it keeps once for any values (its generic plan), when it reckons that plan costs about what
    /// each run's own did: for a statement whose best plan turns on its values (how many names a
    /// search's text holds), that one plan may read a whole table. The setting goes in the
    /// statement's own write, before it and after, so it costs no round trip.
    pub fn query_for_values(
        &mut self,
        sql: &str,
        params: &[ValueRef<'_>],
    ) -> Result<(Vec<Vec<Value>>, usize)> {
        self.run(sql, params, true, true)
    }

    /// Runs `sql`; `locked`: a write takes the writer lock.
    fn run(
        &mut self,
        sql: &str,
        params: &[ValueRef<'_>],
        for_values: bool,
        locked: bool,
    ) -> Result<(Vec<Vec<Value>>, usize)> {
        self.usable()?;
        let prepared = if self.tx == Tx::None || self.whole {
            self.prepare(sql)?
        } else {
            // A statement Postgres won't parse aborts the transaction, as one that fails does.
            match self.statements.contains_key(sql) {
                true => self.prepare(sql)?,
                false => {
                    self.simple(&format!("SAVEPOINT {SAVEPOINT}"))?
                        .error
                        .map_or(Ok(()), Err)?;
                    match self.prepare(sql) {
                        Ok(p) => {
                            self.simple(&format!("RELEASE SAVEPOINT {SAVEPOINT}"))?;
                            p
                        }
                        Err(e) => {
                            self.heal()?;
                            return Err(e);
                        }
                    }
                }
            }
        };
        if params.len() != prepared.params.len() {
            return Err(Error::InvalidParameterCount(
                params.len(),
                prepared.params.len(),
            ));
        }
        let locks = prepared.write && locked;
        // Before, the statement and after go in one write: one round trip.
        let (before, after) = match self.tx {
            Tx::None if locks => (
                Some(format!("BEGIN; {}", self.lock)),
                Some("COMMIT".to_owned()),
            ),
            Tx::None => (None, None),
            Tx::Deferred { locked: false } if locks && self.whole => {
                (Some(self.lock.clone()), None)
            }
            _ if self.whole => (None, None),
            Tx::Deferred { locked: false } if locks => (
                Some(format!("SAVEPOINT {SAVEPOINT}; {}", self.lock)),
                Some(format!("RELEASE SAVEPOINT {SAVEPOINT}")),
            ),
            Tx::Deferred { .. } | Tx::Immediate | Tx::Unlocked => (
                Some(format!("SAVEPOINT {SAVEPOINT}")),
                Some(format!("RELEASE SAVEPOINT {SAVEPOINT}")),
            ),
        };
        let (before, after) = match for_values {
            true => (
                Some(before.map_or(CUSTOM_PLAN.to_owned(), |b| format!("{b}; {CUSTOM_PLAN}"))),
                Some(after.map_or(CACHED_PLAN.to_owned(), |a| format!("{CACHED_PLAN}; {a}"))),
            ),
            false => (before, after),
        };
        if let Some(before) = &before {
            frontend::query(before, &mut self.outbox).map_err(io)?;
        }
        let bound = frontend::bind(
            "",
            &prepared.name,
            prepared.params.iter().map(|oid| i16::from(binary(*oid))),
            params.iter().zip(&prepared.params).enumerate(),
            |(i, (value, oid)), buf| match prepared.skipped.get(i) {
                Some(true) => Ok(postgres_protocol::IsNull::Yes),
                _ => encode_value(i, *value, *oid, buf),
            },
            prepared.columns.iter().map(|oid| i16::from(binary(*oid))),
            &mut self.outbox,
        );
        if let Err(e) = bound {
            self.outbox.clear();
            return Err(match e {
                frontend::BindError::Conversion(e) => Error::ToSqlConversionFailure(e),
                frontend::BindError::Serialization(e) => io(e),
            });
        }
        frontend::execute("", 0, &mut self.outbox).map_err(io)?;
        frontend::sync(&mut self.outbox);
        if let Some(after) = &after {
            frontend::query(after, &mut self.outbox).map_err(io)?;
        }
        self.flush()?;
        let began = match before {
            Some(_) => self.round(&[])?.error,
            None => None,
        };
        let ran = self.round(&prepared.columns)?;
        let ended = match after {
            Some(_) => self.round(&[])?.error,
            None => None,
        };
        if self.tx == Tx::None {
            // Its own transaction: a failure anywhere made the COMMIT a rollback.
            return match began.or(ran.error).or(ended) {
                Some(error) => Err(error),
                None => Ok((ran.rows, ran.changed)),
            };
        }
        if let Some(error) = began.or(ran.error) {
            // A whole transaction has no savepoint to go back to: it failed, and its commit says so.
            if !self.whole {
                self.heal()?;
            }
            return Err(error);
        }
        if let Some(error) = ended {
            return Err(error);
        }
        if locks && self.tx == (Tx::Deferred { locked: false }) {
            self.tx = Tx::Deferred { locked: true };
        }
        Ok((ran.rows, ran.changed))
    }

    /// After a statement failed inside a transaction: back to before it, the transaction usable.
    fn heal(&mut self) -> Result<()> {
        self.simple(&format!(
            "ROLLBACK TO SAVEPOINT {SAVEPOINT}; RELEASE SAVEPOINT {SAVEPOINT}"
        ))?;
        Ok(())
    }

    /// Runs `sql`, one statement or several, with no parameters and no rows read. `BEGIN`,
    /// `COMMIT` and `ROLLBACK` alone are the transaction's own calls.
    pub fn batch(&mut self, sql: &str) -> Result<()> {
        self.usable()?;
        let word = sql.trim().trim_end_matches(';').trim().to_ascii_uppercase();
        match word.as_str() {
            "BEGIN IMMEDIATE" | "BEGIN EXCLUSIVE" => {
                return self.begin(TransactionBehavior::Immediate);
            }
            "BEGIN" | "BEGIN DEFERRED" => return self.begin(TransactionBehavior::Deferred),
            "COMMIT" | "END" => return self.commit(),
            "ROLLBACK" => return self.rollback(),
            _ => {}
        }
        let translated = translate(sql).map_err(|m| Error::Database(ErrorKind::Other, m))?;
        let sql = match self.tx {
            Tx::None if translated.write => {
                format!("BEGIN; {}; {}; COMMIT", self.lock, translated.sql)
            }
            Tx::None => translated.sql,
            Tx::Deferred { locked: false } if translated.write && self.whole => {
                format!("{}; {}", self.lock, translated.sql)
            }
            _ if self.whole => translated.sql,
            Tx::Deferred { locked: false } if translated.write => {
                format!(
                    "SAVEPOINT {SAVEPOINT}; {}; {}; RELEASE SAVEPOINT {SAVEPOINT}",
                    self.lock, translated.sql
                )
            }
            _ => format!(
                "SAVEPOINT {SAVEPOINT}; {}; RELEASE SAVEPOINT {SAVEPOINT}",
                translated.sql
            ),
        };
        let round = self.simple(&sql)?;
        match (round.error, self.tx) {
            (None, Tx::Deferred { locked: false }) if translated.write => {
                self.tx = Tx::Deferred { locked: true };
                Ok(())
            }
            (None, _) => Ok(()),
            (Some(error), Tx::None) => {
                // A failed statement stopped the list before its COMMIT.
                if translated.write {
                    self.simple("ROLLBACK")?;
                }
                Err(error)
            }
            (Some(error), _) => {
                if !self.whole {
                    self.heal()?;
                }
                Err(error)
            }
        }
    }

    pub fn begin(&mut self, behavior: TransactionBehavior) -> Result<()> {
        if self.tx != Tx::None {
            return Err(Error::Database(
                ErrorKind::Other,
                "cannot start a transaction within a transaction".into(),
            ));
        }
        match behavior {
            TransactionBehavior::Deferred => {
                self.simple("BEGIN ISOLATION LEVEL REPEATABLE READ")?
                    .error
                    .map_or(Ok(()), Err)?;
                self.tx = Tx::Deferred { locked: false };
            }
            TransactionBehavior::Immediate => {
                let lock = format!("BEGIN; {}", self.lock);
                if let Some(error) = self.simple(&lock)?.error {
                    self.simple("ROLLBACK")?;
                    return Err(error);
                }
                self.tx = Tx::Immediate;
            }
            TransactionBehavior::Unlocked => {
                self.simple("BEGIN")?.error.map_or(Ok(()), Err)?;
                self.tx = Tx::Unlocked;
            }
        }
        Ok(())
    }

    /// Makes the transaction open now whole: its statements run without the savepoint each runs
    /// in otherwise (two more statements for the server, `SAVEPOINT` and `RELEASE`), so that one
    /// that fails fails the transaction, and its commit then fails too. For a caller that ends
    /// the transaction at any failure; a statement that fails in another leaves it usable.
    pub fn make_whole(&mut self) {
        if self.tx != Tx::None {
            self.whole = true;
        }
    }

    pub fn commit(&mut self) -> Result<()> {
        let round = self.simple("COMMIT")?;
        if let Some(error) = round.error {
            return Err(error);
        }
        self.tx = Tx::None;
        self.whole = false;
        if round.tag != "COMMIT" {
            return Err(Error::Database(
                ErrorKind::Other,
                "the transaction was rolled back: a statement in it had failed".into(),
            ));
        }
        Ok(())
    }

    pub fn rollback(&mut self) -> Result<()> {
        if self.broken {
            // Its transaction ended with the connection.
            self.tx = Tx::None;
            self.whole = false;
            return Ok(());
        }
        let round = self.simple("ROLLBACK")?;
        self.tx = Tx::None;
        self.whole = false;
        round.error.map_or(Ok(()), Err)
    }

    pub fn set_busy_timeout(&mut self, timeout: Duration) -> Result<()> {
        let read_timeout = self.read_timeout.max(timeout.saturating_mul(2));
        if read_timeout != self.read_timeout {
            self.stream.set_timeout(read_timeout).map_err(io)?;
            self.read_timeout = read_timeout;
        }
        self.simple(&format!(
            "SET lock_timeout = {}",
            timeout.as_millis().max(1)
        ))?
        .error
        .map_or(Ok(()), Err)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if !self.broken {
            frontend::terminate(&mut self.outbox);
            let _ = self.stream.write_all(&self.outbox);
        }
    }
}

/// The second key of a schema's writer lock: FNV-1a of its name.
fn schema_key(schema: &str) -> i32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in schema.bytes() {
        hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    }
    hash as i32
}

fn out_of_step() -> Error {
    Error::Connection("Postgres answered out of step".into())
}

/// An `ErrorResponse`, as the seam's error.
fn refusal(mut fields: ErrorFields<'_>) -> Error {
    let (mut code, mut message, mut detail) = (String::new(), String::new(), String::new());
    while let Ok(Some(field)) = fields.next() {
        let value = String::from_utf8_lossy(field.value_bytes()).into_owned();
        match field.type_() {
            b'C' => code = value,
            b'M' => message = value,
            b'D' => detail = value,
            _ => {}
        }
    }
    let kind = match code.as_str() {
        "23505" => ErrorKind::Unique,
        "23503" => ErrorKind::ForeignKey,
        c if c.starts_with("23") => ErrorKind::Constraint,
        // The writer lock not had in time; a row changed under a snapshot; a deadlock.
        "55P03" | "40001" | "40P01" => ErrorKind::Busy,
        "25006" => ErrorKind::ReadOnly,
        // The login, the database or the role refused; or the server is shutting down or
        // starting up (`57P01` to `57P03`).
        c if c.starts_with("28") || c.starts_with("08") || c.starts_with("57P") || c == "3D000" => {
            return Error::Connection(format!("Postgres refused the connection: {message}"));
        }
        _ => ErrorKind::Other,
    };
    if !detail.is_empty() {
        message = format!("{message}: {detail}");
    }
    Error::Database(kind, message)
}

type Boxed = Box<dyn std::error::Error + Send + Sync>;

/// Writes parameter `i`, `value`, as the type the server inferred for it: an integer as any
/// integer type, a boolean or (as SQLite's text affinity has it) its digits; text as text; a
/// blob as a `bytea`. Another type gets the value's text, and the server reads it.
fn encode_value(
    i: usize,
    value: ValueRef<'_>,
    oid: u32,
    buf: &mut BytesMut,
) -> std::result::Result<postgres_protocol::IsNull, Boxed> {
    use bytes::BufMut;
    let wrong = |what: &str| -> Boxed {
        format!(
            "parameter {} is {what}, and the statement takes {}",
            i + 1,
            type_name(oid)
        )
        .into()
    };
    match value {
        ValueRef::Null => return Ok(postgres_protocol::IsNull::Yes),
        ValueRef::Integer(n) => match oid {
            INT8 => buf.put_i64(n),
            INT4 => buf.put_i32(i32::try_from(n).map_err(|_| wrong("an integer too wide"))?),
            INT2 => buf.put_i16(i16::try_from(n).map_err(|_| wrong("an integer too wide"))?),
            OID => buf.put_u32(u32::try_from(n).map_err(|_| wrong("an integer too wide"))?),
            BOOL => buf.put_u8(u8::from(n != 0)),
            FLOAT8 => buf.put_f64(n as f64),
            FLOAT4 => buf.put_f32(n as f32),
            BYTEA => return Err(wrong("an integer")),
            _ => buf.put_slice(n.to_string().as_bytes()),
        },
        ValueRef::Real(r) => match oid {
            FLOAT8 => buf.put_f64(r),
            FLOAT4 => buf.put_f32(r as f32),
            o if binary(o) => return Err(wrong("a real")),
            _ => buf.put_slice(r.to_string().as_bytes()),
        },
        ValueRef::Text(s) => match oid {
            BOOL | BYTEA | INT8 | INT2 | INT4 | OID | FLOAT4 | FLOAT8 => return Err(wrong("text")),
            _ => buf.put_slice(s.as_bytes()),
        },
        ValueRef::Blob(b) => match oid {
            BYTEA => buf.put_slice(b),
            _ => return Err(wrong("a blob")),
        },
    }
    Ok(postgres_protocol::IsNull::No)
}

fn type_name(oid: u32) -> String {
    match oid {
        BOOL => "a boolean".into(),
        BYTEA => "a bytea".into(),
        INT8 | INT4 | INT2 | OID => "an integer".into(),
        TEXT | VARCHAR | BPCHAR | NAME | CHAR | UNKNOWN => "text".into(),
        FLOAT4 | FLOAT8 => "a real".into(),
        other => format!("Postgres type {other}"),
    }
}

/// A column's bytes as a value: binary for the types [`binary`] names, text for the rest (a
/// `numeric` that is a whole number, which `SUM` of a `BIGINT` gives, reads as an integer).
fn decode_value(oid: u32, raw: &[u8]) -> Result<Value> {
    let short = || Error::Connection(format!("Postgres sent a short value of type {oid}"));
    let text = |raw: &[u8]| {
        String::from_utf8(raw.to_vec())
            .map_err(|_| Error::Connection("Postgres sent text that isn't UTF-8".into()))
    };
    Ok(match oid {
        BOOL => Value::Integer(i64::from(*raw.first().ok_or_else(short)? != 0)),
        INT8 => Value::Integer(i64::from_be_bytes(raw.try_into().map_err(|_| short())?)),
        INT4 => Value::Integer(i64::from(i32::from_be_bytes(
            raw.try_into().map_err(|_| short())?,
        ))),
        INT2 => Value::Integer(i64::from(i16::from_be_bytes(
            raw.try_into().map_err(|_| short())?,
        ))),
        OID => Value::Integer(i64::from(u32::from_be_bytes(
            raw.try_into().map_err(|_| short())?,
        ))),
        FLOAT8 => Value::Real(f64::from_be_bytes(raw.try_into().map_err(|_| short())?)),
        FLOAT4 => Value::Real(f64::from(f32::from_be_bytes(
            raw.try_into().map_err(|_| short())?,
        ))),
        BYTEA => Value::Blob(raw.to_vec()),
        NUMERIC => {
            let digits = text(raw)?;
            match digits.parse::<i64>() {
                Ok(n) => Value::Integer(n),
                Err(_) => digits
                    .parse::<f64>()
                    .map_or(Value::Text(digits), Value::Real),
            }
        }
        _ => Value::Text(text(raw)?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_reads_a_store_url() {
        let tcp = Config::parse("postgres://salsa:s%40cret@db.example:6432/prod").unwrap();
        assert_eq!(tcp.host, Host::Tcp("db.example".into(), 6432));
        assert_eq!(
            (tcp.user.as_str(), tcp.password.as_deref()),
            ("salsa", Some("s@cret"))
        );
        assert_eq!(tcp.database, "prod");
        assert_eq!(tcp.label(), "postgres://salsa@db.example:6432/prod");
        // No port is 5432, no database the user's, and postgresql:// is the same scheme.
        let plain = Config::parse("postgresql://salsa@db.example").unwrap();
        assert_eq!(plain.host, Host::Tcp("db.example".into(), 5432));
        assert_eq!((plain.database.as_str(), plain.password), ("salsa", None));
        assert_eq!(
            Config::parse("postgres://u@[::1]:5433/d").unwrap().host,
            Host::Tcp("::1".into(), 5433)
        );
        // A socket's directory, as the host (escaped) or as ?host=.
        let unix = Config::parse("postgres://salsa@%2Ftmp%2Fpg/salsa").unwrap();
        assert_eq!(unix.host, Host::Unix("/tmp/pg".into(), 5432));
        assert_eq!(
            Config::parse("postgres://salsa@localhost/salsa?host=/run/pg&port=5433&schema=s_1")
                .unwrap(),
            Config {
                host: Host::Unix("/run/pg".into(), 5433),
                schema: Some("s_1".into()),
                ..unix.clone()
            }
        );
        assert_eq!(unix.label(), "postgres://salsa@/tmp/pg/salsa");
        // Refused, each with what is wrong.
        for (url, want) in [
            ("mysql://u@h/d", "must start postgres://"),
            ("postgres://h/d", "names no user"),
            ("postgres://u@/d", "names no host"),
            ("postgres://u@h:port/d", "bad port"),
            (
                "postgres://u@h/d?sslmode=sure",
                "sslmode=sure, which Postgres doesn't know",
            ),
            (
                "postgres://u@h/d?sslrootcert=/ca.pem",
                "give it as [store] ca_file",
            ),
            ("postgres://u@h/d?schema=Bad-Name", "bad schema"),
            (
                "postgres://u@h/d?connect_timeout=3",
                "doesn't know: connect_timeout",
            ),
            ("postgres://u%4@h/d", "bad escape in its user"),
            ("postgres://u:s3cr%zzet@h/d", "bad escape in its password"),
            ("postgres://u:s3cr%ffet@h/d", "isn't UTF-8 in its password"),
        ] {
            let got = Config::parse(url).unwrap_err();
            assert!(got.contains(want), "{url}: {got}");
            assert!(
                !got.contains("s3cr"),
                "{url}: the error echoes the password: {got}"
            );
        }
        // Nor does a config's Debug.
        let config = Config::parse("postgres://u:s3cret@h/d").unwrap();
        assert!(!format!("{config:?}").contains("s3cret"), "{config:?}");
        assert!(Config::parse("postgres://u@h/d?sslmode=prefer").is_ok());
    }

    /// A Postgres of the test's own on a loopback port: it takes the login (trust: no password)
    /// and then does what `after` says with the connection.
    fn fake_postgres(
        after: impl FnOnce(std::net::TcpStream) + Send + 'static,
    ) -> (Config, std::thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            // The startup message: its length, then the rest.
            let mut len = [0u8; 4];
            stream.read_exact(&mut len).unwrap();
            let mut rest = vec![0u8; u32::from_be_bytes(len) as usize - 4];
            stream.read_exact(&mut rest).unwrap();
            // AuthenticationOk, then ReadyForQuery (idle).
            stream
                .write_all(&[b'R', 0, 0, 0, 8, 0, 0, 0, 0, b'Z', 0, 0, 0, 5, b'I'])
                .unwrap();
            after(stream);
        });
        (fake_config(port), server)
    }

    /// A store at the test's own loopback `port`, with a read timeout of 400 ms.
    fn fake_config(port: u16) -> Config {
        let mut config =
            Config::parse(&format!("postgres://salsa@127.0.0.1:{port}/salsa")).unwrap();
        config.busy_timeout = Duration::from_millis(100);
        config.read_timeout = Duration::from_millis(400);
        config
    }

    /// A store that stops answering without closing the connection (a network that drops packets)
    /// fails a call within the read timeout, not never, and the connection is lost from then on.
    #[test]
    fn a_store_that_stops_answering_fails_a_call_within_the_read_timeout() {
        let (done, wait) = std::sync::mpsc::channel::<()>();
        let (config, server) = fake_postgres(move |stream| {
            // Reads what comes and answers nothing, until the test is done.
            let _ = wait.recv();
            drop(stream);
        });
        let mut client = Client::connect(&config).unwrap();
        assert!(
            !client.is_lost(),
            "a connection that answered its login is lost"
        );
        let started = std::time::Instant::now();
        let e = client.query("SELECT 1", &[]).unwrap_err();
        let took = started.elapsed();
        assert!(
            took >= Duration::from_millis(400) && took < Duration::from_secs(5),
            "the call failed after {took:?}, want the read timeout's 400 ms"
        );
        assert!(
            matches!(&e, Error::Connection(m) if m == "Postgres didn't answer within 0.4 s"),
            "{e:?}"
        );
        assert!(client.is_lost());
        // And the next call fails at once, as lost.
        let started = std::time::Instant::now();
        assert!(matches!(
            client.query("SELECT 1", &[]),
            Err(Error::Connection(_))
        ));
        assert!(started.elapsed() < Duration::from_millis(400));
        done.send(()).unwrap();
        server.join().unwrap();

        // A server that never answers the login: the connect fails within the read timeout too.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let config = fake_config(listener.local_addr().unwrap().port());
        let started = std::time::Instant::now();
        let e = Client::connect(&config)
            .err()
            .expect("a login that is never answered");
        assert!(started.elapsed() < Duration::from_secs(5), "{e:?}");
        assert!(
            matches!(&e, Error::Connection(m) if m.contains("didn't answer")),
            "{e:?}"
        );
        drop(listener);
    }

    /// An answer the client can't read (here a row wider than the statement's description) loses
    /// the connection: what is left of that answer is never read as the next statement's.
    #[test]
    fn an_answer_that_can_t_be_read_loses_the_connection() {
        fn message(tag: u8, body: &[u8]) -> Vec<u8> {
            let mut m = vec![tag];
            m.extend_from_slice(&(body.len() as u32 + 4).to_be_bytes());
            m.extend_from_slice(body);
            m
        }
        let (done, wait) = std::sync::mpsc::channel::<()>();
        let (config, server) = fake_postgres(move |mut stream| {
            let mut asked = [0u8; 4096];
            // Parse, Describe, Sync: the statement has no parameter and one int4 column.
            assert!(stream.read(&mut asked).unwrap() > 0);
            let mut described = vec![0, 1, b'x', 0];
            described.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
            described.extend_from_slice(&INT4.to_be_bytes());
            described.extend_from_slice(&[0, 4, 0xff, 0xff, 0xff, 0xff, 0, 1]);
            let mut answer = message(b'1', &[]);
            answer.extend(message(b't', &[0, 0]));
            answer.extend(message(b'T', &described));
            answer.extend(message(b'Z', b"I"));
            stream.write_all(&answer).unwrap();
            // Bind, Execute, Sync: a row of two columns, and the rest of a good answer.
            assert!(stream.read(&mut asked).unwrap() > 0);
            let mut answer = message(b'2', &[]);
            answer.extend(message(
                b'D',
                &[0, 2, 0, 0, 0, 4, 0, 0, 0, 1, 0, 0, 0, 4, 0, 0, 0, 2],
            ));
            answer.extend(message(b'C', b"SELECT 1\0"));
            answer.extend(message(b'Z', b"I"));
            stream.write_all(&answer).unwrap();
            let _ = wait.recv();
        });
        let mut client = Client::connect(&config).unwrap();
        assert!(matches!(
            client.query("SELECT 1", &[]),
            Err(Error::Connection(_))
        ));
        // The next call is refused as lost: it doesn't take what the first left as its answer.
        let e = client.query("SELECT 1", &[]).unwrap_err();
        assert!(
            matches!(&e, Error::Connection(m) if m == "the connection to Postgres is lost"),
            "{e:?}"
        );
        done.send(()).unwrap();
        server.join().unwrap();
    }

    /// A connection the server closed while it sat idle (a restart: a `FATAL`, then EOF) is lost
    /// before anything is sent on it; one the server keeps isn't.
    #[test]
    fn a_connection_the_server_closed_while_idle_is_lost() {
        let (config, server) = fake_postgres(|mut stream| {
            // As Postgres's fast shutdown ends an idle backend: an ErrorResponse, then the end.
            let fields =
                b"SFATAL\0C57P01\0Mterminating connection due to administrator command\0\0";
            let mut message = vec![b'E'];
            message.extend_from_slice(&(fields.len() as u32 + 4).to_be_bytes());
            message.extend_from_slice(fields);
            stream.write_all(&message).unwrap();
        });
        let mut client = Client::connect(&config).unwrap();
        server.join().unwrap();
        // The FATAL may come in the same read as the login's answer, or after it: either is lost.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !client.is_lost() {
            assert!(std::time::Instant::now() < deadline, "never lost");
            std::thread::sleep(Duration::from_millis(10));
        }

        let (done, wait) = std::sync::mpsc::channel::<()>();
        let (config, server) = fake_postgres(move |stream| {
            let _ = wait.recv();
            drop(stream);
        });
        let mut client = Client::connect(&config).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(
            !client.is_lost(),
            "an idle connection the server keeps is lost"
        );
        assert!(!client.is_lost(), "looking twice lost it");
        done.send(()).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn values_cross_the_wire_as_the_statement_types_them() {
        let encoded = |value: ValueRef<'_>, oid: u32| {
            let mut buf = BytesMut::new();
            encode_value(0, value, oid, &mut buf)
                .map(|_| buf.to_vec())
                .map_err(|e| e.to_string())
        };
        assert_eq!(
            encoded(ValueRef::Integer(7), INT8).unwrap(),
            7i64.to_be_bytes()
        );
        assert_eq!(
            encoded(ValueRef::Integer(7), INT4).unwrap(),
            7i32.to_be_bytes()
        );
        assert_eq!(encoded(ValueRef::Integer(1), BOOL).unwrap(), [1]);
        // SQLite's text affinity: an integer for a text parameter is its digits.
        assert_eq!(encoded(ValueRef::Integer(22), TEXT).unwrap(), b"22");
        assert_eq!(encoded(ValueRef::Text("a"), TEXT).unwrap(), b"a");
        assert_eq!(encoded(ValueRef::Blob(&[0, 255]), BYTEA).unwrap(), [0, 255]);
        assert_eq!(
            encoded(ValueRef::Integer(1 << 40), INT4).unwrap_err(),
            "parameter 1 is an integer too wide, and the statement takes an integer"
        );
        assert_eq!(
            encoded(ValueRef::Text("x"), INT8).unwrap_err(),
            "parameter 1 is text, and the statement takes an integer"
        );
        assert_eq!(
            encoded(ValueRef::Blob(b"x"), TEXT).unwrap_err(),
            "parameter 1 is a blob, and the statement takes text"
        );
        assert_eq!(
            decode_value(INT8, &9i64.to_be_bytes()).unwrap(),
            Value::Integer(9)
        );
        assert_eq!(decode_value(BOOL, &[1]).unwrap(), Value::Integer(1));
        assert_eq!(decode_value(TEXT, b"hi").unwrap(), Value::Text("hi".into()));
        assert_eq!(
            decode_value(BYTEA, &[1, 2]).unwrap(),
            Value::Blob(vec![1, 2])
        );
        assert_eq!(decode_value(NUMERIC, b"12").unwrap(), Value::Integer(12));
        assert_eq!(decode_value(NUMERIC, b"1.5").unwrap(), Value::Real(1.5));
        assert!(decode_value(INT8, &[1]).is_err());
    }

    /// A CA's certificate (PEM, in `dir/NAME.pem`), and a server's certificate it signed for
    /// `names` with the server's key, as a TLS server's settings.
    fn ca_and_server(dir: &Path, name: &str, names: &[&str]) -> (Ca, Arc<rustls::ServerConfig>) {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca_cert = ca_params.self_signed(&ca_key).unwrap();
        let file = dir.join(format!("{name}.pem"));
        std::fs::write(&file, ca_cert.pem()).unwrap();
        let key = rcgen::KeyPair::generate().unwrap();
        let params = rcgen::CertificateParams::new(
            names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>(),
        )
        .unwrap();
        let issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);
        let cert = params.signed_by(&key, &issuer).unwrap();
        let server = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone()],
            rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into()),
        )
        .unwrap();
        (Ca::read(&file).unwrap(), Arc::new(server))
    }

    /// A server of one connection: it answers the request for TLS with `answer`, makes the
    /// handshake with `tls` when that is `S`, and lets the login in with no password. Its port.
    fn fake_tls_postgres(answer: u8, tls: Arc<rustls::ServerConfig>) -> u16 {
        fake_tls_postgres_then(answer, tls, |mut stream| {
            let _ = stream.read_to_end(&mut Vec::new());
        })
    }

    /// [`fake_tls_postgres`], which does what `after` says with the connection after the login.
    fn fake_tls_postgres_then(
        answer: u8,
        tls: Arc<rustls::ServerConfig>,
        after: impl FnOnce(rustls::StreamOwned<rustls::ServerConnection, std::net::TcpStream>)
        + Send
        + 'static,
    ) -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut tcp, _) = listener.accept().unwrap();
            let mut request = [0u8; 8];
            tcp.read_exact(&mut request).unwrap();
            assert_eq!(request, [0, 0, 0, 8, 0x04, 0xd2, 0x16, 0x2f], "SSLRequest");
            tcp.write_all(&[answer]).unwrap();
            if answer != b'S' {
                return;
            }
            let mut conn = rustls::ServerConnection::new(tls).unwrap();
            while conn.is_handshaking() {
                if conn.complete_io(&mut tcp).is_err() {
                    return;
                }
            }
            let mut stream = rustls::StreamOwned::new(conn, tcp);
            let mut length = [0u8; 4];
            stream.read_exact(&mut length).unwrap();
            let mut startup = vec![0u8; u32::from_be_bytes(length) as usize - 4];
            stream.read_exact(&mut startup).unwrap();
            // AuthenticationOk, ReadyForQuery (idle); then whatever comes until it ends.
            stream
                .write_all(&[b'R', 0, 0, 0, 8, 0, 0, 0, 0, b'Z', 0, 0, 0, 5, b'I'])
                .unwrap();
            stream.flush().unwrap();
            after(stream);
        });
        port
    }

    /// Given `[store] ca_file`, the client asks for TLS and verifies the
    /// server's certificate against that CA and the URL's host name. A certificate another CA
    /// signed, one for another host name, and a server that refuses TLS are each refused, with
    /// a reason that says so.
    #[test]
    fn tls_verifies_the_server_s_certificate_by_the_ca_and_the_host_name() {
        let dir = tempfile::tempdir().unwrap();
        let (ca, server) = ca_and_server(dir.path(), "ca", &["localhost"]);
        let (other_ca, _) = ca_and_server(dir.path(), "other", &["localhost"]);
        let connect = |host: &str, port: u16, ca: &Ca| {
            let mut config = Config::parse(&format!(
                "postgres://salsa@{host}:{port}/salsa?sslmode=verify-full"
            ))
            .unwrap();
            config.ca = Some(ca.clone());
            Client::connect(&config)
        };
        let refused = |result: Result<Client>| match result {
            Err(Error::Connection(message)) => message,
            Err(other) => panic!("{other:?}"),
            Ok(_) => panic!("connected"),
        };

        // The CA's, for its host name: in, over TLS, its login not bound (it asked for none).
        let port = fake_tls_postgres(b'S', server.clone());
        let client = connect("localhost", port, &ca).unwrap();
        assert!(matches!(client.stream, Stream::Tls(_)));
        assert!(client.binding.as_ref().is_some_and(|h| h.len() == 32));
        assert!(!client.channel_bound());
        drop(client);

        // Signed by a CA that isn't ca_file's.
        let port = fake_tls_postgres(b'S', server.clone());
        let why = refused(connect("localhost", port, &other_ca));
        assert!(
            why.starts_with(&format!("TLS to Postgres at localhost:{port}: "))
                && why.contains("its certificate isn't signed by a CA of [store] ca_file")
                && why.contains("other.pem"),
            "{why}"
        );

        // For another host name: the URL names the server by its address.
        let port = fake_tls_postgres(b'S', server.clone());
        let why = refused(connect("127.0.0.1", port, &ca));
        assert!(
            why.contains("its certificate is for another host name")
                && why.ends_with("another host name (localhost), not 127.0.0.1"),
            "{why}"
        );

        // A server that doesn't speak TLS.
        let port = fake_tls_postgres(b'N', server.clone());
        let why = refused(connect("localhost", port, &ca));
        assert!(
            why.contains("it doesn't speak TLS") && why.contains("[store] ca_file asks for TLS"),
            "{why}"
        );
        // One that answers what Postgres never does.
        let port = fake_tls_postgres(b'X', server);
        let why = refused(connect("localhost", port, &ca));
        assert!(why.contains("isn't Postgres's answer"), "{why}");
    }

    /// A remote Postgres over TLS: a connection the server ends while it sits idle is lost
    /// before anything is sent on it, one it keeps isn't (the server's session tickets come
    /// after the login and are no words of the server's), and one that stops answering fails a
    /// call within the read timeout.
    #[test]
    fn a_tls_connection_is_lost_when_closed_idle_or_silent() {
        let dir = tempfile::tempdir().unwrap();
        let (ca, server) = ca_and_server(dir.path(), "ca", &["localhost"]);
        let connect = |port: u16| {
            let mut config = Config::parse(&format!(
                "postgres://salsa@localhost:{port}/salsa?sslmode=verify-full"
            ))
            .unwrap();
            config.ca = Some(ca.clone());
            config.busy_timeout = Duration::from_millis(100);
            config.read_timeout = Duration::from_millis(400);
            Client::connect(&config).unwrap()
        };

        // Ended as Postgres's fast shutdown ends an idle backend: a FATAL, then the close.
        let port = fake_tls_postgres_then(b'S', server.clone(), |mut stream| {
            let fields =
                b"SFATAL\0C57P01\0Mterminating connection due to administrator command\0\0";
            let mut message = vec![b'E'];
            message.extend_from_slice(&(fields.len() as u32 + 4).to_be_bytes());
            message.extend_from_slice(fields);
            stream.write_all(&message).unwrap();
            stream.conn.send_close_notify();
            stream.flush().unwrap();
        });
        let mut client = connect(port);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !client.is_lost() {
            assert!(std::time::Instant::now() < deadline, "never lost");
            std::thread::sleep(Duration::from_millis(10));
        }

        // Kept, and silent: not lost while idle; a call fails within the read timeout.
        let (done, wait) = std::sync::mpsc::channel::<()>();
        let port = fake_tls_postgres_then(b'S', server, move |stream| {
            let _ = wait.recv();
            drop(stream);
        });
        let mut client = connect(port);
        std::thread::sleep(Duration::from_millis(100));
        assert!(
            !client.is_lost(),
            "an idle TLS connection the server keeps is lost"
        );
        assert!(!client.is_lost(), "looking twice lost it");
        let started = std::time::Instant::now();
        let e = client.query("SELECT 1", &[]).unwrap_err();
        let took = started.elapsed();
        assert!(
            took >= Duration::from_millis(400) && took < Duration::from_secs(5),
            "the call failed after {took:?}, want the read timeout's 400 ms"
        );
        assert!(
            matches!(&e, Error::Connection(m) if m == "Postgres didn't answer within 0.4 s"),
            "{e:?}"
        );
        assert!(client.is_lost());
        done.send(()).unwrap();
    }

    /// Which `sslmode` goes with `[store] ca_file`, and which needs it.
    #[test]
    fn sslmode_and_ca_file_go_together_or_are_refused_with_why() {
        let dir = tempfile::tempdir().unwrap();
        let (ca, _) = ca_and_server(dir.path(), "ca", &["db.example"]);
        let tls = |url: &str, ca: Option<&Ca>| {
            let mut config = Config::parse(url).unwrap();
            config.ca = ca.cloned();
            config.tls().map(|c| c.is_some())
        };
        let url = |mode: &str| format!("postgres://u@db.example/d{mode}");
        // With ca_file: TLS, when sslmode is left out, require or verify-full.
        for mode in ["", "?sslmode=require", "?sslmode=verify-full"] {
            assert_eq!(tls(&url(mode), Some(&ca)), Ok(true), "{mode}");
        }
        // Without: none, when sslmode allows none.
        for mode in ["", "?sslmode=disable", "?sslmode=allow", "?sslmode=prefer"] {
            assert_eq!(tls(&url(mode), None), Ok(false), "{mode}");
        }
        for (mode, ca, want) in [
            (
                "?sslmode=require",
                None,
                "sslmode=require, which needs [store] ca_file",
            ),
            (
                "?sslmode=verify-full",
                None,
                "sslmode=verify-full, which needs [store] ca_file",
            ),
            (
                "?sslmode=verify-ca",
                Some(&ca),
                "checks the CA and not the host name",
            ),
            (
                "?sslmode=verify-ca",
                None,
                "checks the CA and not the host name",
            ),
            (
                "?sslmode=prefer",
                Some(&ca),
                "would let a server that refuses TLS in",
            ),
            ("?sslmode=disable", Some(&ca), "sslmode=disable"),
        ] {
            let got = tls(&url(mode), ca).unwrap_err();
            assert!(got.contains(want), "{mode}: {got}");
        }
        let unix = tls("postgres://u@%2Frun%2Fpg/d", Some(&ca)).unwrap_err();
        assert!(
            unix.contains("Unix socket (/run/pg), where Postgres speaks no TLS"),
            "{unix}"
        );
        // A file that is no CA.
        std::fs::write(dir.path().join("empty.pem"), "").unwrap();
        let e = Ca::read(&dir.path().join("empty.pem")).unwrap_err();
        assert!(
            e.starts_with("[store] ca_file ") && e.contains("no PEM"),
            "{e}"
        );
    }
}
