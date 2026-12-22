//! `salsa healthcheck`: whether `salsa serve` answers on this machine, for a
//! container runtime's health check (the image's `HEALTHCHECK`).
//!
//! It asks `GET /healthz` over plain HTTP, and over TLS when the server speaks TLS: the image's
//! command serves either, by its public URL. The certificate isn't checked: the address is the
//! container's own, and the question is whether the server answers, not who it is.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::process::ExitCode;
use std::time::Duration;

/// How long each try may take: to connect, and then each read and write.
const TIMEOUT: Duration = Duration::from_secs(3);

#[derive(clap::Args)]
pub(crate) struct HealthcheckArgs {
    /// The address salsa serve listens on, as this machine reaches it.
    #[arg(long, value_name = "ADDR", default_value = "127.0.0.1:8443")]
    addr: SocketAddr,
}

pub(crate) fn healthcheck(args: &HealthcheckArgs) -> ExitCode {
    match check(args.addr) {
        Ok(scheme) => {
            println!(
                "salsa healthcheck: {scheme}://{}/healthz answers 200",
                args.addr
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("salsa healthcheck: {e}");
            ExitCode::FAILURE
        }
    }
}

const REQUEST: &[u8] = b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";

/// The scheme that answered 200, or why none did.
fn check(addr: SocketAddr) -> Result<&'static str, String> {
    let connect = || {
        let tcp = TcpStream::connect_timeout(&addr, TIMEOUT)
            .map_err(|e| format!("connecting to {addr}: {e}"))?;
        tcp.set_read_timeout(Some(TIMEOUT))
            .and_then(|()| tcp.set_write_timeout(Some(TIMEOUT)))
            .map_err(|e| format!("{addr}: {e}"))?;
        Ok::<_, String>(tcp)
    };
    // Plain HTTP first: a TLS server answers it with no status line, and then TLS is asked.
    let mut tcp = connect()?;
    if let Some(status) = status(&mut tcp) {
        return ok(status, "http", addr);
    }
    let config = salsa_edge::link_tls().map_err(|e| format!("{e:#}"))?;
    let name = rustls::pki_types::ServerName::try_from("localhost").map_err(|e| e.to_string())?;
    let conn = rustls::ClientConnection::new(std::sync::Arc::new(config), name)
        .map_err(|e| e.to_string())?;
    let mut tls = rustls::StreamOwned::new(conn, connect()?);
    match status(&mut tls) {
        Some(status) => ok(status, "https", addr),
        None => Err(format!(
            "{addr} answers neither HTTP nor HTTPS with a status line"
        )),
    }
}

fn ok(status: u16, scheme: &'static str, addr: SocketAddr) -> Result<&'static str, String> {
    if status == 200 {
        Ok(scheme)
    } else {
        Err(format!("{scheme}://{addr}/healthz answers {status}"))
    }
}

/// Sends the request, and reads the response's status code: `None` when what comes back (or
/// fails) isn't an HTTP status line.
fn status(stream: &mut (impl Read + Write)) -> Option<u16> {
    stream.write_all(REQUEST).ok()?;
    stream.flush().ok()?;
    let mut head = Vec::new();
    let mut buf = [0u8; 256];
    while !head.contains(&b'\n') && head.len() < 1024 {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => head.extend_from_slice(&buf[..n]),
        }
    }
    status_code(&head)
}

/// `HTTP/1.x NNN …`'s NNN.
fn status_code(head: &[u8]) -> Option<u16> {
    let line = head.split(|&b| b == b'\n').next()?;
    let line = std::str::from_utf8(line).ok()?;
    let mut words = line.split_whitespace();
    words.next()?.starts_with("HTTP/1.").then_some(())?;
    words.next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_status_line() {
        assert_eq!(
            status_code(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n"),
            Some(200)
        );
        assert_eq!(
            status_code(b"HTTP/1.0 503 Service Unavailable\r\n"),
            Some(503)
        );
        assert_eq!(status_code(b"\x15\x03\x03\x00\x02\x02\x32"), None);
        assert_eq!(status_code(b""), None);
        assert_eq!(status_code(b"SSH-2.0-OpenSSH\r\n"), None);
    }

    /// A plain HTTP server that answers 200, and one that answers 503: the check says which.
    #[test]
    fn asks_healthz_over_plain_http() {
        let serve = |answer: &'static [u8]| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            std::thread::spawn(move || {
                let (mut tcp, _) = listener.accept().unwrap();
                let mut request = [0u8; 512];
                let n = tcp.read(&mut request).unwrap();
                assert!(request[..n].starts_with(b"GET /healthz HTTP/1.1\r\n"));
                tcp.write_all(answer).unwrap();
            });
            addr
        };
        let up = serve(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok");
        assert_eq!(check(up), Ok("http"));
        let draining = serve(b"HTTP/1.1 503 Service Unavailable\r\n\r\n");
        assert_eq!(
            check(draining),
            Err(format!("http://{draining}/healthz answers 503"))
        );
        // Nothing listening.
        let gone = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap()
        };
        assert!(
            check(gone)
                .unwrap_err()
                .starts_with(&format!("connecting to {gone}"))
        );
    }
}
