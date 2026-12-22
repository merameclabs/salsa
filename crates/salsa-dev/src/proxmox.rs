//! `salsa-dev testenv proxmox`: a stand-in for a Proxmox VE node's API, for its two console
//! flows (Proxmox consoles). It answers as a Proxmox VE 8.4 was seen to (the item's lab check),
//! over TLS with a fresh self-signed certificate, for one node, [`NODE`], with three guests:
//!
//! - VM [`VM`], running: its console is the VNC server at `--vnc`, whose password `vncproxy`
//!   answers as the ticket's `password`.
//! - Container [`CONTAINER`], running: its console is a shell on a PTY.
//! - VM [`STOPPED`], stopped: it is given a ticket, as Proxmox gives one, and its console's
//!   WebSocket then ends at once.
//!
//! What it serves, each request on a connection of its own, which it closes:
//!
//! - **The token:** every request needs `Authorization` with exactly `--token`
//!   (`PVEAPIToken=USER@REALM!TOKENID=SECRET`): without one `401 No ticket`, with another `401
//!   Authentication failed!`, neither with a body.
//! - **`GET …/nodes/NODE/qemu|lxc/VMID/status/current`:** `{"data": {"status": "running" |
//!   "stopped", …}}`; with `--no-audit`, `403 Permission check failed (/vms/VMID, VM.Audit)`, as
//!   for a token that may open consoles and not read a guest's status. A guest it doesn't have is `500 Configuration file '…' does not exist`, and
//!   another node `500 hostname lookup '…' failed …`, each with the words as the JSON's `message`
//!   too.
//! - **`POST …/vncproxy`** (a VM's) and **`POST …/termproxy`:** `{"data": {"port", "ticket",
//!   "user", "upid"}}`, and a VM's `password`. A ticket opens one WebSocket, within [`TICKET_TTL`].
//! - **`GET …/vncwebsocket?port=PORT&vncticket=TICKET`:** the WebSocket of that ticket (`binary`),
//!   else `401 permission denied - invalid PVEVNC ticket`. A `vncproxy` ticket's carries the VNC
//!   server's bytes. A `termproxy` ticket's is `termproxy`'s: the first line must be
//!   `USER:TICKET`, answered `OK`; then `0:LEN:DATA` is input, `1:COLS:ROWS:` a resize and `2` a
//!   ping, and the shell's output comes back as it is. A VM has no serial port: its terminal says
//!   so, as Proxmox's does, and ends.
//!
//! Its log has a JSON line per request, `{"at", "method", "path", "status", "headers"}` (the path
//! without its query; the header names, lowercase and sorted), and one per console that ended,
//! `{"at", "console", "bytes_up", "bytes_down"}`. Never a header's value, a ticket or a password.

use std::io::{Read as _, Write as _};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::tungstenite::{Bytes, Message};

use crate::wsproxy::{Log, MAX_HEAD, at, parse_head};

/// The node it is.
pub const NODE: &str = "pve";
/// The running VM.
pub const VM: u32 = 100;
/// The running container.
pub const CONTAINER: u32 = 101;
/// The stopped VM.
pub const STOPPED: u32 = 102;
/// Whose tickets they are: the token's id.
pub const USER: &str = "root@pam!salsa";
/// How long a ticket opens its WebSocket for.
pub const TICKET_TTL: Duration = Duration::from_secs(30);

/// What the stand-in is started with.
pub struct Options {
    pub listen: SocketAddr,
    /// The `Authorization` every request must carry.
    pub token: String,
    /// The VM's VNC server, `HOST:PORT`; without one its console's WebSocket ends at once.
    pub vnc: Option<String>,
    /// That server's password, which `vncproxy` answers.
    pub vnc_password: Option<String>,
    /// The token may open consoles (VM.Console) but not read a guest's status (VM.Audit):
    /// `status/current` answers 403.
    pub no_audit: bool,
}

/// A running stand-in.
pub struct Proxmox {
    pub addr: SocketAddr,
    /// The certificate's SHA-256, lowercase hex.
    pub cert_sha256: String,
    pub log_file: PathBuf,
    pub dir: tempfile::TempDir,
}

impl Proxmox {
    /// `{"port", "addr", "cert_sha256", "log_file", "pid", "dir", "node", "vm", "container",
    /// "stopped"}`.
    pub fn info_json(&self) -> serde_json::Value {
        json!({
            "port": self.addr.port(),
            "addr": self.addr.to_string(),
            "cert_sha256": self.cert_sha256,
            "log_file": self.log_file,
            "pid": std::process::id(),
            "dir": self.dir.path(),
            "node": NODE,
            "vm": VM,
            "container": CONTAINER,
            "stopped": STOPPED,
        })
    }
}

/// A ticket given and not yet used.
struct Ticket {
    port: u16,
    ticket: String,
    console: Console,
    given: Instant,
}

/// What a ticket's WebSocket carries.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Console {
    /// A VM's screen: RFB. `running` is whether the VM is.
    Vnc { running: bool },
    /// A container's terminal, on a PTY.
    Shell,
    /// A VM's serial terminal, which this VM lacks.
    NoSerial,
}

struct Shared {
    options: Options,
    log: Log,
    tickets: Mutex<Vec<Ticket>>,
    /// The next ticket's port, from 5900 as Proxmox counts them.
    next_port: Mutex<u16>,
    setsid: PathBuf,
    stty: PathBuf,
}

/// The program `name` on `PATH`.
fn which(name: &str) -> Result<PathBuf> {
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .map(|dir| dir.join(name))
        .find(|file| file.is_file())
        .with_context(|| format!("{name} isn't on PATH"))
}

/// Starts the stand-in.
pub async fn start(options: Options) -> Result<Proxmox> {
    let listener = TcpListener::bind(options.listen)
        .await
        .with_context(|| format!("listening on {}", options.listen))?;
    let addr = listener.local_addr()?;
    let (acceptor, cert_sha256) = crate::wsproxy::tls(&addr, "salsa-dev testenv proxmox")?;
    let dir = tempfile::Builder::new()
        .prefix("salsa-proxmox-")
        .tempdir()
        .context("its directory")?;
    let log_file = dir.path().join("proxmox.log");
    let shared = Arc::new(Shared {
        options,
        log: Log(Arc::new(Mutex::new(std::fs::File::create(&log_file)?))),
        tickets: Mutex::default(),
        next_port: Mutex::new(5900),
        setsid: which("setsid")?,
        stty: which("stty")?,
    });
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let (acceptor, shared) = (acceptor.clone(), shared.clone());
            tokio::spawn(async move {
                if let Ok(tls) = acceptor.accept(tcp).await {
                    serve(tls, &shared).await;
                }
            });
        }
    });
    Ok(Proxmox {
        addr,
        cert_sha256,
        log_file,
        dir,
    })
}

/// An answer with Proxmox's words in its status line and, for an error with a body, as the
/// JSON's `message`.
fn answer(status: u16, words: &str, data: Option<serde_json::Value>) -> Vec<u8> {
    let body = match (status, data) {
        // Proxmox's 401 has no body.
        (401, _) => {
            return format!("HTTP/1.1 401 {words}\r\nConnection: close\r\n\r\n").into_bytes();
        }
        (_, Some(data)) => json!({ "data": data }),
        (_, None) => json!({"data": null, "message": format!("{words}\n")}),
    }
    .to_string();
    format!(
        "HTTP/1.1 {status} {words}\r\nCache-Control: max-age=0\r\nConnection: close\r\n\
         Content-Length: {}\r\nContent-Type: application/json;charset=UTF-8\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// `text` with its `%XX` escapes decoded, as a query's value.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| text.get(i + 1..i + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match hex {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What a request asks of a guest.
enum Asked<'a> {
    Status,
    Ticket { terminal: bool },
    Socket { query: &'a str },
}

/// One connection: a request, and its answer or its console.
async fn serve<S>(mut client: S, shared: &Shared)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut buf = Vec::with_capacity(2048);
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > MAX_HEAD {
            return;
        }
        let mut chunk = [0u8; 2048];
        match client.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    let (request, headers) = parse_head(&head);
    let mut words = request.split(' ');
    let (method, target) = (
        words.next().unwrap_or_default(),
        words.next().unwrap_or_default(),
    );
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let header = |name: &str| {
        headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    };
    let mut names: Vec<&str> = headers.iter().map(|(n, _)| n.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    let logged = |status: u16| {
        shared.log.line(
            json!({"at": at(), "method": method, "path": path, "status": status, "headers": names}),
        );
    };
    let refuse = |status: u16, words: String| {
        logged(status);
        answer(status, &words, None)
    };
    let reply = 'reply: {
        match header("authorization") {
            None => break 'reply refuse(401, "No ticket".into()),
            Some(token) if token != shared.options.token => {
                break 'reply refuse(401, "Authentication failed!".into());
            }
            Some(_) => {}
        }
        let mut parts = path
            .strip_prefix("/api2/json/nodes/")
            .unwrap_or_default()
            .splitn(4, '/');
        let (node, kind, vmid, rest) = (
            parts.next().unwrap_or_default(),
            parts.next().unwrap_or_default(),
            parts.next().unwrap_or_default(),
            parts.next().unwrap_or_default(),
        );
        let asked = match (method, rest) {
            ("GET", "status/current") => Asked::Status,
            ("POST", "vncproxy") => Asked::Ticket { terminal: false },
            ("POST", "termproxy") => Asked::Ticket { terminal: true },
            ("GET", "vncwebsocket") => Asked::Socket { query },
            _ => {
                let path = path.strip_prefix("/api2/json").unwrap_or(path);
                break 'reply refuse(501, format!("Method '{method} {path}' not implemented"));
            }
        };
        if node != NODE {
            break 'reply refuse(
                500,
                format!(
                    "hostname lookup '{node}' failed - failed to get address info for: {node}: \
                     Name or service not known"
                ),
            );
        }
        let vmid = vmid.parse::<u32>().unwrap_or(0);
        let running = match (kind, vmid) {
            ("qemu", VM) | ("lxc", CONTAINER) => true,
            ("qemu", STOPPED) => false,
            _ => {
                let dir = if kind == "lxc" { "lxc" } else { "qemu-server" };
                break 'reply refuse(
                    500,
                    format!("Configuration file 'nodes/{NODE}/{dir}/{vmid}.conf' does not exist"),
                );
            }
        };
        match asked {
            Asked::Status if shared.options.no_audit => {
                break 'reply refuse(
                    403,
                    format!("Permission check failed (/vms/{vmid}, VM.Audit)"),
                );
            }
            Asked::Status => {
                let status = if running { "running" } else { "stopped" };
                logged(200);
                answer(
                    200,
                    "OK",
                    Some(
                        json!({"status": status, "qmpstatus": status, "vmid": vmid, "name": format!("salsa-{vmid}")}),
                    ),
                )
            }
            Asked::Ticket { terminal } => {
                let console = match (terminal, kind) {
                    (false, "qemu") => Console::Vnc { running },
                    (true, "lxc") => Console::Shell,
                    (true, _) => Console::NoSerial,
                    // A container's screen is vncterm's, which this stand-in isn't.
                    (false, _) => {
                        break 'reply refuse(
                            501,
                            "a container's vncproxy isn't in this stand-in".into(),
                        );
                    }
                };
                let ticket = shared.ticket(console);
                let mut data = json!({
                    "port": ticket.0.to_string(),
                    "ticket": ticket.1,
                    "user": USER,
                    "upid": format!("UPID:{NODE}:0000{:04X}:00000000:00000000:vncproxy:{vmid}:{USER}:", ticket.0),
                });
                if let (Console::Vnc { .. }, Some(password)) =
                    (console, &shared.options.vnc_password)
                {
                    data["password"] = json!(password);
                }
                logged(200);
                answer(200, "OK", Some(data))
            }
            Asked::Socket { query } => {
                let value = |name: &str| {
                    query
                        .split('&')
                        .filter_map(|pair| pair.split_once('='))
                        .find(|(n, _)| *n == name)
                        .map(|(_, v)| percent_decode(v))
                };
                let port = value("port").and_then(|port| port.parse::<u16>().ok());
                let found = port
                    .zip(value("vncticket"))
                    .and_then(|(port, ticket)| shared.take(port, &ticket));
                let key = header("sec-websocket-key").filter(|_| {
                    header("sec-websocket-protocol")
                        .is_some_and(|p| p.split(',').any(|p| p.trim() == "binary"))
                });
                let (Some((ticket, console)), Some(key)) = (found, key) else {
                    break 'reply refuse(401, "permission denied - invalid PVEVNC ticket".into());
                };
                logged(101);
                let switching = format!(
                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
                     Connection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\
                     Sec-WebSocket-Protocol: binary\r\n\r\n",
                    derive_accept_key(key.as_bytes())
                );
                if client.write_all(switching.as_bytes()).await.is_err() {
                    return;
                }
                let rest = buf[end..].to_vec();
                let socket =
                    WebSocketStream::from_partially_read(client, rest, Role::Server, None).await;
                let (up, down) = match console {
                    Console::Vnc { running: true } => screen(socket, shared).await,
                    // A stopped VM's proxy has nothing to connect to: the stream just ends.
                    Console::Vnc { running: false } => (0, 0),
                    Console::Shell | Console::NoSerial => {
                        terminal(socket, shared, &ticket, console).await
                    }
                };
                let console = format!("{kind}/{vmid}");
                shared.log.line(
                    json!({"at": at(), "console": console, "bytes_up": up, "bytes_down": down}),
                );
                return;
            }
        }
    };
    let _ = client.write_all(&reply).await;
    let _ = client.shutdown().await;
}

impl Shared {
    /// A new ticket for `console`: its port and the ticket.
    fn ticket(&self, console: Console) -> (u16, String) {
        let port = {
            let mut next = self.next_port.lock().unwrap_or_else(|e| e.into_inner());
            let port = *next;
            *next = if port >= 5999 { 5900 } else { port + 1 };
            port
        };
        let mut random = [0u8; 48];
        getrandom::fill(&mut random).expect("the system's randomness");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let ticket = format!(
            "PVEVNC:{:08X}::{}",
            now.as_secs(),
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, random)
        );
        let mut tickets = self.tickets.lock().unwrap_or_else(|e| e.into_inner());
        tickets.retain(|t| t.given.elapsed() < TICKET_TTL);
        tickets.push(Ticket {
            port,
            ticket: ticket.clone(),
            console,
            given: Instant::now(),
        });
        (port, ticket)
    }

    /// The ticket for `port` that is `ticket`, taken: it opens one WebSocket.
    fn take(&self, port: u16, ticket: &str) -> Option<(String, Console)> {
        let mut tickets = self.tickets.lock().unwrap_or_else(|e| e.into_inner());
        tickets.retain(|t| t.given.elapsed() < TICKET_TTL);
        let at = tickets
            .iter()
            .position(|t| t.port == port && t.ticket == ticket)?;
        let taken = tickets.remove(at);
        Some((taken.ticket, taken.console))
    }
}

/// A VM's screen: the VNC server's bytes both ways, until either end closes. The bytes up and
/// down.
async fn screen<S>(socket: WebSocketStream<S>, shared: &Shared) -> (u64, u64)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let Some(vnc) = &shared.options.vnc else {
        return (0, 0);
    };
    let Ok(server) = TcpStream::connect(vnc).await else {
        return (0, 0);
    };
    let _ = server.set_nodelay(true);
    let (mut sink, mut stream) = socket.split();
    let (mut read, mut write) = server.into_split();
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    let (up, down) = (AtomicU64::new(0), AtomicU64::new(0));
    let to_server = async {
        while let Some(Ok(message)) = stream.next().await {
            let data = match message {
                Message::Binary(data) => data,
                Message::Text(text) => Bytes::from(text.as_bytes().to_vec()),
                Message::Close(_) => break,
                _ => continue,
            };
            up.fetch_add(data.len() as u64, Relaxed);
            if write.write_all(&data).await.is_err() {
                break;
            }
        }
    };
    let to_page = async {
        let mut buf = vec![0u8; 32 * 1024];
        loop {
            match read.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    down.fetch_add(n as u64, Relaxed);
                    let sent = sink.send(Message::Binary(Bytes::copy_from_slice(&buf[..n])));
                    if sent.await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = sink.send(Message::Close(None)).await;
    };
    tokio::select! {
        () = to_server => {}
        () = to_page => {}
    }
    (up.load(Relaxed), down.load(Relaxed))
}

/// One of `termproxy`'s messages from the page.
#[derive(Debug, PartialEq, Eq)]
pub enum FromPage {
    Input(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    Ping,
}

/// Bytes from the page that are none of `termproxy`'s messages.
#[derive(Debug, PartialEq, Eq)]
pub struct NotAMessage;

/// Takes the next whole message off the front of `buf`: `0:LEN:DATA`, `1:COLS:ROWS:` or `2`.
/// `Ok(None)` when it isn't whole yet; [`NotAMessage`] for bytes that are none.
pub fn take_message(buf: &mut Vec<u8>) -> Result<Option<FromPage>, NotAMessage> {
    /// The number before the next `:` from `at`, and where what follows it starts.
    fn number(buf: &[u8], at: usize) -> Result<Option<(usize, usize)>, NotAMessage> {
        let rest = &buf[at..];
        let digits = |digits: &[u8]| digits.iter().all(u8::is_ascii_digit);
        match rest.iter().position(|&b| b == b':') {
            // A number this long is no number.
            None if rest.len() > 8 || !digits(rest) => Err(NotAMessage),
            None => Ok(None),
            Some(len) if len == 0 || !digits(&rest[..len]) => Err(NotAMessage),
            Some(len) => {
                let n = std::str::from_utf8(&rest[..len]).map_err(|_| NotAMessage)?;
                Ok(Some((n.parse().map_err(|_| NotAMessage)?, at + len + 1)))
            }
        }
    }
    let kind = match buf.first() {
        None => return Ok(None),
        Some(b'2') => {
            buf.remove(0);
            return Ok(Some(FromPage::Ping));
        }
        Some(&kind @ (b'0' | b'1')) => kind,
        Some(_) => return Err(NotAMessage),
    };
    match buf.get(1) {
        None => return Ok(None),
        Some(b':') => {}
        Some(_) => return Err(NotAMessage),
    }
    let Some((first, at)) = number(buf, 2)? else {
        return Ok(None);
    };
    if kind == b'0' {
        if buf.len() < at + first {
            return Ok(None);
        }
        let input = buf[at..at + first].to_vec();
        buf.drain(..at + first);
        return Ok(Some(FromPage::Input(input)));
    }
    let Some((rows, end)) = number(buf, at)? else {
        return Ok(None);
    };
    buf.drain(..end);
    let size = |n: usize| u16::try_from(n).map_err(|_| NotAMessage);
    Ok(Some(FromPage::Resize {
        cols: size(first)?,
        rows: size(rows)?,
    }))
}

/// A terminal: the ticket's line and its `OK`, then a shell on a PTY (or, for a VM, Proxmox's
/// words for one with no serial port) until either end closes. The bytes up and down.
async fn terminal<S>(
    socket: WebSocketStream<S>,
    shared: &Shared,
    ticket: &str,
    console: Console,
) -> (u64, u64)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (mut sink, mut stream) = socket.split();
    let mut buf: Vec<u8> = Vec::new();
    let (mut up, mut down) = (0u64, 0u64);
    // What the page sends next, into `buf`: false once it has closed.
    macro_rules! more {
        () => {
            match stream.next().await {
                Some(Ok(Message::Binary(data))) => {
                    up += data.len() as u64;
                    buf.extend_from_slice(&data);
                    true
                }
                Some(Ok(Message::Text(text))) => {
                    up += text.len() as u64;
                    buf.extend_from_slice(text.as_bytes());
                    true
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => false,
                Some(Ok(_)) => true,
            }
        };
    }
    let line = loop {
        if let Some(end) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=end).collect();
            break line;
        }
        if buf.len() > 4096 || !more!() {
            return (up, down);
        }
    };
    if line != format!("{USER}:{ticket}\n").as_bytes() {
        return (up, down);
    }
    // Sends the page `data`: false once it is gone.
    macro_rules! send {
        ($data:expr) => {{
            let data: &[u8] = $data;
            down += data.len() as u64;
            let sent = sink.send(Message::Binary(Bytes::copy_from_slice(data)));
            sent.await.is_ok()
        }};
    }
    if !send!(b"OK") {
        return (up, down);
    }
    if console == Console::NoSerial {
        let _ = send!(b"unable to find a serial interface\r\n");
        let _ = sink.send(Message::Close(None)).await;
        return (up, down);
    }
    let Ok(mut shell) = Shell::start(shared) else {
        let _ = sink.send(Message::Close(None)).await;
        return (up, down);
    };
    loop {
        // Every whole message the page has sent so far.
        loop {
            match take_message(&mut buf) {
                Ok(Some(FromPage::Input(input))) => {
                    let _ = shell.input.send(input);
                }
                Ok(Some(FromPage::Resize { cols, rows })) => shell.resize(shared, cols, rows),
                Ok(Some(FromPage::Ping)) => {}
                Ok(None) => break,
                Err(NotAMessage) => {
                    let _ = sink.send(Message::Close(None)).await;
                    return (up, down);
                }
            }
        }
        tokio::select! {
            output = shell.output.recv() => match output {
                Some(output) => {
                    if !send!(&output) {
                        break;
                    }
                }
                // The shell ended.
                None => {
                    let _ = sink.send(Message::Close(None)).await;
                    break;
                }
            },
            went_on = async { more!() } => {
                if !went_on {
                    break;
                }
            }
        }
    }
    (up, down)
}

/// A shell on a PTY, which ends when this drops: its side of the terminal closes, and the shell
/// is hung up.
struct Shell {
    input: mpsc::UnboundedSender<Vec<u8>>,
    output: mpsc::UnboundedReceiver<Vec<u8>>,
    /// The PTY's other side, for `stty` to set its size.
    tty: PathBuf,
    child: tokio::process::Child,
}

impl Shell {
    fn start(shared: &Shared) -> Result<Self> {
        let size = nix::pty::Winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let pty = nix::pty::openpty(Some(&size), None).context("openpty")?;
        let tty = nix::unistd::ttyname(&pty.slave).context("the PTY's name")?;
        let slave = std::fs::File::from(pty.slave);
        let mut cmd = tokio::process::Command::new(&shared.setsid);
        cmd.args(["--ctty", "--wait", "sh"])
            .env("TERM", "xterm-256color")
            .env("PS1", "salsa-ct:~# ")
            .env_remove("ENV")
            .current_dir("/")
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave))
            .kill_on_drop(true);
        let child = cmd.spawn().context("starting the console's shell")?;
        // Our copies of the PTY's other side close with the command, so reading this side fails
        // once the shell's closes.
        drop(cmd);
        let mut master = std::fs::File::from(pty.master);
        let mut writer = master.try_clone()?;
        let (output_tx, output) = mpsc::unbounded_channel();
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 32 * 1024];
            while let Ok(n) = master.read(&mut buf) {
                if n == 0 || output_tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let (input, mut input_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        std::thread::spawn(move || {
            while let Some(data) = input_rx.blocking_recv() {
                if writer.write_all(&data).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            input,
            output,
            tty,
            child,
        })
    }

    /// Gives the terminal its size, as `termproxy` does at each resize.
    fn resize(&mut self, shared: &Shared, cols: u16, rows: u16) {
        let Ok(tty) = std::fs::File::open(&self.tty) else {
            return;
        };
        let _ = std::process::Command::new(&shared.stty)
            .args(["cols", &cols.to_string(), "rows", &rows.to_string()])
            .stdin(Stdio::from(tty))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn termproxys_messages_are_taken_whole() {
        let mut buf = b"1:128:40:0:3:ls\r20:2:\xc3\xa9".to_vec();
        let mut taken = Vec::new();
        while let Ok(Some(message)) = take_message(&mut buf) {
            taken.push(message);
        }
        assert_eq!(
            taken,
            [
                FromPage::Resize {
                    cols: 128,
                    rows: 40
                },
                FromPage::Input(b"ls\r".to_vec()),
                FromPage::Ping,
                FromPage::Input("é".as_bytes().to_vec()),
            ]
        );
        assert!(buf.is_empty());
        // A message in pieces waits for its end.
        for partial in ["0", "0:", "0:1", "0:12:abc", "1:80", "1:80:", "1:80:2"] {
            let mut buf = partial.as_bytes().to_vec();
            assert_eq!(take_message(&mut buf), Ok(None), "{partial}");
            assert_eq!(buf, partial.as_bytes());
        }
        // Anything else is no message.
        for bad in ["x", "3", "0:x:", "1:70000:2:", "0:123456789"] {
            assert_eq!(
                take_message(&mut bad.as_bytes().to_vec()),
                Err(NotAMessage),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_tickets_escapes_are_decoded() {
        assert_eq!(
            percent_decode("PVEVNC%3A65A0%3A%3Aa%2Bb%2Fc%3D%3D"),
            "PVEVNC:65A0::a+b/c=="
        );
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
    }
}
