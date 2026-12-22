//! Proxmox VE consoles (`display-and-media.md` §6): a WebSocket target whose URL is a guest's
//! `vncwebsocket` in the Proxmox API ([`ProxmoxConsole`]).
//!
//! - **The ticket:** Proxmox's WebSocket takes a ticket made for one connection. At each open the
//!   adapter asks the API for it, over connections of the session's dialer (its checks, its pin)
//!   and the transport's TLS (the target's pin, or the web PKI), with the target's headers: its
//!   `Authorization`, an API token (`PVEAPIToken=USER@REALM!TOKENID=SECRET`). Each call is a
//!   connection of its own (`Connection: close`).
//!   1. `GET …/status/current`: a guest that isn't running fails here, with that as the reason,
//!      because Proxmox gives a stopped guest's console a ticket and then only ends its stream. A
//!      token that may not read the status (403) goes on without it.
//!   2. `POST …/vncproxy` (a vnc target, a VM's alone: RFB inside the WebSocket, its VNC password
//!      the answer's `password`, else its ticket) or `POST …/termproxy` (an ssh target:
//!      [`terminal`]; a container's console, or a VM's serial port).
//!   3. The WebSocket, `…/vncwebsocket?port=PORT&vncticket=TICKET`, as any WebSocket target's.
//! - **Failures:** 401 anywhere, and 403 at the ticket, are `AuthFailed` (`proxmox_token`); a
//!   guest that isn't running is `TargetUnreachable` (`proxmox_not_running`), and so is anything
//!   else the API refuses (`proxmox_refused`). Each message starts with its word
//!   ([`salsa_ipc::proxmox`]), which a person's page is told, and then carries Proxmox's own
//!   words (the answer's `message`, else its status line's) for the log and an agent.
//! - **Logs:** `proxmox ticket` (`host`, `node`, `guest`, `vmid`, `proxy`, `ms`), or `proxmox
//!   refused` (the same, with `error`). Never a header's value, a ticket or a password.
//! - **A terminal** (`termproxy`): the adapter's first bytes are `USER:TICKET\n`, answered `OK`.
//!   From then the server's bytes are the terminal's output, and the adapter sends `0:LEN:DATA`
//!   (input), `1:COLS:ROWS:` (a resize) and `2` (a ping, every [`PING`]). It runs what the guest's
//!   console runs, a login prompt as a rule: there is no SSH in it, so no certificate, no exit
//!   status, no file transfer and no shell jobs for an agent.

use std::sync::Arc;
use std::time::{Duration, Instant};

use salsa_ipc::ws::{ProxmoxConsole, WsUrl};
use salsa_ipc::{FailCode, FromAdapter, Secret, WebSocketTransport, WsHeader};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::engine::{self, EngineMsg};
use crate::recorder::Recorder;
use crate::{Control, Dialer, Failure, SshInput, Terminal, fail, files, ws};

/// The longest answer of the API the adapter reads: a ticket's is under 3 KiB.
const MAX_ANSWER: usize = 64 * 1024;
/// How long a terminal's `OK` may take, a pause of the adapter not counted.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(10);
/// How often a terminal says it is there: Proxmox's own page does every 30 s.
pub const PING: Duration = Duration::from_secs(30);
/// The most input one `0:LEN:DATA` carries: `termproxy` reads into a buffer of 4 KiB.
const MAX_INPUT: usize = 1024;

/// The console `transport` is at, if its URL is one.
pub(crate) fn console_of(transport: &WebSocketTransport) -> Option<(WsUrl, ProxmoxConsole)> {
    let url = salsa_ipc::ws::parse_wss(&transport.url).ok()?;
    let console = ProxmoxConsole::of(&url)?;
    Some((url, console))
}

/// A console's ticket, from `vncproxy` or `termproxy`.
pub(crate) struct Ticket {
    /// The port the console's proxy listens on, on its node.
    port: u16,
    /// The WebSocket's `vncticket`, and a terminal's.
    ticket: Secret,
    /// A VM's VNC password, when the answer has one of its own.
    password: Option<Secret>,
    /// Whose ticket it is: the token's id, which a terminal sends with it.
    user: String,
    /// The ticket's guest, in words: "VM 100".
    guest: String,
}

impl Ticket {
    /// The VNC password of the console's RFB.
    pub(crate) fn vnc_password(self) -> Secret {
        self.password.unwrap_or(self.ticket)
    }

    /// The ticket's guest, in words: "VM 100".
    pub(crate) fn guest(&self) -> &str {
        &self.guest
    }

    /// The console's WebSocket for this ticket: the target's `transport`, with the ticket's port
    /// and the ticket itself as its URL's query.
    fn socket(
        &self,
        transport: &WebSocketTransport,
        url: &WsUrl,
        console: &ProxmoxConsole,
    ) -> WebSocketTransport {
        let query = console.socket_query(self.port, &String::from_utf8_lossy(self.ticket.expose()));
        let ticketed = WsUrl {
            query: Some(query),
            ..url.clone()
        };
        WebSocketTransport {
            url: ticketed.url(),
            headers: transport.headers.clone(),
            cert_sha256: transport.cert_sha256,
        }
    }

    /// A terminal's first bytes: `USER:TICKET\n`.
    fn login(&self) -> Vec<u8> {
        let mut line = self.user.clone().into_bytes();
        line.push(b':');
        line.extend_from_slice(self.ticket.expose());
        line.push(b'\n');
        line
    }
}

/// Where the API's connections come from: the session's dialer and the transport's TLS, or a
/// test's streams.
pub(crate) trait Connect {
    type Stream: AsyncRead + AsyncWrite + Unpin;
    async fn connect(&mut self) -> Result<Self::Stream, Failure>;
}

/// The session's dialer, which dials its binding's target as often as it is asked, and the
/// transport's TLS.
struct Dials<'a> {
    /// The connection [`Dialer::target`] made.
    first: Option<tokio::net::TcpStream>,
    dialer: Dialer,
    url: &'a WsUrl,
    pin: Option<[u8; 32]>,
}

impl Dials<'_> {
    async fn tcp(&mut self) -> Result<tokio::net::TcpStream, Failure> {
        let tcp = match self.first.take() {
            Some(tcp) => tcp,
            None => self.dialer.again().await?,
        };
        let _ = tcp.set_nodelay(true);
        Ok(tcp)
    }
}

impl Connect for Dials<'_> {
    type Stream = tokio_rustls::client::TlsStream<tokio::net::TcpStream>;

    async fn connect(&mut self) -> Result<Self::Stream, Failure> {
        let tcp = self.tcp().await?;
        ws::handshake(tcp, self.url, self.pin, ws::builtin_roots())
            .await
            .map_err(|refused| refused.failure)
    }
}

/// Opens a WebSocket target on the session's dial socket: the WebSocket, and a Proxmox console's
/// ticket (`terminal`: `termproxy`'s, else `vncproxy`'s).
pub(crate) async fn open(
    dial: std::os::fd::OwnedFd,
    transport: &WebSocketTransport,
    terminal: bool,
) -> Result<(ws::Ws<tokio::net::TcpStream>, Option<Ticket>), Failure> {
    let (tcp, dialer) = Dialer::target(dial).await?;
    let Some((url, console)) = console_of(transport) else {
        let _ = tcp.set_nodelay(true);
        return Ok((ws::open(tcp, transport).await?, None));
    };
    // A container's screen over VNC is vncterm's, whose sign-in this RFB client doesn't speak:
    // the inventory refuses such a target, and this is for one it didn't check (a sandbox's).
    if !terminal && console.guest == salsa_ipc::ws::ProxmoxGuest::Lxc {
        return Err(fail(
            FailCode::TargetUnsupported,
            format!(
                "{}'s console opens as a terminal, on an ssh target: Proxmox serves a \
                 container's screen over VNC with a sign-in Salsa doesn't speak",
                console.guest_name()
            ),
        ));
    }
    let mut dials = Dials {
        first: Some(tcp),
        dialer,
        url: &url,
        pin: transport.cert_sha256,
    };
    let started = Instant::now();
    let asked = crate::pause::timeout(
        ws::OPEN_TIMEOUT,
        ticket(&mut dials, &url, &transport.headers, &console, terminal),
    )
    .await
    .unwrap_or_else(|_| {
        Err(fail(
            FailCode::TargetUnreachable,
            format!(
                "Proxmox at {} took more than {}s to answer for {}'s console",
                url.host_header(),
                ws::OPEN_TIMEOUT.as_secs(),
                console.guest_name()
            ),
        ))
    });
    let (host, node, guest) = (url.host.as_str(), console.node.as_str(), console.guest);
    let proxy = if terminal { "termproxy" } else { "vncproxy" };
    let ticket = match asked {
        Ok(ticket) => ticket,
        Err(failure) => {
            tracing::info!(
                host,
                node,
                guest = guest.as_str(),
                vmid = console.vmid,
                proxy,
                error = %failure.1,
                "proxmox refused"
            );
            return Err(failure);
        }
    };
    tracing::info!(
        host,
        node,
        guest = guest.as_str(),
        vmid = console.vmid,
        proxy,
        ms = started.elapsed().as_millis() as u64,
        "proxmox ticket"
    );
    let socket = ws::open(
        dials.tcp().await?,
        &ticket.socket(transport, &url, &console),
    )
    .await?;
    Ok((socket, Some(ticket)))
}

/// The failure of `guest`'s console whose stream ended, with `detail`, before it showed anything.
/// Proxmox gives a ticket for a guest that isn't running, and then only ends the console's
/// stream: a token that may read the guest's status is told before that ([`ticket`]).
pub(crate) fn ended_early(guest: &str, detail: &str) -> Failure {
    fail(
        FailCode::TargetUnreachable,
        salsa_ipc::proxmox(
            salsa_ipc::PROXMOX_REFUSED,
            &format!(
                "Proxmox ended {guest}'s console before it showed anything ({detail}): the \
                 guest isn't running, as a rule"
            ),
        ),
    )
}

/// Asks the API for `console`'s ticket, once its guest is seen running: the module's steps 1
/// and 2.
pub(crate) async fn ticket<C: Connect>(
    api: &mut C,
    url: &WsUrl,
    headers: &[WsHeader],
    console: &ProxmoxConsole,
    terminal: bool,
) -> Result<Ticket, Failure> {
    ws::check_values(headers)?;
    let guest = console.guest_name();
    let status = call(
        api.connect().await?,
        url,
        headers,
        ("GET", &console.status_path(), None),
    )
    .await?;
    match status.status {
        200 => match status.data["status"].as_str() {
            Some("running") | None => {}
            Some(other) => {
                return Err(fail(
                    FailCode::TargetUnreachable,
                    salsa_ipc::proxmox(
                        salsa_ipc::PROXMOX_NOT_RUNNING,
                        &format!(
                            "{guest} on node {} is {}, not running: start it, then open its \
                             console again",
                            console.node,
                            printable(other)
                        ),
                    ),
                ));
            }
        },
        // The token may open the console (VM.Console) without reading the guest's status
        // (VM.Audit).
        403 => {}
        _ => return Err(status.refused(&format!("{guest}'s status"))),
    }
    // A VM's console over WebSocket is asked for as one; a terminal's always is.
    let form = if terminal { "" } else { "websocket=1" };
    let answer = call(
        api.connect().await?,
        url,
        headers,
        ("POST", &console.ticket_path(terminal), Some(form)),
    )
    .await?;
    if answer.status != 200 {
        return Err(answer.refused(&format!("{guest}'s console")));
    }
    let data = &answer.data;
    let port = match &data["port"] {
        serde_json::Value::String(port) => port.parse::<u16>().ok(),
        port => port.as_u64().and_then(|port| u16::try_from(port).ok()),
    };
    let text = |field: &str| data[field].as_str().filter(|text| !text.is_empty());
    let (Some(port), Some(ticket)) = (port.filter(|&port| port != 0), text("ticket")) else {
        return Err(fail(
            FailCode::TargetUnreachable,
            format!("Proxmox's answer for {guest}'s console has no port or no ticket"),
        ));
    };
    Ok(Ticket {
        port,
        ticket: Secret::new(ticket.as_bytes().to_vec()),
        password: text("password").map(|password| Secret::new(password.as_bytes().to_vec())),
        user: text("user").unwrap_or_default().to_owned(),
        guest,
    })
}

/// An answer of the API: its status, Proxmox's words for it, and its JSON's `data`.
struct Answer {
    status: u16,
    reason: String,
    data: serde_json::Value,
}

impl Answer {
    /// The failure of a call that asked for `what`.
    fn refused(&self, what: &str) -> Failure {
        let Self { status, reason, .. } = self;
        match status {
            401 => fail(
                FailCode::AuthFailed,
                salsa_ipc::proxmox(
                    salsa_ipc::PROXMOX_TOKEN,
                    &format!(
                        "Proxmox refused the target's API token (HTTP 401 {reason}): the vault \
                         secret of its Authorization header holds \
                         PVEAPIToken=USER@REALM!TOKENID=SECRET"
                    ),
                ),
            ),
            403 => fail(
                FailCode::AuthFailed,
                salsa_ipc::proxmox(
                    salsa_ipc::PROXMOX_TOKEN,
                    &format!("Proxmox refused the target's API token {what} (HTTP 403 {reason})"),
                ),
            ),
            _ => fail(
                FailCode::TargetUnreachable,
                salsa_ipc::proxmox(
                    salsa_ipc::PROXMOX_REFUSED,
                    &format!("Proxmox didn't give {what}: HTTP {status} {reason}"),
                ),
            ),
        }
    }
}

/// `text` for a message: at most 200 characters, none of them a control character.
fn printable(text: &str) -> String {
    text.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect()
}

/// One call of the API on `stream`, which the server closes after it: `METHOD PATH`, with a
/// form for a `POST`. Header values are secret: the request is never logged.
async fn call<S>(
    mut stream: S,
    url: &WsUrl,
    headers: &[WsHeader],
    (method, path, form): (&str, &str, Option<&str>),
) -> Result<Answer, Failure>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let unreachable = |why: String| {
        fail(
            FailCode::TargetUnreachable,
            format!("https://{}{path}: {why}", url.host_header()),
        )
    };
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {}\r\nAccept: application/json\r\n\
         Connection: close\r\n",
        url.host_header(),
        ws::user_agent()
    )
    .into_bytes();
    if let Some(form) = form {
        request.extend_from_slice(
            format!(
                "Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n",
                form.len()
            )
            .as_bytes(),
        );
    }
    for header in headers {
        request.extend_from_slice(header.name.as_bytes());
        request.extend_from_slice(b": ");
        request.extend_from_slice(header.value.expose());
        request.extend_from_slice(b"\r\n");
    }
    request.extend_from_slice(b"\r\n");
    request.extend_from_slice(form.unwrap_or_default().as_bytes());
    let written = stream.write_all(&request).await;
    zeroize::Zeroize::zeroize(&mut request);
    let sent = match written {
        Ok(()) => stream.flush().await,
        Err(e) => Err(e),
    };
    sent.map_err(|e| unreachable(format!("sending the request: {e}")))?;
    // The answer: its head, then the body its Content-Length counts, or all there is.
    let mut buf = Vec::with_capacity(4096);
    let (head_end, body_end) = loop {
        let head_end = buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4);
        let length = head_end.and_then(|end| content_length(&buf[..end]));
        if let (Some(head_end), Some(length)) = (head_end, length)
            && buf.len() >= head_end.saturating_add(length)
        {
            break (head_end, head_end + length);
        }
        if buf.len() > MAX_ANSWER {
            return Err(unreachable(format!(
                "the answer is longer than {MAX_ANSWER} bytes"
            )));
        }
        let mut chunk = [0u8; 4096];
        match stream.read(&mut chunk).await {
            // A TLS server that closes without a close_notify still gave its answer.
            Ok(0) | Err(_) if head_end.is_some() => break (head_end.unwrap_or(0), buf.len()),
            Ok(0) => return Err(unreachable("the server closed before answering".into())),
            Err(e) => return Err(unreachable(format!("reading the answer: {e}"))),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]);
    let status_line = head.split("\r\n").next().unwrap_or_default();
    let (status, phrase) = status_line
        .strip_prefix("HTTP/1.1 ")
        .or_else(|| status_line.strip_prefix("HTTP/1.0 "))
        .and_then(|rest| Some((rest.get(..3)?.parse::<u16>().ok()?, rest.get(3..)?)))
        .ok_or_else(|| unreachable("the server's answer isn't HTTP".into()))?;
    let json: serde_json::Value =
        serde_json::from_slice(&buf[head_end..body_end]).unwrap_or_default();
    let reason = match json["message"].as_str() {
        Some(message) => printable(message),
        None => printable(phrase),
    };
    Ok(Answer {
        status,
        reason,
        data: json["data"].clone(),
    })
}

/// The `Content-Length` of an answer's head.
fn content_length(head: &[u8]) -> Option<usize> {
    String::from_utf8_lossy(head)
        .split("\r\n")
        .skip(1)
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().ok())?
        })
}

/// The bytes that send `input` to a terminal: `0:LEN:DATA`, at most [`MAX_INPUT`] at a time.
fn input_messages(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() + 8);
    for piece in input.chunks(MAX_INPUT) {
        out.extend_from_slice(format!("0:{}:", piece.len()).as_bytes());
        out.extend_from_slice(piece);
    }
    out
}

/// The bytes that give a terminal its size: `1:COLS:ROWS:`.
fn resize_message(cols: u16, rows: u16) -> Vec<u8> {
    format!("1:{cols}:{rows}:").into_bytes()
}

/// Sends a terminal's ticket on `stream`, and reads its `OK`: what came after it is output.
async fn login<S>(stream: &mut S, ticket: Ticket, guest: &str) -> Result<Vec<u8>, Failure>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let closed = |why: &str| ended_early(guest, why);
    let mut line = ticket.login();
    drop(ticket);
    let written = stream.write_all(&line).await;
    zeroize::Zeroize::zeroize(&mut line);
    written.map_err(|_| closed("it took no ticket"))?;
    let mut answer = Vec::new();
    while answer.len() < 2 {
        let mut chunk = [0u8; 1024];
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return Err(closed("it didn't accept the ticket")),
            Ok(n) => answer.extend_from_slice(&chunk[..n]),
        }
    }
    match answer.strip_prefix(b"OK") {
        Some(output) => Ok(output.to_vec()),
        None => Err(fail(
            FailCode::TargetProtocol,
            format!("Proxmox answered {guest}'s console ticket with something other than OK"),
        )),
    }
}

/// What a terminal session on a console holds, as `crate::session`'s arguments.
pub(crate) struct Session {
    pub(crate) recorder: Option<Recorder>,
    pub(crate) out: std::sync::mpsc::Sender<FromAdapter>,
    pub(crate) input: mpsc::UnboundedReceiver<SshInput>,
    pub(crate) engine: std::sync::mpsc::Sender<EngineMsg>,
    pub(crate) backlog: Arc<engine::Backlog>,
    pub(crate) control: mpsc::Receiver<Control>,
    pub(crate) files: mpsc::UnboundedReceiver<files::Step>,
}

/// Runs a terminal session on a console's `termproxy` to its end, as `crate::session` runs one
/// on an SSH channel: the ticket, the WebSocket, the login, then the console's bytes to the
/// engine and the engine's to the console.
pub(crate) async fn terminal(
    id: &str,
    dial: std::os::fd::OwnedFd,
    transport: WebSocketTransport,
    console: &ProxmoxConsole,
    (cols, rows): (u16, u16),
    session: Session,
) -> anyhow::Result<()> {
    let Session {
        recorder,
        out,
        mut input,
        engine,
        backlog,
        mut control,
        files,
    } = session;
    let terminal = Terminal {
        id,
        recorder: recorder.clone(),
        out: out.clone(),
        engine,
        backlog,
    };
    let guest = console.guest_name();
    let opening = async {
        let (socket, ticket) = open(dial, &transport, true).await?;
        // The header values zeroize here.
        drop(transport);
        let link = ws::spawn_relay(socket)?;
        let internal =
            |e: std::io::Error| fail(FailCode::Internal, format!("the WebSocket's socket: {e}"));
        link.local.set_nonblocking(true).map_err(internal)?;
        let mut stream = tokio::net::UnixStream::from_std(link.local).map_err(internal)?;
        let ticket = ticket.expect("a console's open has its ticket");
        let logged_in = crate::pause::timeout(LOGIN_TIMEOUT, login(&mut stream, ticket, &guest))
            .await
            .unwrap_or_else(|_| {
                Err(fail(
                    FailCode::TargetUnreachable,
                    format!(
                        "Proxmox took more than {}s to accept {guest}'s console ticket",
                        LOGIN_TIMEOUT.as_secs()
                    ),
                ))
            });
        let output = logged_in.map_err(|failure| ws::relayed(Some(&link.failure), failure))?;
        Ok::<_, Failure>((stream, output))
    };
    let opened = tokio::select! {
        opened = opening => opened,
        _ = control.recv() => {
            terminal.stopped();
            return Ok(());
        }
    };
    let (stream, output) = match opened {
        Ok(opened) => opened,
        Err(failure) => {
            terminal.open_failed(failure);
            return Ok(());
        }
    };
    tracing::debug!(session = %id, node = %console.node, vmid = console.vmid, "session open");
    if !terminal.opened() {
        return Ok(());
    }
    // A console moves no files: each transfer is refused.
    let (files_stop, files_stopped) = tokio::sync::watch::channel(false);
    let transfers = tokio::spawn(files::serve(
        Err("a Proxmox console moves no files"),
        files,
        out,
        recorder,
        files_stopped,
    ));
    let (mut read, mut write) = stream.into_split();
    tokio::spawn(async move {
        // The console's terminal takes the session's size first.
        let mut next = Some(SshInput::Resize { cols, rows });
        loop {
            let bytes = match next.take() {
                Some(SshInput::Data(data)) => input_messages(&data),
                Some(SshInput::Resize { cols, rows }) => resize_message(cols, rows),
                None => b"2".to_vec(),
            };
            if write.write_all(&bytes).await.is_err() {
                break;
            }
            next = match tokio::time::timeout(PING, input.recv()).await {
                Ok(Some(input)) => Some(input),
                Ok(None) => break,
                Err(_) => None,
            };
        }
    });
    let mut data = output;
    let stopped = loop {
        if !data.is_empty() && !terminal.output(data, &mut control).await {
            break true;
        }
        let mut chunk = vec![0u8; 32 * 1024];
        let n = tokio::select! {
            n = read.read(&mut chunk) => n,
            _ = control.recv() => break true,
        };
        match n {
            Ok(0) | Err(_) => break false,
            Ok(n) => {
                chunk.truncate(n);
                data = chunk;
            }
        }
    };
    if stopped {
        terminal.stopped();
    } else {
        tracing::info!(session = %id, "the console closed");
        terminal.closed(None, None);
    }
    let _ = files_stop.send(true);
    let _ = tokio::time::timeout(crate::SHUTDOWN_TIMEOUT, transfers).await;
    Ok(())
}

#[cfg(test)]
mod tests;
