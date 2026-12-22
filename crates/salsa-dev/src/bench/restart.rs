//! `salsa-dev bench restart` (edge-restart survival, T10: `docs/design/reliability-and-scale.md`
//! §1): a release `salsa serve --dev` on the test sshd's `dev-ssh`, with `[limits] sessions =
//! 1000` and `calls_per_minute = 100000`. In order:
//! 1. **Open:** N terminal sessions, [`OPEN_AT_ONCE`] at a time (the test sshd starts at most 10
//!    unauthenticated connections at once), each echoing its shell's pid, every viewer kept
//!    attached (each applies its diffs and answers the heartbeat).
//! 2. **Kill:** `kill -9` of the edge, with every viewer attached.
//! 3. **Resume:** every viewer at once, as each page does after a drop: it resumes its slot from
//!    the last diff it applied, again after the page's backoff ([`BACKOFF`], then every 2 s) until
//!    [`RESUME_LIMIT`] from the kill. A
//!    session resumed is one whose viewer is `Resumed` and whose shell echoes the pid it echoed
//!    before (the same shell, so the same target leg).
//!
//! It prints one JSON object: `sessions`, `resumed`, `resumed_ratio` (T10 wants at least 0.999),
//! `same_shell`, `edge_ready_ms` (from the kill until the first resume), `resume_ms` ({p50, p99,
//! max} from the kill until each viewer is `Resumed`), up to five `failures`, and `retried`: the
//! sessions that took more than one attempt, with `retry_reasons` counting why attempts failed.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use futures_util::future::join_all;
use serde_json::{Value, json};
use tokio::sync::watch;

use super::{Server, children_of};
use crate::term::Term;
use crate::testenv::{PROMPT, Sshd};

/// Sessions opened at once.
const OPEN_AT_ONCE: usize = 8;
/// How long a session may take to open and echo its pid.
pub(super) const OPEN_LIMIT: Duration = Duration::from_secs(30);
/// How long after the kill a viewer may take to resume, and to echo its pid again.
const RESUME_LIMIT: Duration = Duration::from_secs(60);
/// A failed resume's waits before the next, as the page's (`connection.ts`): 100, 200, 400 and
/// 800 ms, then every 2 s.
pub(super) const BACKOFF: [u64; 5] = [100, 200, 400, 800, 2000];
/// How long every viewer is held attached before the kill.
const HOLD: Duration = Duration::from_secs(1);
/// The failures the report names.
const FAILURES_SHOWN: usize = 5;

/// What the bench is given.
#[derive(Debug, Clone)]
pub struct Options {
    /// The salsa binary to start: the release build by default.
    pub bin: Option<PathBuf>,
    /// Terminal sessions held at once across the kill.
    pub sessions: usize,
}

/// One session, open, with its shell's pid.
pub(super) struct Held {
    pub(super) term: Term,
    pub(super) pid: String,
}

/// How one session fared across the kill: the outcome, and why each attempt to resume before the
/// last failed.
struct Survived {
    outcome: Outcome,
    retries: Vec<String>,
}

/// Whether a session resumed.
enum Outcome {
    /// Its viewer resumed this long after the kill, and its shell is (or isn't) the same.
    Resumed {
        ms: f64,
        same_shell: bool,
    },
    Failed(String),
}

/// Runs the bench and returns its JSON report.
pub async fn run(options: &Options) -> Result<Value> {
    let n = options.sessions;
    if n == 0 {
        bail!("--sessions must be at least 1");
    }
    let bin = match &options.bin {
        Some(bin) => bin.clone(),
        None => super::salsa_bin()?,
    };
    let sshd = Sshd::start()?;
    let server = Server::start_with(
        &bin,
        &sshd,
        "[limits]\nsessions = 1000\ncalls_per_minute = 100000\n\n",
    )?;
    eprintln!(
        "bench restart: {} against sshd on port {}, {n} terminal sessions",
        bin.display(),
        sshd.info().port
    );
    let ids: Vec<usize> = (0..n).collect();
    let mut held = Vec::with_capacity(n);
    for chunk in ids.chunks(OPEN_AT_ONCE) {
        for opened in join_all(chunk.iter().map(|i| open(&server.swp, *i))).await {
            held.push(opened?);
        }
    }
    let edges = children_of(server.pid, "edge");
    let [edge] = edges[..] else {
        bail!("expected one edge, found {edges:?}");
    };
    eprintln!("bench restart: {n} sessions open; kill -9 of the edge {edge}");
    let (killed_tx, killed) = watch::channel(None::<Instant>);
    let kill = async {
        tokio::time::sleep(HOLD).await;
        let at = Instant::now();
        nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(edge as i32),
            nix::sys::signal::Signal::SIGKILL,
        )
        .context("kill -9 of the edge")?;
        let _ = killed_tx.send(Some(at));
        anyhow::Ok(())
    };
    let survive_all = join_all(
        held.into_iter()
            .map(|h| survive(&server.swp, h, killed.clone())),
    );
    let (killed, outcomes) = tokio::join!(kill, survive_all);
    killed?;
    let mut resume_ms = Vec::new();
    let mut same_shell = 0;
    let mut failures = Vec::new();
    let mut retried = 0;
    let mut retry_reasons: std::collections::BTreeMap<String, u64> = Default::default();
    for Survived { outcome, retries } in outcomes {
        if !retries.is_empty() {
            retried += 1;
        }
        for why in retries {
            *retry_reasons.entry(why).or_default() += 1;
        }
        match outcome {
            Outcome::Resumed {
                ms,
                same_shell: same,
            } => {
                resume_ms.push(ms);
                if same {
                    same_shell += 1;
                } else {
                    failures.push("resumed onto another shell".to_owned());
                }
            }
            Outcome::Failed(why) => failures.push(why),
        }
    }
    // A session counts as resumed when its own shell answered again.
    let resumed = same_shell;
    let edges = children_of(server.pid, "edge");
    if edges.len() != 1 || edges[0] == edge {
        bail!("after the kill, salsa serve's edges are {edges:?}");
    }
    let edge_ready_ms = resume_ms.iter().copied().fold(f64::INFINITY, f64::min);
    failures.truncate(FAILURES_SHOWN);
    Ok(json!({
        "sessions": n,
        "resumed": resumed,
        "resumed_ratio": resumed as f64 / n as f64,
        "same_shell": same_shell,
        "edge_ready_ms": if edge_ready_ms.is_finite() { json!(round(edge_ready_ms)) } else { Value::Null },
        "resume_ms": {
            "p50": round(percentile(&resume_ms, 50.0)),
            "p99": round(percentile(&resume_ms, 99.0)),
            "max": round(percentile(&resume_ms, 100.0)),
        },
        "failures": failures,
        "retried": retried,
        "retry_reasons": retry_reasons,
    }))
}

/// Opens session `i` and echoes its shell's pid.
pub(super) async fn open(swp: &str, i: usize) -> Result<Held> {
    let opened = async {
        let (mut term, _) = Term::open(swp, true, "dev-ssh", 80, 24)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        term.wait_text(PROMPT, OPEN_LIMIT).await?;
        let pid = shell_pid(&mut term, &format!("open{i}")).await?;
        anyhow::Ok(Held { term, pid })
    };
    tokio::time::timeout(OPEN_LIMIT, opened)
        .await
        .with_context(|| format!("session {i} didn't open within {OPEN_LIMIT:?}"))?
        .with_context(|| format!("opening session {i}"))
}

/// The shell's pid, which `echo` prints between `TAG-` and `-END`.
pub(super) async fn shell_pid(term: &mut Term, tag: &str) -> Result<String> {
    term.type_text(&format!("echo {tag}-$$-END\r")).await?;
    let start = format!("\n{tag}-");
    term.wait_for(OPEN_LIMIT, |t| t.text().contains(&start) && t.at_prompt())
        .await?;
    let text = term.text();
    let after = &text[text.find(&start).context("no echo")? + start.len()..];
    Ok(after[..after.find("-END").context("no end of the echo")?].to_owned())
}

/// Holds `held`'s viewer attached until the edge is killed, then resumes it as its page would,
/// and checks its shell.
async fn survive(swp: &str, held: Held, killed: watch::Receiver<Option<Instant>>) -> Survived {
    let mut retries = Vec::new();
    let outcome = resume(swp, held, killed, &mut retries).await;
    Survived { outcome, retries }
}

/// [`survive`]'s work; each failed attempt's reason goes to `retries`.
async fn resume(
    swp: &str,
    held: Held,
    mut killed: watch::Receiver<Option<Instant>>,
    retries: &mut Vec<String>,
) -> Outcome {
    let Held { mut term, pid } = held;
    // Attached until the kill: the viewer applies diffs and answers the heartbeat.
    loop {
        tokio::select! {
            _ = killed.changed() => break,
            pumped = term.pump(Duration::from_millis(200)) => {
                if pumped.is_err() {
                    // The edge died under it.
                    break;
                }
            }
        }
    }
    let at = match *killed
        .wait_for(Option::is_some)
        .await
        .expect("the kill is sent")
    {
        Some(at) => at,
        None => unreachable!("waited for it"),
    };
    let (session, viewer) = (term.session_id.clone(), term.viewer_id.clone());
    let mut carried = Some(term.drop_connection());
    let deadline = at + RESUME_LIMIT;
    let mut last_error = String::new();
    let mut tries = 0;
    let mut term = loop {
        if Instant::now() >= deadline {
            return Outcome::Failed(format!(
                "{session} didn't resume within {RESUME_LIMIT:?}: {last_error}"
            ));
        }
        // A failed attempt took the model: the next asks for everything.
        let (model, last_seq) = match carried.take() {
            Some((model, last_seq)) => (Some(model), last_seq),
            None => (None, 0),
        };
        let started = Instant::now();
        let attempt = Term::resume(swp, true, &session, &viewer, last_seq, model);
        match tokio::time::timeout_at(deadline.into(), attempt).await {
            Ok(Ok(term)) => break term,
            Ok(Err(e)) => last_error = e.to_string(),
            Err(_) => last_error = "the attempt outlasted the limit".into(),
        }
        eprintln!(
            "bench restart: a resume of {session} begun {} ms after the kill failed after {} ms: \
             {last_error}",
            started.duration_since(at).as_millis(),
            started.elapsed().as_millis()
        );
        retries.push(last_error.chars().take(160).collect());
        tokio::time::sleep(Duration::from_millis(BACKOFF[tries.min(BACKOFF.len() - 1)])).await;
        tries += 1;
    };
    let ms = at.elapsed().as_secs_f64() * 1000.0;
    let left = deadline.saturating_duration_since(Instant::now());
    match tokio::time::timeout(left, shell_pid(&mut term, "after")).await {
        Ok(Ok(after)) => Outcome::Resumed {
            ms,
            same_shell: after == pid,
        },
        Ok(Err(e)) => Outcome::Failed(format!("{session} resumed but didn't echo: {e:#}")),
        Err(_) => Outcome::Failed(format!("{session} resumed but didn't echo in time")),
    }
}

/// `p` (0–100) of `values`, nearest rank.
pub(super) fn percentile(values: &[f64], p: f64) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    crate::probe::nearest_rank(&sorted, p).unwrap_or(0.0)
}

pub(super) fn round(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}
