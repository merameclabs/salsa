//! `salsa-dev flood`: connections that never authenticate, from one address, to see what a
//! server's pre-auth caps do with them (`[pre_auth]`, `docs/guides/operator-upkeep.md`,
//! "Connections before sign-in"). Never shipped.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

use crate::client::{Client, Event, WebTransportOptions};

/// How long the server may keep what it took before this gives up on it.
const HOLD_MAX: Duration = Duration::from_secs(60);

#[derive(clap::Args, Debug)]
pub struct Args {
    /// The server's SWP URL, `wss://HOST:PORT/swp`, as its startup line prints it.
    #[arg(long, value_name = "URL")]
    pub swp: String,
    /// The address to send from: one of this host's own (any of 127.0.0.0/8 on loopback).
    #[arg(long, value_name = "IP")]
    pub from: IpAddr,
    /// TCP connections that never start TLS.
    #[arg(long, value_name = "N", default_value_t = 0)]
    pub tcp: usize,
    /// WebTransport sessions that never send `Hello`.
    #[arg(long, value_name = "N", default_value_t = 0)]
    pub quic: usize,
    /// The WebTransport certificate's SHA-256 (a ticket response's `cert_sha256`); without it any
    /// certificate is taken.
    #[arg(long, value_name = "HEX")]
    pub cert_sha256: Option<String>,
}

/// Opens `--quic` sessions, then `--tcp` connections, from `--from`, holds what the server took
/// until it closes them, and says what became of them: `{"from", "tcp": {"taken", "refused"},
/// "quic": {"taken", "refused", "error"}, "closed_after_s"}`. A refused TCP connection is one
/// the server closed within a second, before any byte; `error` is a refused session's; and
/// `closed_after_s` is when the last of those it took was closed, from the first opened. An error
/// if one is still open after a minute.
pub async fn run(args: &Args) -> Result<Value> {
    let addr: SocketAddr = args
        .swp
        .strip_prefix("wss://")
        .and_then(|rest| rest.split('/').next())
        .with_context(|| format!("{} isn't wss://HOST:PORT/swp", args.swp))?
        .parse()
        .context("the URL's host must be an IP address and port")?;
    let options = WebTransportOptions {
        pins: args.cert_sha256.iter().cloned().collect(),
        no_main_stream: true,
        local: Some(args.from),
        ..WebTransportOptions::default()
    };
    let insecure = args.cert_sha256.is_none();
    let started = tokio::time::Instant::now();
    let sessions = futures_util::future::join_all(
        (0..args.quic).map(|_| Client::connect_webtransport(&args.swp, insecure, &[], &options)),
    )
    .await;
    let mut quic_error = None;
    let mut held = Vec::new();
    for session in sessions {
        match session {
            Ok(client) => held.push(client),
            Err(e) => quic_error = Some(format!("{e:#}")),
        }
    }
    let quic_taken = held.len();
    let mut tcp = Vec::new();
    for _ in 0..args.tcp {
        let socket = match addr {
            SocketAddr::V4(_) => tokio::net::TcpSocket::new_v4()?,
            SocketAddr::V6(_) => tokio::net::TcpSocket::new_v6()?,
        };
        socket.bind((args.from, 0).into())?;
        tcp.push(socket.connect(addr).await?);
    }
    // Each stream: closed within a second (refused), or held until the server closes it.
    let waits = tcp.into_iter().map(|mut stream| async move {
        let mut byte = [0u8; 1];
        let read = stream.read(&mut byte);
        tokio::pin!(read);
        match tokio::time::timeout(Duration::from_secs(1), &mut read).await {
            Ok(_) => false,
            Err(_) => {
                let _ = read.await;
                true
            }
        }
    });
    // And each session the server took, until it closes it.
    let closes = held.into_iter().map(|mut client| async move {
        while let Ok(event) = client.recv().await {
            if matches!(event, Event::Closed(..)) {
                break;
            }
        }
    });
    let (taken, _) = tokio::time::timeout(HOLD_MAX, async {
        tokio::join!(
            futures_util::future::join_all(waits),
            futures_util::future::join_all(closes)
        )
    })
    .await
    .context("the server kept a connection that never authenticated")?;
    let tcp_taken = taken.iter().filter(|t| **t).count();
    let closed_after = started.elapsed().as_secs_f64();
    Ok(json!({
        "from": args.from.to_string(),
        "tcp": {"taken": tcp_taken, "refused": args.tcp - tcp_taken},
        "quic": {"taken": quic_taken, "refused": args.quic - quic_taken, "error": quic_error},
        "closed_after_s": (closed_after * 10.0).round() / 10.0,
    }))
}
