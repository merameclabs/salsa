//! `salsa-dev probe hello`: launch a target, handshake with the ticket (never opening it), then
//! time `Ping` → `Pong` round trips one at a time.
//! `salsa-dev probe term`: open a terminal session, and end it one of several ways, or run one
//! command and save the diffs it produced.

use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use salsa_proto::control::ControlMessage;

use crate::client::{Client, Event, process_headers};
use crate::term::{OpenError, Opening, Prompts, Term};
use crate::ticket::{Launch, process_key};

/// The result of a hello probe.
#[derive(Debug, Clone)]
pub struct HelloReport {
    /// The negotiated SWP version.
    pub version: u64,
    /// Round-trip times, in the order measured.
    pub rtts: Vec<Duration>,
}

impl HelloReport {
    /// The nearest-rank percentile `p` (0–100) of the round trips, in milliseconds.
    pub fn percentile_ms(&self, p: f64) -> f64 {
        percentile_ms(&self.rtts, p)
    }

    pub fn max_ms(&self) -> f64 {
        self.rtts.iter().max().map_or(0.0, |d| ms(*d))
    }

    /// `{"version":1,"count":N,"rtt_ms":{"p50":…,"p95":…,"max":…}}`
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "version": self.version,
            "count": self.rtts.len(),
            "rtt_ms": {
                "p50": self.percentile_ms(50.0),
                "p95": self.percentile_ms(95.0),
                "max": self.max_ms(),
            },
        })
    }
}

/// The nearest-rank percentile `p` (0–100) of `samples`, in milliseconds; 0 for none.
pub fn percentile_ms(samples: &[Duration], p: f64) -> f64 {
    let mut sorted = samples.to_vec();
    sorted.sort();
    nearest_rank(&sorted, p).map_or(0.0, ms)
}

/// The nearest-rank percentile `p` (0–100) of `sorted`; None for none.
pub fn nearest_rank<T: Copy>(sorted: &[T], p: f64) -> Option<T> {
    let rank = ((p / 100.0) * sorted.len() as f64).ceil() as usize;
    sorted.get(rank.clamp(1, sorted.len().max(1)) - 1).copied()
}

/// Milliseconds, rounded to the microsecond.
pub fn ms(d: Duration) -> f64 {
    (d.as_secs_f64() * 1e6).round() / 1e3
}

/// Launches `target`, connects to `url` with the ticket, completes the handshake, and times
/// `count` pings. It never opens the target.
pub async fn hello(url: &str, insecure: bool, target: &str, count: usize) -> Result<HelloReport> {
    let (mut client, welcome) = Client::attach_with(
        url,
        insecure,
        &Launch::Open(target.into()),
        &process_headers(),
        process_key(),
    )
    .await?;
    let mut rtts = Vec::with_capacity(count);
    for nonce in 1..=count as u64 {
        let start = Instant::now();
        client.send(&ControlMessage::Ping { nonce }).await?;
        loop {
            match client.recv().await? {
                Event::Message(ControlMessage::Pong { nonce: n }) if n == nonce => {
                    rtts.push(start.elapsed());
                    break;
                }
                // The server's heartbeat: answer it, and keep waiting for our Pong.
                Event::Message(ControlMessage::Ping { nonce: theirs }) => {
                    client.send(&ControlMessage::Pong { nonce: theirs }).await?;
                }
                Event::Message(ControlMessage::Error { code, message }) => {
                    bail!(
                        "the server sent Error {code}: {}",
                        message.unwrap_or_default()
                    );
                }
                Event::Message(_)
                | Event::Terminal(_)
                | Event::Input(_)
                | Event::Cursor(_)
                | Event::Clipboard(_)
                | Event::Display(..)
                | Event::Video(..)
                | Event::Audio { .. } => {}
                Event::Closed(code, reason) => {
                    bail!("the server closed the connection ({code:?}, {reason:?})");
                }
            }
        }
    }
    client.close().await?;
    Ok(HelloReport {
        version: welcome.version,
        rtts,
    })
}

/// How `probe term` ends the session it opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermMode {
    /// Wait for the first output, send `exit\n`, and wait for `Closed`.
    Exit,
    /// Succeed only if `Open` fails with this code.
    ExpectError(String),
    /// Wait for the first output, hold, send `Close`, and wait for `Closed`.
    OpenThenClose { hold: Duration },
    /// Wait for the first output, hold, and drop the TCP connection without a `Close` or a
    /// WebSocket close.
    OpenThenDrop { hold: Duration },
    /// Wait for the first output, type `cmd` and Enter, wait until no diff arrives for 500 ms,
    /// `Close`, and once `Closed` arrives write the concatenated `data` of every `Diff` received
    /// before the `Close` to `dump`.
    Command {
        cmd: String,
        dump: std::path::PathBuf,
    },
}

/// How long `--cmd` waits for the diffs to stop.
const QUIET: Duration = Duration::from_millis(500);

/// How long the probe waits for each step.
const STEP_TIMEOUT: Duration = Duration::from_secs(10);

/// Runs `probe term`. Returns `{"opened_ms":…,"exit_status":…}` for [`TermMode::Exit`],
/// `{"error":CODE}` for [`TermMode::ExpectError`], `{"opened_ms":…,"diffs":N,"bytes":N}` for
/// [`TermMode::Command`], and `{"opened_ms":…,"closed":REASON}` (or `"dropped"`) for the others.
/// The target's keyboard-interactive prompts are answered from `prompts`; with
/// `prompts.drop_at_prompt`, it returns `{"dropped_at_round":N}` at the first one.
pub async fn term(
    url: &str,
    insecure: bool,
    target: &str,
    size: (u16, u16),
    mode: &TermMode,
    prompts: &Prompts,
) -> Result<serde_json::Value> {
    let opened = match Term::open_answering(url, insecure, target, size, prompts).await {
        Ok((Opening::Dropped { round }, _)) => {
            return Ok(serde_json::json!({"dropped_at_round": round}));
        }
        Ok((Opening::Opened(term), opened)) => Ok((*term, opened)),
        Err(e) => Err(e),
    };
    if let TermMode::ExpectError(want) = mode {
        return match opened {
            Err(OpenError::Refused(code)) if &code == want => {
                Ok(serde_json::json!({"error": code}))
            }
            Err(e) => bail!("expected Open to fail with {want}: {e}"),
            Ok((term, _)) => bail!(
                "expected Open to fail with {want}, but it opened {}",
                term.session_id
            ),
        };
    }
    let (mut term, opened_in) = opened?;
    let opened_ms = ms(opened_in);
    if let TermMode::Command { .. } = mode {
        term.recording = Some(Vec::new());
    }
    tokio::time::timeout(STEP_TIMEOUT, term.next()).await??;
    match mode {
        TermMode::Command { cmd, dump } => {
            // The first output is the shell's prompt; let it finish.
            term.settle(QUIET, STEP_TIMEOUT).await?;
            term.type_text(cmd).await?;
            term.type_text("\r").await?;
            term.settle(QUIET, STEP_TIMEOUT * 6).await?;
            let data = term.recording.take().unwrap_or_default();
            let diffs = term.diffs;
            term.close().await?;
            term.wait_closed(STEP_TIMEOUT).await?;
            // The file is written once the session is closed. This runtime has one thread, and
            // it answers the edge's pings only while it reads: a write that blocked for 3 s on a
            // stalled disk, the connection open, was closed as a heartbeat timeout, and `Close`
            // then broke the pipe.
            std::fs::write(dump, &data)?;
            Ok(serde_json::json!({"opened_ms": opened_ms, "diffs": diffs, "bytes": data.len()}))
        }
        TermMode::Exit => {
            term.type_text("exit\r").await?;
            let closed = term.wait_closed(STEP_TIMEOUT).await?;
            Ok(serde_json::json!({"opened_ms": opened_ms, "exit_status": closed.exit_status}))
        }
        TermMode::OpenThenClose { hold } => {
            term.pump(*hold).await?;
            term.close().await?;
            let closed = term.wait_closed(STEP_TIMEOUT).await?;
            Ok(serde_json::json!({"opened_ms": opened_ms, "closed": closed.reason.as_str()}))
        }
        TermMode::OpenThenDrop { hold } => {
            term.pump(*hold).await?;
            term.into_client().drop_connection();
            Ok(serde_json::json!({"opened_ms": opened_ms, "closed": "dropped"}))
        }
        TermMode::ExpectError(_) => unreachable!(),
    }
}

/// Runs `probe term --join`: joins `session_id` as a viewer. With `expect_error`, succeeds only
/// if `Join` fails with that code (`{"error":CODE}`); otherwise waits for the first diff, then
/// closes the connection, which leaves the session running (`{"joined_ms":…,"role":…}`).
pub async fn join(
    url: &str,
    insecure: bool,
    session_id: &str,
    expect_error: Option<&str>,
) -> Result<serde_json::Value> {
    let start = Instant::now();
    let joined = Term::join(url, insecure, session_id).await;
    if let Some(want) = expect_error {
        return match joined {
            Err(OpenError::Refused(code)) if code == want => Ok(serde_json::json!({"error": code})),
            Err(e) => bail!("expected Join to fail with {want}: {e}"),
            Ok(_) => bail!("expected Join to fail with {want}, but it joined {session_id}"),
        };
    }
    let mut term = joined?;
    let joined_ms = ms(start.elapsed());
    match tokio::time::timeout(STEP_TIMEOUT, term.next()).await?? {
        crate::term::TermEvent::Diff(_) => {}
        crate::term::TermEvent::Closed(closed) => bail!("the session closed: {closed:?}"),
    }
    let role = format!("{:?}", term.role).to_lowercase();
    term.into_client().close().await?;
    Ok(serde_json::json!({"joined_ms": joined_ms, "role": role}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_rank_percentiles() {
        let report = HelloReport {
            version: 1,
            rtts: (1..=100).rev().map(Duration::from_millis).collect(),
        };
        assert_eq!(report.percentile_ms(50.0), 50.0);
        assert_eq!(report.percentile_ms(95.0), 95.0);
        assert_eq!(report.max_ms(), 100.0);
        let json = report.to_json();
        assert_eq!(json["count"], 100);
        assert_eq!(json["rtt_ms"]["p95"], 95.0);
        let one = HelloReport {
            version: 1,
            rtts: vec![Duration::from_micros(1500)],
        };
        assert_eq!(one.percentile_ms(50.0), 1.5);
        assert_eq!(one.percentile_ms(95.0), 1.5);
    }
}
