//! Proxmox consoles' ticket flows and terminal framing, against an in-test stand-in of the API:
//! each call is a connection of its own, which the stand-in answers with the next of the answers
//! it was given, as the real API's were read from a Proxmox VE 8.4 (the item's lab check).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use salsa_ipc::{FailCode, Secret, WsHeader};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

use super::*;

const TOKEN: &str = "PVEAPIToken=root@pam!salsa=6f6a2c1e-0000-4000-8000-0123456789ab";
const VM: &str = "wss://pve.test:8006/api2/json/nodes/pve/qemu/100/vncwebsocket";
const CT: &str = "wss://pve.test:8006/api2/json/nodes/pve/lxc/101/vncwebsocket";

fn target(url: &str) -> (WsUrl, ProxmoxConsole, Vec<WsHeader>) {
    let url = salsa_ipc::ws::parse_wss(url).unwrap();
    let console = ProxmoxConsole::of(&url).unwrap();
    let headers = vec![WsHeader {
        name: "Authorization".into(),
        value: Secret::new(TOKEN.as_bytes().to_vec()),
    }];
    (url, console, headers)
}

/// An answer as Proxmox writes one: the status line's reason is its message, and so is the
/// JSON's `message`, when it has a body.
fn answer(status: &str, body: &str) -> String {
    if body.is_empty() {
        return format!("HTTP/1.1 {status}\r\nConnection: close\r\n\r\n");
    }
    format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\
         Content-Type: application/json;charset=UTF-8\r\n\r\n{body}",
        body.len()
    )
}

fn running() -> String {
    answer(
        "200 OK",
        r#"{"data":{"status":"running","qmpstatus":"running","vmid":100,"name":"salsa-vm"}}"#,
    )
}

/// The stand-in: each connection reads one request whole, keeps it, and writes the next answer.
#[derive(Default)]
struct Api {
    answers: VecDeque<String>,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Api {
    fn answering(answers: impl IntoIterator<Item = String>) -> Self {
        Self {
            answers: answers.into_iter().collect(),
            requests: Arc::default(),
        }
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl Connect for Api {
    type Stream = DuplexStream;

    async fn connect(&mut self) -> Result<DuplexStream, Failure> {
        let answer = self.answers.pop_front().expect("a call the test expects");
        let (client, mut server) = tokio::io::duplex(1 << 17);
        let requests = self.requests.clone();
        tokio::spawn(async move {
            let mut request = Vec::new();
            let whole = |request: &[u8]| {
                let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") else {
                    return false;
                };
                request.len() >= end + 4 + content_length(&request[..end + 4]).unwrap_or(0)
            };
            while !whole(&request) {
                let mut chunk = [0u8; 1024];
                let n = server.read(&mut chunk).await.unwrap();
                assert_ne!(n, 0, "the request ended early");
                request.extend_from_slice(&chunk[..n]);
            }
            requests
                .lock()
                .unwrap()
                .push(String::from_utf8(request).unwrap());
            server.write_all(answer.as_bytes()).await.unwrap();
        });
        Ok(client)
    }
}

/// The ticket of a call that the stand-in answers with `answers`, and what it was asked.
async fn asked(
    url: &str,
    terminal: bool,
    answers: impl IntoIterator<Item = String>,
) -> (Result<Ticket, Failure>, Vec<String>) {
    let (url, console, headers) = target(url);
    let mut api = Api::answering(answers);
    let ticket = ticket(&mut api, &url, &headers, &console, terminal).await;
    assert!(api.answers.is_empty(), "an answer nothing asked for");
    (ticket, api.requests())
}

fn refusal(asked: Result<Ticket, Failure>) -> Failure {
    match asked {
        Ok(_) => panic!("a ticket, where a refusal was expected"),
        Err(failure) => failure,
    }
}

/// A VM's console: its status, then `vncproxy` asked for a WebSocket, each a request of its own
/// with the target's Authorization; the VNC password is the answer's, else the ticket.
#[tokio::test]
async fn a_vms_ticket_is_vncproxys_asked_once_the_vm_is_seen_running() {
    let granted = answer(
        "200 OK",
        r#"{"data":{"port":"5900","upid":"UPID:pve:00004407:0000A667:6B1D2120:vncproxy:100:root@pam!salsa:","ticket":"PVEVNC:6B1D2120::abc+/==","user":"root@pam!salsa","password":"6VA@SK=W","cert":"-----BEGIN CERTIFICATE-----\n"}}"#,
    );
    let (ticket, requests) = asked(VM, false, [running(), granted]).await;
    let ticket = ticket.unwrap();
    let agent = ws::user_agent();
    assert_eq!(
        requests,
        [
            format!(
                "GET /api2/json/nodes/pve/qemu/100/status/current HTTP/1.1\r\n\
                 Host: pve.test:8006\r\nUser-Agent: {agent}\r\nAccept: application/json\r\n\
                 Connection: close\r\nAuthorization: {TOKEN}\r\n\r\n"
            ),
            format!(
                "POST /api2/json/nodes/pve/qemu/100/vncproxy HTTP/1.1\r\n\
                 Host: pve.test:8006\r\nUser-Agent: {agent}\r\nAccept: application/json\r\n\
                 Connection: close\r\nContent-Type: application/x-www-form-urlencoded\r\n\
                 Content-Length: 11\r\nAuthorization: {TOKEN}\r\n\r\nwebsocket=1"
            ),
        ]
    );
    assert_eq!(ticket.port, 5900);
    assert_eq!(ticket.user, "root@pam!salsa");
    // The WebSocket is the target's own, with the ticket's port and the ticket, escaped whole.
    let (url, console, headers) = target(VM);
    let transport = WebSocketTransport {
        url: url.url(),
        headers,
        cert_sha256: Some([7; 32]),
    };
    let socket = ticket.socket(&transport, &url, &console);
    assert_eq!(
        socket.url,
        format!("{VM}?port=5900&vncticket=PVEVNC%3A6B1D2120%3A%3Aabc%2B%2F%3D%3D")
    );
    assert_eq!(
        (socket.headers, socket.cert_sha256),
        (transport.headers.clone(), Some([7; 32]))
    );
    assert_eq!(ticket.vnc_password().expose(), b"6VA@SK=W");
    // A Proxmox that names no password of its own took the ticket as the VNC password; its port
    // may be a number.
    let granted = answer(
        "200 OK",
        r#"{"data":{"port":5901,"ticket":"PVEVNC:1::t","user":"root@pam!salsa"}}"#,
    );
    let (ticket, _) = asked(VM, false, [running(), granted]).await;
    let ticket = ticket.unwrap();
    assert_eq!(ticket.port, 5901);
    assert_eq!(ticket.vnc_password().expose(), b"PVEVNC:1::t");
}

/// A container's terminal: `termproxy`, with an empty form; its login is the answer's user and
/// ticket.
#[tokio::test]
async fn a_terminals_ticket_is_termproxys() {
    let granted = answer(
        "200 OK",
        r#"{"data":{"upid":"UPID:pve:1:2:3:vncproxy:101:root@pam!salsa:","port":"5902","user":"root@pam!salsa","ticket":"PVEVNC:6B1D2143::xyz"}}"#,
    );
    let (ticket, requests) = asked(CT, true, [running(), granted]).await;
    let ticket = ticket.unwrap();
    assert!(
        requests[0].starts_with("GET /api2/json/nodes/pve/lxc/101/status/current HTTP/1.1\r\n"),
        "{requests:?}"
    );
    assert!(
        requests[1].starts_with("POST /api2/json/nodes/pve/lxc/101/termproxy HTTP/1.1\r\n")
            && requests[1].contains("\r\nContent-Length: 0\r\n")
            && requests[1].ends_with("\r\n\r\n"),
        "{requests:?}"
    );
    assert_eq!(ticket.port, 5902);
    assert_eq!(ticket.login(), b"root@pam!salsa:PVEVNC:6B1D2143::xyz\n");
}

/// Proxmox gives a stopped guest's console a ticket, and then only ends its stream: the status
/// says why first, and no ticket is asked for.
#[tokio::test]
async fn a_guest_that_isnt_running_fails_with_that_reason_before_any_ticket() {
    let stopped = answer(
        "200 OK",
        r#"{"data":{"status":"stopped","qmpstatus":"stopped","vmid":100}}"#,
    );
    let (ticket, requests) = asked(VM, false, [stopped]).await;
    let (code, message) = refusal(ticket);
    assert_eq!(code, FailCode::TargetUnreachable);
    assert_eq!(
        message,
        "proxmox_not_running: VM 100 on node pve is stopped, not running: start it, then open \
         its console again"
    );
    assert_eq!(
        salsa_ipc::failure_why(code, &message),
        Some("proxmox_not_running")
    );
    assert_eq!(requests.len(), 1);
    let (ticket, _) = asked(
        CT,
        true,
        [answer("200 OK", r#"{"data":{"status":"stopped"}}"#)],
    )
    .await;
    assert!(
        refusal(ticket)
            .1
            .starts_with("proxmox_not_running: container 101 on node pve is stopped")
    );
}

/// A token Proxmox doesn't know is refused at the first call, in Proxmox's words; one that may
/// not open the console, at the ticket. A token that may open it without reading the guest's
/// status still gets its ticket.
#[tokio::test]
async fn a_refused_token_fails_auth_with_proxmoxs_words() {
    let (ticket, requests) = asked(VM, false, [answer("401 Authentication failed!", "")]).await;
    let (code, message) = refusal(ticket);
    assert_eq!(code, FailCode::AuthFailed);
    assert_eq!(
        message,
        "proxmox_token: Proxmox refused the target's API token (HTTP 401 Authentication \
         failed!): the vault secret of its Authorization header holds \
         PVEAPIToken=USER@REALM!TOKENID=SECRET"
    );
    assert_eq!(
        salsa_ipc::failure_why(code, &message),
        Some("proxmox_token")
    );
    assert_eq!(requests.len(), 1);
    // The message never has the token.
    assert!(!message.contains("6f6a2c1e"), "{message}");

    let forbidden = || {
        answer(
            "403 Permission check failed (/vms/100, VM.Console)",
            r#"{"data":null,"message":"Permission check failed (/vms/100, VM.Console)\n"}"#,
        )
    };
    let (ticket, requests) = asked(VM, false, [forbidden(), forbidden()]).await;
    let (code, message) = refusal(ticket);
    assert_eq!(code, FailCode::AuthFailed);
    assert_eq!(
        message,
        "proxmox_token: Proxmox refused the target's API token VM 100's console (HTTP 403 \
         Permission check failed (/vms/100, VM.Console))"
    );
    assert_eq!(requests.len(), 2, "the status's 403 went on to the ticket");

    let granted = answer(
        "200 OK",
        r#"{"data":{"port":"5900","ticket":"PVEVNC:1::t","user":"u@pve!t"}}"#,
    );
    let (ticket, _) = asked(VM, false, [forbidden(), granted]).await;
    assert_eq!(ticket.unwrap().port, 5900);
}

/// Anything else Proxmox refuses is the target's, with Proxmox's message: the JSON's, else the
/// status line's, with no control character and at most 200 characters.
#[tokio::test]
async fn another_refusal_carries_proxmoxs_message() {
    let missing = answer(
        "500 Configuration file 'nodes/pve/qemu-server/100.conf' does not exist",
        r#"{"message":"Configuration file 'nodes/pve/qemu-server/100.conf' does not exist\n","data":null}"#,
    );
    let (ticket, _) = asked(VM, false, [missing.clone()]).await;
    let (code, message) = refusal(ticket);
    assert_eq!(code, FailCode::TargetUnreachable);
    assert_eq!(
        message,
        "proxmox_refused: Proxmox didn't give VM 100's status: HTTP 500 Configuration file \
         'nodes/pve/qemu-server/100.conf' does not exist"
    );
    assert_eq!(
        salsa_ipc::failure_why(code, &message),
        Some("proxmox_refused")
    );
    // At the ticket, it is the console that wasn't given.
    let (ticket, _) = asked(VM, false, [running(), missing]).await;
    assert!(
        refusal(ticket)
            .1
            .starts_with("proxmox_refused: Proxmox didn't give VM 100's console: HTTP 500 ")
    );
    // The status line's words alone, cut and cleaned.
    let long = format!("596 {}\u{1b}[31m", "x".repeat(400));
    let (ticket, _) = asked(VM, false, [answer(&long, "")]).await;
    let (_, message) = refusal(ticket);
    assert!(
        message.ends_with(&format!("HTTP 596 {}", "x".repeat(200))),
        "{message}"
    );
}

/// An answer that isn't the API's fails the open as unreachable: no HTTP, no end, no ticket in
/// it, or more than the adapter reads.
#[tokio::test]
async fn an_answer_that_isnt_the_apis_is_unreachable() {
    for (answers, said) in [
        (vec!["SSH-2.0-OpenSSH_9.6\r\n\r\n".to_owned()], "isn't HTTP"),
        (vec![String::new()], "closed before answering"),
        (
            vec![running(), answer("200 OK", r#"{"data":{"port":"5900"}}"#)],
            "no port or no ticket",
        ),
        (
            vec![
                running(),
                answer("200 OK", r#"{"data":{"port":"0","ticket":"t"}}"#),
            ],
            "no port or no ticket",
        ),
        (
            vec![running(), answer("200 OK", "<html>a proxy's page</html>")],
            "no port or no ticket",
        ),
        (
            vec![format!(
                "HTTP/1.1 200 OK\r\nContent-Length: 100000\r\n\r\n{}",
                "x".repeat(100_000)
            )],
            "longer than 65536 bytes",
        ),
    ] {
        let (ticket, _) = asked(VM, false, answers).await;
        let (code, message) = refusal(ticket);
        assert_eq!(code, FailCode::TargetUnreachable, "{message}");
        assert!(message.contains(said), "{message}");
    }
    // A body with no Content-Length is all there is until the server closes.
    let bare = "HTTP/1.1 200 OK\r\n\r\n{\"data\":{\"port\":\"5900\",\"ticket\":\"t\"}}".to_owned();
    let (ticket, _) = asked(VM, false, [running(), bare]).await;
    assert_eq!(ticket.unwrap().port, 5900);
}

/// A header value that can't go in a request is refused before anything is dialed.
#[tokio::test]
async fn a_header_value_that_isnt_printable_is_refused_before_any_call() {
    let (url, console, _) = target(VM);
    let headers = [WsHeader {
        name: "Authorization".into(),
        value: Secret::new(b"PVEAPIToken=a\r\nX-Evil: 1".to_vec()),
    }];
    let mut api = Api::default();
    let (code, _) = refusal(ticket(&mut api, &url, &headers, &console, false).await);
    assert_eq!(code, FailCode::AuthFailed);
    assert!(api.requests().is_empty());
}

/// `termproxy`'s framing: input as `0:LEN:DATA`, in pieces its buffer holds; a size as
/// `1:COLS:ROWS:`.
#[test]
fn a_terminals_input_and_size_are_termproxys_messages() {
    assert_eq!(input_messages(b"ls -l\r"), b"0:6:ls -l\r");
    assert_eq!(input_messages("é".as_bytes()), b"0:2:\xc3\xa9");
    assert_eq!(input_messages(b""), b"");
    let pasted = input_messages(&[b'a'; 2500]);
    let mut expected = Vec::new();
    for len in [1024, 1024, 452] {
        expected.extend_from_slice(format!("0:{len}:").as_bytes());
        expected.extend_from_slice(&vec![b'a'; len]);
    }
    assert_eq!(pasted, expected);
    assert_eq!(resize_message(128, 40), b"1:128:40:");
}

fn ticket_of(user: &str, ticket: &str) -> Ticket {
    Ticket {
        port: 5900,
        ticket: Secret::new(ticket.as_bytes().to_vec()),
        password: None,
        user: user.into(),
        guest: "container 101".into(),
    }
}

/// A terminal's login: `USER:TICKET\n`, answered `OK`; what follows it is the console's output.
/// A console that ends, or answers anything else, fails the open.
#[tokio::test]
async fn a_terminal_logs_in_with_its_ticket_and_waits_for_ok() {
    let (mut client, mut server) = tokio::io::duplex(4096);
    let served = tokio::spawn(async move {
        let mut line = Vec::new();
        while !line.ends_with(b"\n") {
            let mut b = [0u8; 1];
            server.read_exact(&mut b).await.unwrap();
            line.push(b[0]);
        }
        server.write_all(b"O").await.unwrap();
        server.write_all(b"K\r\nsalsa-ct login: ").await.unwrap();
        (line, server)
    });
    let output = login(
        &mut client,
        ticket_of("root@pam!salsa", "PVEVNC:1::t"),
        "container 101",
    )
    .await
    .unwrap();
    let (line, _server) = served.await.unwrap();
    assert_eq!(line, b"root@pam!salsa:PVEVNC:1::t\n");
    assert_eq!(output, b"\r\nsalsa-ct login: ");

    // The console's proxy ends without accepting the ticket.
    let (mut client, server) = tokio::io::duplex(4096);
    drop(server);
    let (code, message) = login(&mut client, ticket_of("u", "t"), "container 101")
        .await
        .unwrap_err();
    assert_eq!(code, FailCode::TargetUnreachable);
    assert!(
        message.starts_with(
            "proxmox_refused: Proxmox ended container 101's console before it showed anything (it "
        ) && message.ends_with("): the guest isn't running, as a rule"),
        "{message}"
    );
    assert_eq!(
        salsa_ipc::failure_why(code, &message),
        Some("proxmox_refused")
    );
    // A VM's screen that ends in the RFB handshake says the same, with what ended it.
    let (code, message) = ended_early(
        ticket_of("u", "t").guest(),
        "the VNC server closed the connection in the handshake",
    );
    assert_eq!(code, FailCode::TargetUnreachable);
    assert!(
        message.starts_with("proxmox_refused: Proxmox ended container 101's console before")
            && message.contains("(the VNC server closed the connection in the handshake)"),
        "{message}"
    );
    // Something that isn't termproxy answers.
    let (mut client, mut server) = tokio::io::duplex(4096);
    server.write_all(b"RFB 003.008\n").await.unwrap();
    let (code, _) = login(&mut client, ticket_of("u", "t"), "VM 100")
        .await
        .unwrap_err();
    assert_eq!(code, FailCode::TargetProtocol);
}

/// Only a guest's `vncwebsocket` with no query is a console: any other WebSocket target is
/// opened as it is.
#[test]
fn a_console_is_told_from_any_other_websocket_target_by_its_url() {
    let transport = |url: &str| WebSocketTransport {
        url: url.into(),
        headers: Vec::new(),
        cert_sha256: None,
    };
    let (_, console) = console_of(&transport(CT)).unwrap();
    assert_eq!(console.guest_name(), "container 101");
    assert!(console_of(&transport("wss://sbx.test/websockify")).is_none());
    assert!(console_of(&transport(&format!("{VM}?port=5900&vncticket=t"))).is_none());
}
