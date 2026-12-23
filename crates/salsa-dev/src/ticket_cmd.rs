//! `salsa-dev ticket`: the hand-off and the ticketed handshake, step by step, for the gate's
//! black-box checks. Each subcommand returns one JSON object.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use salsa_proto::control::{ControlMessage, Open, Proof};
use serde_json::{Value, json};

use crate::client::{
    Client, Event, Rejected, Transport, WebTransportOptions, process_headers, process_transport,
};
use crate::probe::{ms, percentile_ms};
use crate::ticket::{self, Launch, PopKey};

/// How long any one step may wait.
const STEP: Duration = Duration::from_secs(10);

/// `ticket launch`: `{"status", "body"}`.
pub async fn launch(url: &str, what: &Launch, insecure: bool) -> Result<Value> {
    let answer = ticket::launch(url, what, &process_headers(), insecure).await?;
    Ok(json!({"status": answer.status, "body": answer.body}))
}

/// `ticket redeem`: `{"status", "body", "jwk"}`, with the key in `key_file` (made if missing).
pub async fn redeem(url: &str, code: &str, key_file: &Path, insecure: bool) -> Result<Value> {
    let key = PopKey::load_or_create(key_file)?;
    let jwk = key.jwk();
    let answer = ticket::redeem(url, code, &jwk, &process_headers(), insecure).await?;
    Ok(json!({"status": answer.status, "body": answer.body, "jwk": jwk}))
}

/// What `ticket connect` sends on `Challenge`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum ProofMode {
    /// A `Proof` by the key over the PoP input.
    Valid,
    /// No `Proof`: wait for the server to close.
    None,
    /// A `Proof` by the key over the input with one bit of the nonce flipped.
    WrongInput,
    /// A `Proof` by the key over the PoP input of the other transport's name.
    OtherTransport,
}

/// One attachment step of `ticket connect`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Open(String),
    Join(String),
    Resume(String, String),
    Close,
    /// Stay connected for this many milliseconds, answering pings, then go on.
    Hold(u64),
}

impl std::str::FromStr for Step {
    type Err = String;

    /// `open:TARGET`, `join:SESSION`, `resume:SESSION:VIEWER`, `close` or `hold:MS`.
    fn from_str(s: &str) -> Result<Self, String> {
        let bad = || {
            format!(
                "{s:?} isn't open:TARGET, join:SESSION, resume:SESSION:VIEWER, close or hold:MS"
            )
        };
        match s.split_once(':') {
            None if s == "close" => Ok(Self::Close),
            Some(("hold", ms)) => ms.parse().map(Self::Hold).map_err(|_| bad()),
            Some(("open", target)) if !target.is_empty() => Ok(Self::Open(target.into())),
            Some(("join", session)) if !session.is_empty() => Ok(Self::Join(session.into())),
            Some(("resume", rest)) => match rest.split_once(':') {
                Some((session, viewer)) if !session.is_empty() && !viewer.is_empty() => {
                    Ok(Self::Resume(session.into(), viewer.into()))
                }
                _ => Err(bad()),
            },
            _ => Err(bad()),
        }
    }
}

impl Step {
    fn spec(&self) -> String {
        match self {
            Self::Open(target) => format!("open:{target}"),
            Self::Join(session) => format!("join:{session}"),
            Self::Resume(session, viewer) => format!("resume:{session}:{viewer}"),
            Self::Close => "close".into(),
            Self::Hold(ms) => format!("hold:{ms}"),
        }
    }

    /// What the step sends; a hold sends nothing.
    fn message(&self) -> Option<ControlMessage> {
        Some(match self {
            Self::Hold(_) => return None,
            Self::Open(target) => ControlMessage::Open(Open {
                video: Some(salsa_proto::video::VideoCodecs::ALL),
                target: target.clone(),
                cols: Some(80),
                rows: Some(24),
                ..Open::default()
            }),
            Self::Join(session) => ControlMessage::Join {
                session_id: session.clone(),
                egress: None,
                audio: None,
                pack: None,
                video: Some(salsa_proto::video::VideoCodecs::ALL),
            },
            Self::Resume(session, viewer) => ControlMessage::Resume {
                session_id: session.clone(),
                viewer_id: viewer.clone(),
                last_seq: 0,
                egress: None,
                display_seq: None,
                audio: None,
                pack: None,
                video: Some(salsa_proto::video::VideoCodecs::ALL),
            },
            Self::Close => ControlMessage::Close,
        })
    }
}

/// `ticket connect`'s settings.
pub struct Connect<'a> {
    pub url: &'a str,
    pub insecure: bool,
    /// Empty: a `Hello` with no ticket.
    pub ticket: &'a str,
    pub edge: &'a str,
    pub key_file: &'a Path,
    pub proof: ProofMode,
    pub steps: &'a [Step],
    /// The certificate hashes a WebTransport connection pins (`--cert-sha256`). With none,
    /// `insecure` accepts any certificate.
    pub pins: &'a [String],
    /// Where each attachment's result is appended as it comes (`--each`), one JSON line.
    pub each: Option<&'a Path>,
}

/// The next event, within [`STEP`].
async fn next(client: &mut Client) -> Result<Event> {
    tokio::time::timeout(STEP, client.recv())
        .await
        .context("waited more than 10 s for the server")?
}

/// `ticket connect`: `{"welcome", "error", "close", "elapsed_ms", "attach", "transport",
/// "rejected", "certificate_sha256"}`. Over WebTransport, `rejected` is the status of a session
/// request the server refused, and `certificate_sha256` the certificate it presented.
pub async fn connect(c: &Connect<'_>) -> Result<Value> {
    let key = PopKey::load_or_create(c.key_file)?;
    let transport = process_transport();
    let connected = match transport {
        Transport::Wss => Client::connect(c.url, c.insecure).await,
        Transport::Webtransport => {
            let options = WebTransportOptions {
                pins: c.pins.to_vec(),
                ..WebTransportOptions::default()
            };
            Client::connect_webtransport(c.url, c.insecure, &process_headers(), &options).await
        }
    };
    let mut client = match connected {
        Ok(client) => client,
        Err(e) => {
            // A refused session request is an outcome, not a failure of the command.
            let Some(rejected) = e.downcast_ref::<Rejected>() else {
                return Err(e);
            };
            return Ok(json!({
                "welcome": false,
                "error": null,
                "close": null,
                "elapsed_ms": null,
                "attach": [],
                "transport": transport.as_str(),
                "rejected": rejected.status,
                "certificate_sha256": rejected.certificate_sha256,
            }));
        }
    };
    let certificate_sha256 = client
        .webtransport()
        .and_then(|link| link.certificate_sha256().map(str::to_owned));
    let upgraded = Instant::now();
    client
        .hello(
            salsa_proto::SUPPORTED_VERSIONS,
            (!c.ticket.is_empty()).then_some(c.ticket),
        )
        .await?;
    let (mut welcome, mut error, mut close) = (false, None, None);
    loop {
        match next(&mut client).await? {
            Event::Message(ControlMessage::Challenge(challenge)) => {
                let mut nonce = challenge.nonce;
                let named = match c.proof {
                    ProofMode::None => continue,
                    ProofMode::Valid => transport,
                    ProofMode::WrongInput => {
                        nonce[0] ^= 1;
                        transport
                    }
                    ProofMode::OtherTransport => transport.other(),
                };
                let input = ticket::pop_input(&nonce, c.ticket, c.edge, named.as_str());
                let signature = key.sign(input.as_bytes());
                client
                    .send(&ControlMessage::Proof(Proof { signature }))
                    .await?;
            }
            Event::Message(ControlMessage::Welcome(_)) => {
                welcome = true;
                break;
            }
            Event::Message(ControlMessage::Error { code, .. }) => {
                error.get_or_insert(code);
            }
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await?;
            }
            Event::Closed(code, reason) => {
                close = Some(json!({"code": code, "reason": reason}));
                break;
            }
            Event::Message(_)
            | Event::Terminal(_)
            | Event::Input(_)
            | Event::Cursor(_)
            | Event::Clipboard(_)
            | Event::Display(..)
            | Event::Video(..)
            | Event::Audio { .. } => {}
        }
    }
    let elapsed_ms = ms(upgraded.elapsed());
    let mut attach = Vec::new();
    if welcome {
        'steps: for step in c.steps {
            let held_until = match step {
                Step::Hold(ms) => Some(Instant::now() + Duration::from_millis(*ms)),
                _ => None,
            };
            if let Some(message) = step.message() {
                client.send(&message).await?;
            }
            let (result, session_id, viewer_id, role) = loop {
                let event = match held_until {
                    None => next(&mut client).await?,
                    Some(until) => match tokio::time::timeout_at(until.into(), client.recv()).await
                    {
                        Ok(event) => event?,
                        Err(_) => break ("held".into(), None, None, None),
                    },
                };
                match event {
                    Event::Message(ControlMessage::Opened {
                        session_id,
                        viewer_id,
                        ..
                    }) => {
                        break (
                            "opened".into(),
                            Some(session_id),
                            Some(viewer_id),
                            Some("controller"),
                        );
                    }
                    Event::Message(ControlMessage::Joined {
                        session_id,
                        viewer_id,
                        role,
                        ..
                    }) => {
                        break (
                            "joined".into(),
                            Some(session_id),
                            Some(viewer_id),
                            Some(role.as_str()),
                        );
                    }
                    Event::Message(ControlMessage::Resumed {
                        session_id, role, ..
                    }) => {
                        let viewer = match step {
                            Step::Resume(_, viewer) => Some(viewer.clone()),
                            _ => None,
                        };
                        break (
                            "resumed".into(),
                            Some(session_id),
                            viewer,
                            Some(role.as_str()),
                        );
                    }
                    Event::Message(ControlMessage::Closed(_)) => {
                        break ("closed".into(), None, None, None);
                    }
                    Event::Message(ControlMessage::Error { code, .. }) => {
                        break (code, None, None, None);
                    }
                    Event::Message(ControlMessage::Ping { nonce }) => {
                        client.send(&ControlMessage::Pong { nonce }).await?;
                    }
                    Event::Closed(code, reason) => {
                        close = Some(json!({"code": code, "reason": reason}));
                        break 'steps;
                    }
                    Event::Message(_)
                    | Event::Terminal(_)
                    | Event::Input(_)
                    | Event::Cursor(_)
                    | Event::Clipboard(_)
                    | Event::Display(..)
                    | Event::Video(..)
                    | Event::Audio { .. } => {}
                }
            };
            let result = json!({
                "spec": step.spec(),
                "result": result,
                "session_id": session_id,
                "viewer_id": viewer_id,
                "role": role,
            });
            if let Some(each) = c.each {
                use std::io::Write;
                let mut file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(each)
                    .with_context(|| format!("opening {}", each.display()))?;
                writeln!(file, "{result}")?;
            }
            attach.push(result);
        }
    }
    // The transport's close, not SWP's Close: a slot this connection holds stays for a resume.
    if close.is_none() {
        let _ = client.close().await;
    }
    Ok(json!({
        "welcome": welcome,
        "error": error,
        "close": close,
        "elapsed_ms": elapsed_ms,
        "attach": attach,
        "transport": transport.as_str(),
        "rejected": null,
        "certificate_sha256": certificate_sha256,
    }))
}

/// `ticket bench`: `count` runs of launch, redeem, connect, `Hello`, `Proof`, `Welcome` and
/// close, one after another; `{"count", "connect_ms": {"p50", "p95", "max"}}`, each sample from
/// the launch request to `Welcome`.
pub async fn bench(url: &str, target: &str, count: usize, insecure: bool) -> Result<Value> {
    if count == 0 {
        bail!("--count must be at least 1");
    }
    let what = Launch::Open(target.into());
    let mut samples = Vec::with_capacity(count);
    for _ in 0..count {
        let start = Instant::now();
        let client = tokio::time::timeout(STEP, Client::attach(url, insecure, &what))
            .await
            .context("waited more than 10 s for a connection")??;
        samples.push(start.elapsed());
        client.close().await?;
    }
    let max = samples.iter().max().copied().unwrap_or_default();
    Ok(json!({
        "transport": process_transport().as_str(),
        "count": count,
        "connect_ms": {
            "p50": percentile_ms(&samples, 50.0),
            "p95": percentile_ms(&samples, 95.0),
            "max": ms(max),
        },
    }))
}
