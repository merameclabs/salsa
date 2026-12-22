//! `salsa-dev testenv delay`: a TCP relay that makes a host slow, for testing races (an answer
//! that arrives after the form changed, two requests in flight). Each connection it accepts is
//! held: for its first `ms` milliseconds nothing passes either way (what the client sends waits in
//! the socket), then it connects to `--to` and relays both directions' bytes untouched. A `--to`
//! that refuses closes the client's connection then, so a refusal is late too.
//!
//! Its log has a JSON line per closed connection, `{"at", "connected", "bytes_up", "bytes_down"}`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::json;
use tokio::net::{TcpListener, TcpStream};

/// A running relay.
pub struct Delay {
    pub addr: SocketAddr,
    pub to: String,
    pub ms: u64,
    pub log_file: PathBuf,
    pub dir: tempfile::TempDir,
}

impl Delay {
    /// `{"port", "addr", "to", "ms", "log_file", "pid", "dir"}`.
    pub fn info_json(&self) -> serde_json::Value {
        json!({
            "port": self.addr.port(),
            "addr": self.addr.to_string(),
            "to": self.to,
            "ms": self.ms,
            "log_file": self.log_file,
            "pid": std::process::id(),
            "dir": self.dir.path(),
        })
    }
}

/// Starts a relay on `listen` to `to` (HOST:PORT) that holds each connection `ms` milliseconds.
pub async fn start(listen: SocketAddr, to: String, ms: u64) -> Result<Delay> {
    let listener = TcpListener::bind(listen)
        .await
        .with_context(|| format!("listening on {listen}"))?;
    let addr = listener.local_addr()?;
    let dir = tempfile::Builder::new()
        .prefix("salsa-delay-")
        .tempdir()
        .context("its directory")?;
    let log_file = dir.path().join("delay.log");
    let log = Arc::new(Mutex::new(std::fs::File::create(&log_file)?));
    let target = to.clone();
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let (to, log) = (target.clone(), log.clone());
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(ms)).await;
                let (mut connected, mut up, mut down) = (false, 0, 0);
                if let Ok(mut inner) = TcpStream::connect(&to).await {
                    connected = true;
                    let _ = inner.set_nodelay(true);
                    let _ = client.set_nodelay(true);
                    if let Ok((u, d)) = tokio::io::copy_bidirectional(&mut client, &mut inner).await
                    {
                        (up, down) = (u, d);
                    }
                }
                drop(client);
                let line = json!({"at": crate::wsproxy::at(), "connected": connected, "bytes_up": up, "bytes_down": down});
                let mut file = log.lock().unwrap_or_else(|e| e.into_inner());
                let _ = crate::write_line(&mut *file, line);
            });
        }
    });
    Ok(Delay {
        addr,
        to,
        ms,
        log_file,
        dir,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const LOCAL: &str = "127.0.0.1:0";

    /// An echo server's address.
    async fn echo() -> SocketAddr {
        let listener = TcpListener::bind(LOCAL).await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let (mut r, mut w) = s.split();
                    let _ = tokio::io::copy(&mut r, &mut w).await;
                });
            }
        });
        addr
    }

    #[tokio::test]
    async fn holds_the_first_bytes_then_relays_untouched() {
        let to = echo().await;
        let relay = start(LOCAL.parse().unwrap(), to.to_string(), 300)
            .await
            .unwrap();
        let started = Instant::now();
        let mut c = TcpStream::connect(relay.addr).await.unwrap();
        c.write_all(b"ping").await.unwrap();
        let mut buf = [0u8; 4];
        c.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"ping");
        assert!(
            started.elapsed() >= Duration::from_millis(300),
            "{:?}",
            started.elapsed()
        );
        // Once connected, it is a plain relay: the next bytes aren't held again.
        c.write_all(b"pong").await.unwrap();
        c.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"pong");
        drop(c);
        let info = relay.info_json();
        assert_eq!(info["to"], to.to_string());
        assert_eq!(info["ms"], 300);
        assert_eq!(info["port"], relay.addr.port());
    }

    #[tokio::test]
    async fn a_refusing_host_is_closed_late_and_logged() {
        // A port nothing listens on: bind one, then free it.
        let closed = TcpListener::bind(LOCAL)
            .await
            .unwrap()
            .local_addr()
            .unwrap();
        let relay = start(LOCAL.parse().unwrap(), closed.to_string(), 200)
            .await
            .unwrap();
        let started = Instant::now();
        let mut c = TcpStream::connect(relay.addr).await.unwrap();
        let mut buf = [0u8; 1];
        let n = c.read(&mut buf).await.unwrap_or(0);
        assert_eq!(n, 0);
        assert!(
            started.elapsed() >= Duration::from_millis(200),
            "{:?}",
            started.elapsed()
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        let log = loop {
            let text = std::fs::read_to_string(&relay.log_file).unwrap();
            if !text.is_empty() || Instant::now() > deadline {
                break text;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        let line: serde_json::Value = serde_json::from_str(log.trim()).unwrap();
        assert_eq!(line["connected"], false);
        assert_eq!(line["bytes_up"], 0);
    }
}
