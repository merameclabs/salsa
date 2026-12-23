//! `salsa-dev bench relay`: what the relay adds to a keystroke's echo, and that a
//! session resumes through another node with nothing lost. Against two nodes of one running
//! `--dev` instance: `--direct`, the node that holds the sessions, and `--via`, another.
//!
//! - **A terminal** (`--terminal TARGET`) opened at `--direct`, under `cat >/dev/null`; then, round
//!   by round, its viewer dropped and resumed at `--direct` (unrelayed) and at `--via` (carried to
//!   the session's node), alternately (direct, via, direct, via, …), with `--samples` echoes on
//!   each: from `Key` sent to its echo in the client's model, as `bench ssh`'s `echo_ms`. Each
//!   resume carries the client's model over and checks that the screen is as it was.
//! - **A desktop** (`--desktop TARGET`, a testenv VNC desktop's xterm), the same way with the
//!   `rects` egress: from `KeySym` down sent to the next `FrameEnd`, after the screen has been
//!   still for a while.
//!
//! - **An agent's `observe`** (`--observe TARGET`, a desktop target): a
//!   session opened at `--direct` by `--agent-file`'s agent, then, round by round, `--samples`
//!   MCP `observe` calls of it at `--direct` and at `--via` (as `--via-agent-file`'s agent, the
//!   same principal: `--dev`'s `dev` on each node), alternately; each from its request sent to its
//!   whole answer, the screen's PNG in it. Each client keeps its one connection to its node, as an
//!   MCP host does.
//!
//! It prints one JSON object: for each kind, `direct_ms` and `relayed_ms` (`p50`, `p95`, `n`) and
//! `added_p50_ms`, the relayed p50 less the direct one (and the terminal's `session`, which its
//! last leg, through `--via`, closes); `resumed`, how many resumes held; and
//! `load`, the machine's load average over the last minute at the start and at the end.
//!
//! With `--hold-s N` the terminal stays attached through `--via` once measured: a line
//! `{"held": SESSION}` goes out first, then, when the session ends (or after N s), the report with
//! `closed`, its `Closed` reason (or `null`), and `closed_ms`, from the held line.
//!
//! Against a login-mode cluster behind a load balancer, `--direct` and `--via` are both
//! the public URL, whose name each node must be reached by, and `--direct-at` and `--via-at` the
//! two nodes' addresses: each leg's connections go to its node's, the public URL's name still
//! their `Host` and TLS name; `--header 'Cookie: …'` is the person's sign-in.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use salsa_proto::control::{ControlMessage, Egress, Open};
use salsa_proto::display::DisplayMessage;
use salsa_proto::input::{InputMessage, Pointer};
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::client::{Client, Event};
use crate::probe::percentile_ms;
use crate::term::Term;
use crate::ticket::Launch;

/// What to measure, and where.
#[derive(Debug, Clone)]
pub struct Options {
    /// The node that holds the sessions: its SWP URL (`wss://HOST:PORT/swp`).
    pub direct: String,
    /// Another node of the instance: its SWP URL.
    pub via: String,
    pub insecure: bool,
    pub terminal: Option<String>,
    pub desktop: Option<String>,
    /// Rounds of (direct, via).
    pub rounds: usize,
    /// Echoes in each leg.
    pub samples: usize,
    /// Hold the terminal through `via` for this long once measured, until its session ends.
    pub hold: Option<Duration>,
    /// The desktop target whose agent `observe` is measured.
    pub observe: Option<String>,
    /// The agent files of `observe`'s clients: at `direct`, and at `via`.
    pub agent_files: Option<(std::path::PathBuf, std::path::PathBuf)>,
    /// Where `direct`'s connections go instead of its host's address (its port kept).
    pub direct_at: Option<std::net::IpAddr>,
    /// Where `via`'s connections go instead of its host's address (its port kept).
    pub via_at: Option<std::net::IpAddr>,
}

/// The next connections, to `direct` or to `via`, go to its `--direct-at` or `--via-at` address
/// when it has one.
fn aim(o: &Options, via: bool) -> Result<()> {
    let (url, at) = if via {
        (&o.via, o.via_at)
    } else {
        (&o.direct, o.direct_at)
    };
    let Some(at) = at else { return Ok(()) };
    crate::client::resolve_now(url, Some(at))?;
    let https = https_of(url);
    let authority = https.trim_start_matches("https://");
    let port = authority
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok())
        .unwrap_or(443);
    crate::agent::connect_to_now(
        authority,
        Some(std::net::SocketAddr::new(at, port).to_string()),
    );
    Ok(())
}

/// `direct` or `via` as an error names it: its URL, and the address its connections go to when
/// `--direct-at` or `--via-at` sends them elsewhere than its host's.
fn place(o: &Options, via: bool) -> String {
    match if via {
        (&o.via, o.via_at)
    } else {
        (&o.direct, o.direct_at)
    } {
        (url, Some(at)) => format!("{url} (dialled at {at})"),
        (url, None) => url.clone(),
    }
}

const STEP: Duration = Duration::from_secs(10);
/// Echoes before a leg's samples count.
const WARMUP: usize = 5;
/// A desktop's screen is still once no frame came for this long.
const STILL: Duration = Duration::from_millis(150);

fn summary(samples: &[Duration]) -> Value {
    json!({
        "p50": percentile_ms(samples, 50.0),
        "p95": percentile_ms(samples, 95.0),
        "n": samples.len(),
    })
}

fn report(direct: &[Duration], relayed: &[Duration]) -> Value {
    let added = percentile_ms(relayed, 50.0) - percentile_ms(direct, 50.0);
    json!({
        "direct_ms": summary(direct),
        "relayed_ms": summary(relayed),
        "added_p50_ms": (added * 1000.0).round() / 1000.0,
    })
}

/// An `https://HOST:PORT` URL from an SWP one.
fn https_of(swp: &str) -> String {
    swp.trim_end_matches("/swp")
        .replacen("wss://", "https://", 1)
}

/// An agent's `observe` of a desktop opened at `direct`, at `direct` and through `via`
/// alternately ([the module](self)): the direct and the relayed times.
async fn observe(o: &Options, target: &str) -> Result<(Vec<Duration>, Vec<Duration>)> {
    use crate::mcp::{Auth, Client as Mcp};
    let (at_direct, at_via) = o
        .agent_files
        .as_ref()
        .context("--observe needs --agent-file and --via-agent-file")?;
    aim(o, false)?;
    let mut direct = Mcp::connect(
        &https_of(&o.direct),
        Auth::Agent(crate::agent::AgentFile::read(at_direct)?),
        None,
        o.insecure,
    )
    .await
    .with_context(|| format!("connecting at {}", place(o, false)))?;
    aim(o, true)?;
    let mut via = Mcp::connect(
        &https_of(&o.via),
        Auth::Agent(crate::agent::AgentFile::read(at_via)?),
        None,
        o.insecure,
    )
    .await
    .with_context(|| format!("connecting at {}", place(o, true)))?;
    direct.discover().await?;
    via.discover().await?;
    let arguments = |v: Value| v.as_object().cloned().expect("an object");
    let opened = direct
        .call(
            "session_open",
            arguments(json!({"target": target, "open_key": "salsa-dev-bench-relay-observe"})),
        )
        .await?;
    let handle = opened["structuredContent"]["handle"]
        .as_str()
        .with_context(|| format!("session_open {target} answered {opened}"))?
        .to_owned();
    let mut times = (Vec::new(), Vec::new());
    for _ in 0..o.rounds.max(1) {
        for relayed in [false, true] {
            let client = if relayed { &mut via } else { &mut direct };
            for i in 0..WARMUP + o.samples {
                let at = Instant::now();
                let r = client
                    .call("observe", arguments(json!({"handle": handle})))
                    .await?;
                let took = at.elapsed();
                if r["isError"] != false || r["structuredContent"]["frame"].as_u64().is_none() {
                    bail!("observe {handle} answered {}", r["structuredContent"]);
                }
                if i >= WARMUP {
                    if relayed {
                        times.1.push(took);
                    } else {
                        times.0.push(took);
                    }
                }
            }
        }
    }
    direct
        .call("session_close", arguments(json!({"handle": handle})))
        .await?;
    Ok(times)
}

/// The load average over the last minute.
fn load() -> Value {
    std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|l| l.split_whitespace().next()?.parse::<f64>().ok())
        .map_or(Value::Null, |l| json!(l))
}

/// Runs the bench: its JSON report.
pub async fn run(o: &Options) -> Result<Value> {
    let mut out = json!({});
    let load_at_start = load();
    let mut resumed = 0;
    if let Some(target) = &o.terminal {
        let (direct, relayed, n) = terminal(o, target, &mut out).await?;
        eprintln!(
            "bench relay: terminal echo p50 {:.3} ms direct, {:.3} ms relayed",
            percentile_ms(&direct, 50.0),
            percentile_ms(&relayed, 50.0)
        );
        out["terminal"] = report(&direct, &relayed);
        let session = out
            .as_object_mut()
            .and_then(|o| o.remove("session"))
            .unwrap_or_default();
        out["terminal"]["session"] = session;
        resumed += n;
    }
    if let Some(target) = &o.desktop {
        let (direct, relayed, n) = desktop(o, target).await?;
        eprintln!(
            "bench relay: desktop echo p50 {:.3} ms direct, {:.3} ms relayed",
            percentile_ms(&direct, 50.0),
            percentile_ms(&relayed, 50.0)
        );
        out["desktop"] = report(&direct, &relayed);
        resumed += n;
    }
    if let Some(target) = &o.observe {
        let (direct, relayed) = observe(o, target).await?;
        eprintln!(
            "bench relay: observe p50 {:.3} ms direct, {:.3} ms relayed",
            percentile_ms(&direct, 50.0),
            percentile_ms(&relayed, 50.0)
        );
        out["observe"] = report(&direct, &relayed);
    }
    out["resumed"] = json!(resumed);
    out["load"] = json!([load_at_start, load()]);
    Ok(out)
}

/// The legs in order: direct, via, direct, via, …
fn legs(o: &Options) -> Vec<(bool, &str)> {
    (0..o.rounds)
        .flat_map(|_| [(false, o.direct.as_str()), (true, o.via.as_str())])
        .collect()
}

async fn terminal(
    o: &Options,
    target: &str,
    out: &mut Value,
) -> Result<(Vec<Duration>, Vec<Duration>, usize)> {
    aim(o, false)?;
    let (mut term, _) = Term::open(&o.direct, o.insecure, target, 80, 24)
        .await
        .map_err(|e| anyhow::anyhow!("opening {target} at {}: {e:?}", place(o, false)))?;
    term.wait_for(STEP, Term::at_prompt).await?;
    term.type_text("cat >/dev/null\r").await?;
    term.wait_for(STEP, |t| t.cursor_row_is("")).await?;
    term.pump(Duration::from_millis(200)).await?;
    let (session, viewer) = (term.session_id.clone(), term.viewer_id.clone());
    out["session"] = json!(session);
    let (mut direct, mut relayed, mut resumed) = (Vec::new(), Vec::new(), 0);
    let mut first = true;
    for (via, url) in legs(o) {
        if !first {
            let shown = term.text();
            let (model, last_seq) = term.drop_connection();
            aim(o, via)?;
            term = Term::resume(url, o.insecure, &session, &viewer, last_seq, Some(model))
                .await
                .map_err(|e| anyhow::anyhow!("resuming at {}: {e:?}", place(o, via)))?;
            term.settle(Duration::from_millis(200), STEP).await?;
            if term.text() != shown {
                bail!(
                    "the resume at {url} shows another screen:\n{}\n-- than before the drop:\n{shown}",
                    term.text()
                );
            }
            resumed += 1;
        }
        first = false;
        let mut line = String::new();
        for i in 0..WARMUP + o.samples {
            let c = char::from(b'a' + (i % 26) as u8);
            line.push(c);
            let start = std::time::Instant::now();
            term.type_text(&c.to_string()).await?;
            term.wait_for(STEP, |t| t.cursor_row_is(&line))
                .await
                .with_context(|| format!("the echo of {c:?} at {}", place(o, via)))?;
            if i >= WARMUP {
                if via { &mut relayed } else { &mut direct }.push(start.elapsed());
            }
            if line.len() == 60 {
                term.type_text("\r").await?;
                term.wait_for(STEP, |t| t.cursor_row_is("")).await?;
                line.clear();
            }
        }
        // End the leg's line, so the next leg starts on an empty one.
        if !line.is_empty() {
            term.type_text("\r").await?;
            term.wait_for(STEP, |t| t.cursor_row_is("")).await?;
        }
    }
    match o.hold {
        Some(hold) => {
            // Held through the other node, until its session ends.
            let shown = term.text();
            let (model, last_seq) = term.drop_connection();
            aim(o, true)?;
            let mut term =
                Term::resume(&o.via, o.insecure, &session, &viewer, last_seq, Some(model))
                    .await
                    .map_err(|e| anyhow::anyhow!("resuming at {}: {e:?}", place(o, true)))?;
            term.settle(Duration::from_millis(200), STEP).await?;
            if term.text() != shown {
                bail!("the held resume at {} shows another screen", o.via);
            }
            resumed += 1;
            println!("{}", json!({ "held": session }));
            let held = std::time::Instant::now();
            let closed = held_until_closed(&mut term, hold).await;
            out["closed"] = json!(closed);
            out["closed_ms"] = json!(crate::probe::ms(held.elapsed()));
        }
        None => term.close().await?,
    }
    Ok((direct, relayed, resumed))
}

/// Reads `term` until its session ends: its `Closed` reason, `connection_closed` when the
/// connection closed first, or `None` after `hold`.
async fn held_until_closed(term: &mut Term, hold: Duration) -> Option<String> {
    let deadline = Instant::now() + hold;
    loop {
        match tokio::time::timeout_at(deadline, term.next()).await {
            Err(_) => return None,
            Ok(Ok(crate::term::TermEvent::Closed(closed))) => {
                return Some(closed.reason.as_str().to_owned());
            }
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return Some(format!("connection_closed: {e:#}")),
        }
    }
}

/// The next event, answering pings, within `limit`: `None` at the limit.
async fn next(client: &mut Client, limit: Duration) -> Result<Option<Event>> {
    let deadline = Instant::now() + limit;
    loop {
        let Ok(event) = tokio::time::timeout_at(deadline, client.recv()).await else {
            return Ok(None);
        };
        match event? {
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await?;
            }
            Event::Message(ControlMessage::Closed(closed)) => {
                bail!("the desktop closed: {}", closed.reason.as_str())
            }
            Event::Closed(code, reason) => bail!("the connection closed ({code:?}): {reason}"),
            event => return Ok(Some(event)),
        }
    }
}

/// Waits for the next `FrameEnd`, within [`STEP`].
async fn frame(client: &mut Client) -> Result<()> {
    let deadline = Instant::now() + STEP;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match next(client, left).await? {
            Some(Event::Display(DisplayMessage::FrameEnd { .. }, _)) => return Ok(()),
            Some(_) => {}
            None => bail!("no frame within {} s", STEP.as_secs()),
        }
    }
}

/// Waits until no frame comes for [`STILL`].
async fn still(client: &mut Client) -> Result<()> {
    let deadline = Instant::now() + STEP;
    while Instant::now() < deadline {
        if next(client, STILL).await?.is_none() {
            return Ok(());
        }
    }
    bail!("the screen didn't keep still for {} ms", STILL.as_millis())
}

/// The answer to an `Open` or a `Resume`: its session and viewer.
async fn attached(client: &mut Client) -> Result<(String, String)> {
    loop {
        match next(client, STEP).await? {
            Some(Event::Message(ControlMessage::Opened {
                session_id,
                viewer_id,
                ..
            })) => return Ok((session_id, viewer_id)),
            Some(Event::Message(ControlMessage::Resumed { session_id, .. })) => {
                return Ok((session_id, String::new()));
            }
            Some(Event::Message(ControlMessage::Error { code, .. })) => bail!("refused: {code}"),
            Some(_) => {}
            None => bail!("no answer within {} s", STEP.as_secs()),
        }
    }
}

async fn key(client: &mut Client, keysym: u32, down: bool) -> Result<()> {
    client
        .send_input(&InputMessage::KeySym {
            keysym,
            down,
            code: None,
        })
        .await
}

async fn desktop(o: &Options, target: &str) -> Result<(Vec<Duration>, Vec<Duration>, usize)> {
    aim(o, false)?;
    let mut client = Client::attach(&o.direct, o.insecure, &Launch::Open(target.into()))
        .await
        .with_context(|| format!("opening {target} at {}", place(o, false)))?;
    client
        .send(&ControlMessage::Open(Open {
            video: Some(salsa_proto::video::VideoCodecs::ALL),
            target: target.into(),
            egress: Some(Egress::Rects),
            size: Some([800, 600]),
            ..Open::default()
        }))
        .await?;
    let (session, viewer) = attached(&mut client).await?;
    frame(&mut client).await?;
    let (mut direct, mut relayed, mut resumed) = (Vec::new(), Vec::new(), 0);
    let mut first = true;
    for (via, url) in legs(o) {
        if !first {
            client.drop_connection();
            aim(o, via)?;
            client = Client::attach(
                url,
                o.insecure,
                &Launch::Resume {
                    session: session.clone(),
                    viewer: viewer.clone(),
                },
            )
            .await
            .with_context(|| format!("resuming the desktop at {}", place(o, via)))?;
            client
                .send(&ControlMessage::Resume {
                    session_id: session.clone(),
                    viewer_id: viewer.clone(),
                    last_seq: 0,
                    egress: Some(Egress::Rects),
                    display_seq: None,
                    audio: None,
                    pack: None,
                    video: Some(salsa_proto::video::VideoCodecs::ALL),
                })
                .await?;
            attached(&mut client)
                .await
                .with_context(|| format!("resuming the desktop at {}", place(o, via)))?;
            frame(&mut client).await?;
            resumed += 1;
        }
        first = false;
        // Keys go to the window under the pointer: the testenv's xterm.
        client
            .send_input(&InputMessage::Pointer(Pointer {
                x: 100,
                y: 100,
                buttons: 0,
                wheel: None,
                seq: None,
                relative: None,
            }))
            .await?;
        for i in 0..WARMUP + o.samples {
            still(&mut client).await?;
            let keysym = if i % 30 == 29 {
                0xff0d // Return
            } else {
                u32::from(b'a' + (i % 26) as u8)
            };
            let start = std::time::Instant::now();
            key(&mut client, keysym, true).await?;
            frame(&mut client)
                .await
                .with_context(|| format!("the echo of a key at {}", place(o, via)))?;
            if i >= WARMUP {
                if via { &mut relayed } else { &mut direct }.push(start.elapsed());
            }
            key(&mut client, keysym, false).await?;
        }
    }
    client.send(&ControlMessage::Close).await?;
    Ok((direct, relayed, resumed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(direct_at: Option<&str>, via_at: Option<&str>) -> Options {
        Options {
            direct: "wss://salsa.example:8443/swp".into(),
            via: "wss://salsa.example:8443/swp".into(),
            insecure: false,
            terminal: None,
            desktop: None,
            rounds: 1,
            samples: 1,
            hold: None,
            observe: None,
            agent_files: None,
            direct_at: direct_at.map(|a| a.parse().unwrap()),
            via_at: via_at.map(|a| a.parse().unwrap()),
        }
    }

    /// A leg's error named the public URL's address, not the `--via-at` one
    /// it had dialled. Each leg names the address it dials.
    #[test]
    fn a_leg_s_error_names_the_address_it_dialled() {
        let o = options(Some("10.0.0.1"), Some("10.0.0.2"));
        assert_eq!(
            place(&o, false),
            "wss://salsa.example:8443/swp (dialled at 10.0.0.1)"
        );
        assert_eq!(
            place(&o, true),
            "wss://salsa.example:8443/swp (dialled at 10.0.0.2)"
        );
        let o = options(None, Some("10.0.0.2"));
        assert_eq!(place(&o, false), "wss://salsa.example:8443/swp");
    }
}
