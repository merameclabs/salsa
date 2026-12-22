//! `salsa-dev bench chaos`: the Phase 1 chaos suite's kill -9 of each process
//! (`docs/design/reliability-and-scale.md` §6), and its SLO report (`docs/reports/slo.md`).
//!
//! A release `salsa serve --dev` on the test sshd's `dev-ssh`, with `[limits] sessions = 1000`,
//! holds N people's terminal sessions, every viewer attached, while a launch (a new terminal
//! session to its prompt, then closed) is begun every [`PROBE_EVERY`] for the whole run. Then
//! each fault in turn, the population opened back up to N before each: `kill -9` of
//! - **adapter:** the first session's adapter;
//! - **edge:** the edge;
//! - **keys:** the keys process;
//! - **dialer:** the dialer;
//! - **supervisor:** `salsa serve` itself.
//!
//! salsa serve exits after the last three. The bench is then its service manager, as the
//! operator guide's systemd unit is (`Restart=on-failure`, `RestartSec=1s`): [`RESTART_SEC`]
//! after it exited it starts it again on the same state directory, config and address, and again
//! each [`RESTART_SEC`] while a start fails.
//!
//! What each fault measures, the SLOs of §6 that one node shows:
//! - **Terminations.** Each held session's viewer does what its page would: it stays attached, or,
//!   when its connection breaks, resumes after the page's backoff until [`RESUME_LIMIT`]; a
//!   `Closed`, or a resume refused with a code the page doesn't retry, is the session's end. A
//!   session survives when its shell then echoes the pid it echoed when it opened. The fault's
//!   blast radius is what the operator guide's "When a process dies" says it ends: the adapter's
//!   own session, none for the edge, every session for the others. A session ended outside it is
//!   an unexpected termination, the SLO's "Salsa-caused".
//! - **Resume:** of the sessions the fault leaves standing, those whose own shell answered, and
//!   how long after the kill each viewer was attached again (0 for one whose connection held).
//! - **Launch availability:** from the kill to the end of the first launch begun after it that
//!   succeeded (`launch_back_ms`); and over the run, the launches that succeeded.
//! - **Recording RPO,** for each fault that ends sessions: the first session prints the time,
//!   `T-<ms>`, 50 times a second. Its RPO is how far the last tick its viewer saw is ahead of the
//!   last its recording holds (`salsa recording export`, once the fault is over): what a person
//!   saw that the recording lacks.
//!
//! It prints one JSON object: `faults` (each fault's measures), `launches`, `slos` (each SLO's
//! target, the run's figure and whether it was met) and `met`. `--report FILE` also writes the
//! report's Markdown ([`render`]).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use futures_util::future::join_all;
use futures_util::stream::FuturesUnordered;
use serde_json::{Value, json};
use tokio::sync::watch;

use super::density::round as round_to;
use super::restart::{BACKOFF, Held, open, percentile, round, shell_pid};
use super::{Server, children_of};
use crate::term::{OpenError, Term, TermEvent};
use crate::testenv::{PROMPT, Sshd};

/// Sessions opened at once (the test sshd starts at most 10 unauthenticated connections at once,
/// and the launches take one more).
const OPEN_AT_ONCE: usize = 6;
/// How long every viewer is held attached before a kill.
const HOLD: Duration = Duration::from_secs(1);
/// How long after a kill a session whose connection held is watched for its end, before its
/// shell is asked for its pid: an adapter's death, or a stop's, reaches its viewers within it.
const SETTLE: Duration = Duration::from_secs(3);
/// How long after a kill a viewer may take to resume, and to echo its pid again.
const RESUME_LIMIT: Duration = Duration::from_secs(60);
/// How long a shell may take to echo, or the ticker to start.
const ECHO_LIMIT: Duration = Duration::from_secs(10);
/// The service manager's wait before it starts salsa serve again (the operator guide's
/// `RestartSec=1s`).
const RESTART_SEC: Duration = Duration::from_secs(1);
/// How long salsa serve may take to exit after the keys process's or the dialer's death (the
/// guide says 2 s).
const EXIT_LIMIT: Duration = Duration::from_secs(5);
/// How long the service manager keeps starting salsa serve again.
const START_LIMIT: Duration = Duration::from_secs(60);
/// How often a launch is begun.
const PROBE_EVERY: Duration = Duration::from_millis(250);
/// How long a launch may take; and at most this many go at once (others are skipped).
const PROBE_LIMIT: Duration = Duration::from_secs(15);
const PROBES_AT_ONCE: usize = 8;
/// The ticker: the time in ms, 50 times a second.
const TICKER: &str = "while :; do printf 'T-%s\\n' \"$(date +%s%3N)\"; sleep 0.02; done\r";
/// The refusals of a resume that the page tries again (`connection.ts`'s `RETRIED`); any other
/// ends its session.
const RETRIED: [&str; 5] = [
    "busy",
    "store_away",
    "launch_failed",
    "ticket_refused",
    "ticket_source",
];
/// The failures each fault names.
const FAILURES_SHOWN: usize = 5;

/// The SLOs' targets on one node.
pub const RESUMED_RATIO_MIN: f64 = 0.999;
pub const RESUME_P95_MAX_MS: f64 = 5000.0;
pub const LAUNCH_BACK_MAX_MS: f64 = 10000.0;
pub const RPO_MAX_MS: f64 = 1000.0;

/// A process killed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Fault {
    Adapter,
    Edge,
    Keys,
    Dialer,
    Supervisor,
}

impl Fault {
    pub const ALL: [Fault; 5] = [
        Fault::Adapter,
        Fault::Edge,
        Fault::Keys,
        Fault::Dialer,
        Fault::Supervisor,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Fault::Adapter => "adapter",
            Fault::Edge => "edge",
            Fault::Keys => "keys",
            Fault::Dialer => "dialer",
            Fault::Supervisor => "supervisor",
        }
    }

    /// The process, as the operator guide names it.
    fn process(self) -> &'static str {
        match self {
            Fault::Adapter => "a session's adapter",
            Fault::Edge => "the edge",
            Fault::Keys => "the keys process",
            Fault::Dialer => "the dialer",
            Fault::Supervisor => "the supervisor (salsa serve)",
        }
    }

    /// What the operator guide says it ends.
    fn blast_radius(self) -> &'static str {
        match self {
            Fault::Adapter => "its own session",
            Fault::Edge => "no person's terminal",
            Fault::Keys | Fault::Dialer => "every session (salsa serve exits)",
            Fault::Supervisor => "every session",
        }
    }

    /// Whether held session `i` is within the blast radius.
    fn ends(self, i: usize) -> bool {
        match self {
            Fault::Adapter => i == 0,
            Fault::Edge => false,
            Fault::Keys | Fault::Dialer | Fault::Supervisor => true,
        }
    }

    /// Whether salsa serve exits, and the bench starts it again.
    fn stops_serve(self) -> bool {
        matches!(self, Fault::Keys | Fault::Dialer | Fault::Supervisor)
    }
}

/// What the bench is given.
#[derive(Debug, Clone)]
pub struct Options {
    /// The salsa binary to start: the release build by default.
    pub bin: Option<PathBuf>,
    /// People's terminal sessions held across each fault.
    pub sessions: usize,
    /// The faults, in order: all of them by default.
    pub faults: Vec<Fault>,
}

/// One launch.
struct Launch {
    begun: Instant,
    ended: Instant,
    failed: Option<String>,
}

/// How one held session fared across a fault.
enum Fate {
    /// Its own shell (or another, `same_shell` false) answered, `ms` after the kill its viewer
    /// was attached again (0 when its connection held).
    Survived {
        ms: f64,
        same_shell: bool,
        resumed: bool,
    },
    /// It ended: the `Closed`'s reason, or the refusal's code.
    Ended(String),
    /// Neither, within the limits.
    Lost(String),
}

/// A held session after a fault.
struct Ride {
    fate: Fate,
    /// The session, held again when it survived.
    held: Option<Held>,
    /// The last tick its viewer saw, for the session that ticked.
    seen_tick: Option<u64>,
}

/// Runs the faults and returns the JSON report.
pub async fn run(options: &Options) -> Result<Value> {
    let n = options.sessions;
    if n < 2 {
        bail!("--sessions must be at least 2: one in the adapter's blast radius, one beside it");
    }
    let faults = if options.faults.is_empty() {
        Fault::ALL.to_vec()
    } else {
        options.faults.clone()
    };
    let bin = match &options.bin {
        Some(bin) => bin.clone(),
        None => super::salsa_bin()?,
    };
    let sshd = Sshd::start()?;
    let mut server = Server::start_with(
        &bin,
        &sshd,
        "[limits]\nsessions = 1000\ncalls_per_minute = 100000\n\n",
    )?;
    let swp = server.swp.clone();
    eprintln!(
        "bench chaos: {} against sshd on port {}, {n} terminal sessions, faults {}",
        bin.display(),
        sshd.info().port,
        faults
            .iter()
            .map(|f| f.name())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let began = Instant::now();
    let (stop_probe, probe_stopped) = watch::channel(Until::Running);
    let work = async {
        let result = async {
            let mut held: Vec<Held> = Vec::with_capacity(n);
            let mut opened = 0;
            let mut done = Vec::new();
            for fault in &faults {
                refill(&swp, &mut held, n, &mut opened).await?;
                done.push(inject(*fault, &bin, &mut server, &swp, &mut held).await?);
            }
            for h in held {
                let _ = tokio::time::timeout(ECHO_LIMIT, super::close(h.term)).await;
            }
            anyhow::Ok(done)
        }
        .await;
        // The last fault's launch back is measured too: the launches go on until one begun after
        // its kill has succeeded, or it can't be met.
        let until = match &result {
            Ok(done) => done
                .last()
                .map_or(Until::Now, |(at, _)| Until::LaunchAfter(*at)),
            Err(_) => Until::Now,
        };
        let _ = stop_probe.send(until);
        result
    };
    let (done, launches) = tokio::join!(work, probe(&swp, probe_stopped));
    let done = done?;
    let mut fault_reports = Vec::new();
    for (at, mut report) in done {
        match launch_back(&launches, at) {
            Some(ms) => report["launch_back_ms"] = json!(ms),
            None => {
                report["launch_back_ms"] = Value::Null;
                let why = no_launch_back(&launches, at);
                if let Some(failures) = report["failures"].as_array_mut() {
                    failures.push(json!(why));
                }
            }
        }
        fault_reports.push(report);
    }
    let mut failures: BTreeMap<String, u64> = BTreeMap::new();
    for l in &launches {
        if let Some(why) = &l.failed {
            *failures.entry(why.chars().take(120).collect()).or_default() += 1;
        }
    }
    let succeeded = launches.iter().filter(|l| l.failed.is_none()).count();
    let launches = json!({
        "begun": launches.len(),
        "succeeded": succeeded,
        "ratio": if launches.is_empty() { Value::Null } else {
            json!(round_to(succeeded as f64 / launches.len() as f64, 4))
        },
        "failures": failures,
    });
    let slos = slos(&fault_reports);
    let missed: Vec<&String> = slos
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, s)| s["met"] != true)
        .map(|(name, _)| name)
        .collect();
    Ok(json!({
        "sessions": n,
        "faults_run": fault_reports.len(),
        "run": run_info(began.elapsed()),
        "faults": fault_reports,
        "launches": launches,
        "slos_missed": missed.len(),
        "met": missed.is_empty(),
        "slos": slos,
    }))
}

/// Opens sessions until `held` has `n`.
async fn refill(swp: &str, held: &mut Vec<Held>, n: usize, opened: &mut usize) -> Result<()> {
    while held.len() < n {
        let batch = (n - held.len()).min(OPEN_AT_ONCE);
        let first = *opened;
        *opened += batch;
        for h in join_all((first..first + batch).map(|i| open(swp, i))).await {
            held.push(h?);
        }
    }
    Ok(())
}

/// One fault, on `held`, which keeps the sessions that survive it. Returns the kill's instant
/// and the fault's report, but for its `launch_back_ms`.
async fn inject(
    fault: Fault,
    bin: &std::path::Path,
    server: &mut Server,
    swp: &str,
    held: &mut Vec<Held>,
) -> Result<(Instant, Value)> {
    let n = held.len();
    // The first session ticks when the fault is to end it: its recording's RPO.
    let ticking = fault.ends(0);
    if ticking {
        held[0].term.type_text(TICKER).await?;
        held[0]
            .term
            .wait_for(ECHO_LIMIT, |t| last_tick(&t.text()).is_some())
            .await
            .context("the ticker didn't start")?;
    }
    let ticker_session = held[0].term.session_id.clone();
    let pid = match fault {
        Fault::Adapter => adapter_of(server.pid, &ticker_session)?,
        Fault::Edge => one_child(server.pid, "edge")?,
        Fault::Keys => one_child(server.pid, "keys")?,
        Fault::Dialer => one_child(server.pid, "dialer")?,
        Fault::Supervisor => server.pid,
    };
    eprintln!(
        "bench chaos: {n} sessions open; kill -9 of {} {pid}",
        fault.process()
    );
    let (killed_tx, killed) = watch::channel(None::<Instant>);
    // The kill owns the sender: when it fails, the rides see it dropped and end.
    let restarted = &mut *server;
    let kill = async move {
        tokio::time::sleep(HOLD).await;
        let at = Instant::now();
        nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(pid as i32),
            nix::sys::signal::Signal::SIGKILL,
        )
        .with_context(|| format!("kill -9 of {}", fault.process()))?;
        let _ = killed_tx.send(Some(at));
        let mut serve = None;
        if fault.stops_serve() {
            serve = Some(start_again(restarted, bin, at).await?);
        }
        anyhow::Ok((at, serve))
    };
    let taken = std::mem::take(held);
    let rides = join_all(taken.into_iter().enumerate().map(|(i, h)| {
        ride(
            swp,
            h,
            format!("{}{i}", fault.name()),
            ticking && i == 0,
            killed.clone(),
        )
    }));
    let (killed, rides) = tokio::join!(kill, rides);
    let (at, serve) = killed?;

    let mut ended = 0;
    let mut unexpected = 0;
    let mut survived_unexpectedly = 0;
    let mut survived = 0;
    let mut expected_survivors = 0;
    let mut resume_ms = Vec::new();
    let mut end_reasons: BTreeMap<String, u64> = BTreeMap::new();
    let mut failures = Vec::new();
    let mut seen_tick = None;
    let mut ticker_ended = false;
    for (i, ride) in rides.into_iter().enumerate() {
        let expected_end = fault.ends(i);
        if !expected_end {
            expected_survivors += 1;
        }
        if i == 0 {
            seen_tick = ride.seen_tick;
        }
        let survives = match &ride.fate {
            Fate::Survived {
                ms,
                same_shell,
                resumed,
            } => {
                if *resumed {
                    resume_ms.push(*ms);
                }
                if !same_shell {
                    failures.push(format!("session {i} resumed onto another shell"));
                }
                *same_shell
            }
            Fate::Ended(why) => {
                *end_reasons.entry(why.clone()).or_default() += 1;
                false
            }
            Fate::Lost(why) => {
                *end_reasons.entry("lost".into()).or_default() += 1;
                failures.push(format!("session {i}: {why}"));
                false
            }
        };
        if survives {
            survived += 1;
            if expected_end {
                survived_unexpectedly += 1;
            }
        } else {
            ended += 1;
            if i == 0 {
                ticker_ended = true;
            }
            if !expected_end {
                unexpected += 1;
                if !matches!(ride.fate, Fate::Lost(_)) {
                    failures.push(format!(
                        "session {i} ended outside the blast radius: {}",
                        match &ride.fate {
                            Fate::Ended(why) => why.as_str(),
                            _ => "",
                        }
                    ));
                }
            }
        }
        if let Some(h) = ride.held {
            held.push(h);
        }
    }
    if fault == Fault::Edge {
        let edges = children_of(server.pid, "edge");
        if edges.len() != 1 || edges[0] == pid {
            failures.push(format!("after the kill, salsa serve's edges are {edges:?}"));
        }
    }
    let rpo_ms = if ticking && ticker_ended {
        match rpo(bin, &server.state(), &ticker_session, seen_tick).await {
            Ok(ms) => Some(ms),
            Err(e) => {
                failures.push(format!("the recording's RPO: {e:#}"));
                None
            }
        }
    } else {
        None
    };
    failures.truncate(FAILURES_SHOWN);
    let (exit_ms, back_ms, starts) = match serve {
        Some((exit, back, starts)) => (json!(exit), json!(back), json!(starts)),
        None => (Value::Null, Value::Null, Value::Null),
    };
    eprintln!(
        "bench chaos: {}: {ended} of {n} ended ({unexpected} unexpected), resume p95 {:.0} ms, \
         RPO {rpo_ms:?} ms",
        fault.name(),
        percentile(&resume_ms, 95.0)
    );
    Ok((
        at,
        json!({
            "fault": fault.name(),
            "process": fault.process(),
            "blast_radius": fault.blast_radius(),
            "sessions": n,
            "expected_ended": (0..n).filter(|i| fault.ends(*i)).count(),
            "ended": ended,
            "unexpected_ended": unexpected,
            "expected_survivors": expected_survivors,
            "survived": survived,
            "survived_unexpectedly": survived_unexpectedly,
            "resumed": resume_ms.len(),
            "resume_ms": if resume_ms.is_empty() { Value::Null } else { json!({
                "p50": round(percentile(&resume_ms, 50.0)),
                "p95": round(percentile(&resume_ms, 95.0)),
                "max": round(percentile(&resume_ms, 100.0)),
            })},
            "serve_exit_ms": exit_ms,
            "serve_back_ms": back_ms,
            "starts": starts,
            "rpo_ms": rpo_ms,
            "end_reasons": end_reasons,
            "failures": failures,
        }),
    ))
}

/// After a kill that stops salsa serve: waits for it to exit, then starts it again as a service
/// manager would. Returns the ms from the kill to its exit and to its start, and the starts tried.
async fn start_again(
    server: &mut Server,
    bin: &std::path::Path,
    at: Instant,
) -> Result<(f64, f64, u32)> {
    let deadline = at + EXIT_LIMIT;
    loop {
        if server.child.try_wait()?.is_some() {
            break;
        }
        if Instant::now() > deadline {
            bail!(
                "salsa serve {} didn't exit within {EXIT_LIMIT:?}",
                server.pid
            );
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let exit_ms = round(at.elapsed().as_secs_f64() * 1000.0);
    let deadline = at + START_LIMIT;
    let mut starts = 0;
    loop {
        tokio::time::sleep(RESTART_SEC).await;
        starts += 1;
        let (bin, dir, listen) = (
            bin.to_path_buf(),
            server.dir.path().to_path_buf(),
            server.listen()?,
        );
        let started =
            tokio::task::spawn_blocking(move || super::spawn_serve(&bin, &dir, &listen)).await?;
        match started {
            Ok(started) => {
                server.replace(started)?;
                break;
            }
            Err(e) if Instant::now() < deadline => {
                eprintln!("bench chaos: salsa serve didn't start again: {e:#}; again in 1 s");
            }
            Err(e) => {
                return Err(e.context(format!("salsa serve didn't start within {START_LIMIT:?}")));
            }
        }
    }
    Ok((exit_ms, round(at.elapsed().as_secs_f64() * 1000.0), starts))
}

/// Holds `held`'s viewer attached until the kill, then finds its fate as its page would.
async fn ride(
    swp: &str,
    held: Held,
    tag: String,
    ticking: bool,
    mut killed: watch::Receiver<Option<Instant>>,
) -> Ride {
    let Held { mut term, pid } = held;
    // Attached until the kill: the viewer applies diffs and answers the heartbeat.
    let mut end = None;
    loop {
        tokio::select! {
            _ = killed.changed() => break,
            event = term.next() => match event {
                Ok(TermEvent::Diff(_)) => {}
                Ok(TermEvent::Closed(closed)) => { end = Some(Err(format!("{:?}", closed.reason))); break }
                Err(e) => { end = Some(Ok(format!("{e:#}"))); break }
            }
        }
    }
    let Ok(at) = killed.wait_for(Option::is_some).await.map(|at| *at) else {
        // The kill failed: inject returns its error.
        return Ride {
            fate: Fate::Lost("no kill".into()),
            held: None,
            seen_tick: None,
        };
    };
    let at = at.expect("waited for it");
    // After it, until the session closes, its connection breaks, or SETTLE.
    if end.is_none() {
        let settle = tokio::time::timeout_at((at + SETTLE).into(), async {
            loop {
                match term.next().await {
                    Ok(TermEvent::Diff(_)) => {}
                    Ok(TermEvent::Closed(closed)) => return Err(format!("{:?}", closed.reason)),
                    Err(e) => return Ok(format!("{e:#}")),
                }
            }
        })
        .await;
        end = settle.ok();
    }
    let seen_tick = if ticking {
        last_tick(&term.text())
    } else {
        None
    };
    let ended = |why: String| Ride {
        fate: Fate::Ended(why),
        held: None,
        seen_tick,
    };
    let (mut term, resumed) = match end {
        // Closed: the page shows the session ended.
        Some(Err(reason)) => return ended(reason),
        // The connection held.
        None => (term, false),
        // It broke: resume, as the page does.
        Some(Ok(_)) => {
            let (session, viewer) = (term.session_id.clone(), term.viewer_id.clone());
            let mut carried = Some(term.drop_connection());
            let deadline = at + RESUME_LIMIT;
            let mut last_error = String::new();
            let mut tries = 0;
            let term = loop {
                if Instant::now() >= deadline {
                    return Ride {
                        fate: Fate::Lost(format!(
                            "{session} didn't resume within {RESUME_LIMIT:?}: {last_error}"
                        )),
                        held: None,
                        seen_tick,
                    };
                }
                let (model, last_seq) = match carried.take() {
                    Some((model, last_seq)) => (Some(model), last_seq),
                    None => (None, 0),
                };
                let attempt = Term::resume(swp, true, &session, &viewer, last_seq, model);
                match tokio::time::timeout_at(deadline.into(), attempt).await {
                    Ok(Ok(term)) => break term,
                    Ok(Err(OpenError::Refused(code))) if !RETRIED.contains(&code.as_str()) => {
                        return ended(code);
                    }
                    Ok(Err(e)) => last_error = e.to_string(),
                    Err(_) => last_error = "the attempt outlasted the limit".into(),
                }
                tokio::time::sleep(Duration::from_millis(BACKOFF[tries.min(BACKOFF.len() - 1)]))
                    .await;
                tries += 1;
            };
            (term, true)
        }
    };
    let ms = if resumed {
        at.elapsed().as_secs_f64() * 1000.0
    } else {
        0.0
    };
    let answered = async {
        if ticking {
            term.ctrl('c').await?;
        }
        shell_pid(&mut term, &tag).await
    };
    let left = (at + RESUME_LIMIT)
        .saturating_duration_since(Instant::now())
        .max(ECHO_LIMIT);
    match tokio::time::timeout(left, answered).await {
        Ok(Ok(after)) => {
            let same_shell = after == pid;
            Ride {
                fate: Fate::Survived {
                    ms,
                    same_shell,
                    resumed,
                },
                held: same_shell.then_some(Held { term, pid }),
                seen_tick,
            }
        }
        Ok(Err(e)) => {
            let why = format!("{e:#}");
            match why.strip_prefix("the session closed: ") {
                Some(closed) => ended(closed.lines().next().unwrap_or_default().to_owned()),
                None => Ride {
                    fate: Fate::Lost(format!("attached, but its shell didn't echo: {why}")),
                    held: None,
                    seen_tick,
                },
            }
        }
        Err(_) => Ride {
            fate: Fate::Lost("attached, but its shell didn't echo in time".into()),
            held: None,
            seen_tick,
        },
    }
}

/// When the launches stop.
#[derive(Debug, Clone, Copy)]
enum Until {
    /// Not yet: the faults are going.
    Running,
    /// Once a launch begun after the last kill has succeeded, or none can within the SLO.
    LaunchAfter(Instant),
    /// At once: the run failed.
    Now,
}

/// Whether `launches` already show the launch back after `at`, or `now` is too late for one
/// begun from now on to meet the SLO.
fn launched_back(launches: &[Launch], at: Instant, now: Instant) -> bool {
    launches.iter().any(|l| l.begun >= at && l.failed.is_none())
        || now >= at + Duration::from_secs_f64(LAUNCH_BACK_MAX_MS / 1000.0)
}

/// Begins a launch every [`PROBE_EVERY`] until `stop` says, and returns them.
async fn probe(swp: &str, mut stop: watch::Receiver<Until>) -> Vec<Launch> {
    let mut done = Vec::new();
    let mut going = FuturesUnordered::new();
    let mut every = tokio::time::interval(PROBE_EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        match *stop.borrow() {
            Until::Running => {}
            Until::Now => break,
            Until::LaunchAfter(at) => {
                if launched_back(&done, at, Instant::now()) {
                    break;
                }
            }
        }
        tokio::select! {
            changed = stop.changed() => if changed.is_err() { break },
            Some(launch) = going.next() => done.push(launch),
            _ = every.tick() => if going.len() < PROBES_AT_ONCE {
                going.push(launch(swp));
            },
        }
    }
    while let Some(launch) = going.next().await {
        done.push(launch);
    }
    done.sort_by_key(|l| l.begun);
    done
}

/// One launch: a terminal session to its prompt, then closed.
async fn launch(swp: &str) -> Launch {
    let begun = Instant::now();
    let opened = tokio::time::timeout(PROBE_LIMIT, async {
        let (mut term, _) = Term::open(swp, true, "dev-ssh", 80, 24)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        term.wait_text(PROMPT, PROBE_LIMIT).await?;
        let ended = Instant::now();
        // Its close is the launcher's own business.
        let _ = tokio::time::timeout(ECHO_LIMIT, super::close(term)).await;
        anyhow::Ok(ended)
    })
    .await;
    match opened {
        Ok(Ok(ended)) => Launch {
            begun,
            ended,
            failed: None,
        },
        Ok(Err(e)) => Launch {
            begun,
            ended: Instant::now(),
            failed: Some(format!("{e:#}")),
        },
        Err(_) => Launch {
            begun,
            ended: Instant::now(),
            failed: Some(format!("no prompt within {PROBE_LIMIT:?}")),
        },
    }
}

/// From `at` to the end of the first launch begun after it that succeeded, in ms.
fn launch_back(launches: &[Launch], at: Instant) -> Option<f64> {
    launches
        .iter()
        .filter(|l| l.begun >= at && l.failed.is_none())
        .map(|l| l.ended.duration_since(at))
        .min()
        .map(|d| round(d.as_secs_f64() * 1000.0))
}

/// Why no launch back was measured after `at`: what the launches begun after it ended with.
fn no_launch_back(launches: &[Launch], at: Instant) -> String {
    let after: Vec<&Launch> = launches.iter().filter(|l| l.begun >= at).collect();
    match after.iter().find_map(|l| l.failed.as_deref()) {
        None if after.is_empty() => "no launch was begun after the kill".to_owned(),
        None => "no launch begun after the kill succeeded".to_owned(),
        Some(why) => format!(
            "none of the {} launches begun after the kill succeeded: {}",
            after.len(),
            why.chars().take(120).collect::<String>()
        ),
    }
}

/// The RPO of `session`'s recording: how far `seen`, the last tick its viewer saw, is ahead of
/// the last tick the recording holds, in ms (0 when it holds `seen`).
async fn rpo(
    bin: &std::path::Path,
    state: &std::path::Path,
    session: &str,
    seen: Option<u64>,
) -> Result<f64> {
    let seen = seen.context("its viewer saw no tick")?;
    let out = tokio::process::Command::new(bin)
        .args(["recording", "export", "--state-dir"])
        .arg(state)
        .arg(session)
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .context("salsa recording export")?;
    if !out.status.success() {
        bail!(
            "salsa recording export {session} exited {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let recorded =
        last_tick(&String::from_utf8_lossy(&out.stdout)).context("its recording holds no tick")?;
    Ok(seen.saturating_sub(recorded) as f64)
}

/// The largest `T-<13 digits>` in `text`.
pub fn last_tick(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    let mut best = None;
    let mut from = 0;
    while let Some(i) = text[from..].find("T-") {
        let start = from + i + 2;
        let digits = bytes[start..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if digits == 13
            && let Ok(t) = text[start..start + 13].parse::<u64>()
        {
            best = best.max(Some(t));
        }
        from = start;
    }
    best
}

/// The adapter of `session`, a child of `pid`.
fn adapter_of(pid: u32, session: &str) -> Result<u32> {
    let mut found = Vec::new();
    for child in children_of(pid, "adapter") {
        let cmdline = std::fs::read(format!("/proc/{child}/cmdline")).unwrap_or_default();
        let args: Vec<&[u8]> = cmdline.split(|&b| b == 0).collect();
        if args
            .windows(2)
            .any(|w| w[0] == b"--session" && w[1] == session.as_bytes())
        {
            found.push(child);
        }
    }
    match found[..] {
        [one] => Ok(one),
        _ => bail!("expected one adapter of {session}, found {found:?}"),
    }
}

/// The one child of `pid` that runs `salsa ROLE`.
fn one_child(pid: u32, role: &str) -> Result<u32> {
    match children_of(pid, role)[..] {
        [one] => Ok(one),
        ref found => bail!("expected one {role} child of salsa serve, found {found:?}"),
    }
}

/// When, at which commit, and on how loaded a machine the run was.
fn run_info(took: Duration) -> Value {
    let out = |cmd: &str, args: &[&str]| {
        std::process::Command::new(cmd)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    };
    let load: Vec<f64> = std::fs::read_to_string("/proc/loadavg")
        .unwrap_or_default()
        .split_whitespace()
        .take(3)
        .filter_map(|v| v.parse().ok())
        .collect();
    json!({
        "at": out("date", &["-u", "+%Y-%m-%d %H:%M UTC"]),
        "commit": out("git", &["rev-parse", "--short=12", "HEAD"]),
        "cpus": std::thread::available_parallelism().map(|n| n.get()).ok(),
        "load": load,
        "seconds": round(took.as_secs_f64()),
        "args": std::env::args().skip(1).collect::<Vec<_>>(),
    })
}

/// The SLOs over `faults`' reports: each one's target, the run's figure, and whether it was met.
///
/// An SLO a fault should give a figure for and didn't (no launch back after its kill, a recording
/// that can't be read) is missed, and its `measured` is null, so that a check on the figure fails
/// too; `missing` names those faults. An SLO no fault of the run applies to (resume success when
/// every fault ends every session, the RPO when none ends one) is met, `applies` false, with a
/// null figure.
pub fn slos(faults: &[Value]) -> Value {
    let sum = |key: &str| faults.iter().filter_map(|f| f[key].as_u64()).sum::<u64>();
    let name = |f: &Value| f["fault"].as_str().unwrap_or("?").to_owned();
    // The worst figure of the faults `applies` picks, or the faults among them that lack one.
    let worst = |applies: &dyn Fn(&Value) -> bool, figure: &dyn Fn(&Value) -> Option<f64>| {
        let of: Vec<&Value> = faults.iter().filter(|f| applies(f)).collect();
        let missing: Vec<String> = of
            .iter()
            .filter(|f| figure(f).is_none())
            .map(|f| name(f))
            .collect();
        let max = of
            .iter()
            .filter_map(|f| figure(f))
            .fold(None, |m: Option<f64>, v| Some(m.map_or(v, |m| m.max(v))));
        (
            !of.is_empty(),
            if missing.is_empty() { max } else { None },
            missing,
        )
    };
    let unexpected = sum("unexpected_ended");
    let expected = sum("expected_survivors");
    // Survivors within what each failure leaves standing.
    let survived = faults
        .iter()
        .map(|f| {
            let all = f["survived"].as_u64().unwrap_or(0);
            all.saturating_sub(f["survived_unexpectedly"].as_u64().unwrap_or(0))
        })
        .sum::<u64>();
    let ratio = (expected > 0).then(|| round_to(survived as f64 / expected as f64, 4));
    let resume = worst(&|f| f["resumed"].as_u64().unwrap_or(0) > 0, &|f| {
        f["resume_ms"]["p95"].as_f64()
    });
    let launch = worst(&|_| true, &|f| f["launch_back_ms"].as_f64());
    let rpo = worst(&|f| f["expected_ended"].as_u64().unwrap_or(0) > 0, &|f| {
        f["rpo_ms"].as_f64()
    });
    let slo = |what: &str,
               target: String,
               applies: bool,
               measured: Value,
               missing: &[String],
               within: &dyn Fn(f64) -> bool| {
        let met = !applies || (missing.is_empty() && measured.as_f64().is_some_and(within));
        json!({
            "what": what, "target": target, "applies": applies, "measured": measured,
            "missing": missing, "met": met,
        })
    };
    let none: [String; 0] = [];
    json!({
        "unexpected_ended": slo(
            "Salsa-caused terminations: sessions a failure ended outside its blast radius",
            "0".into(),
            !faults.is_empty(),
            json!(unexpected),
            &none,
            &|n| n == 0.0,
        ),
        "resumed_ratio": slo(
            "Resume success: the sessions each failure leaves standing that their own shell answered again",
            format!("≥ {RESUMED_RATIO_MIN}"),
            expected > 0,
            json!(ratio),
            &none,
            &|r| r >= RESUMED_RATIO_MIN,
        ),
        "resume_p95_ms": slo(
            "Resume time, p95: from the kill until a viewer is attached again (each failure's worst)",
            format!("≤ {RESUME_P95_MAX_MS} ms"),
            resume.0,
            json!(resume.1),
            &resume.2,
            &|p| p <= RESUME_P95_MAX_MS,
        ),
        "launch_back_max_ms": slo(
            "Launch availability: from the kill until a launch begun after it succeeds (the worst failure)",
            format!("≤ {LAUNCH_BACK_MAX_MS} ms"),
            launch.0,
            json!(launch.1),
            &launch.2,
            &|ms| ms <= LAUNCH_BACK_MAX_MS,
        ),
        "rpo_max_ms": slo(
            "Recording RPO: how far what a person saw is ahead of what the recording holds, when a failure ends the session (the worst)",
            format!("≤ {RPO_MAX_MS} ms"),
            rpo.0,
            json!(rpo.1),
            &rpo.2,
            &|ms| ms <= RPO_MAX_MS,
        ),
    })
}

/// The SLO report's Markdown, from the bench's JSON.
pub fn render(report: &Value) -> String {
    let mut md = String::new();
    let num = |v: &Value| match v {
        Value::Null => "–".to_owned(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    };
    let ms = |v: &Value| match v {
        Value::Null => "–".to_owned(),
        v => format!("{} ms", num(v)),
    };
    let run = &report["run"];
    let faults: Vec<Fault> = report["faults"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["fault"].as_str())
        .filter_map(|name| <Fault as clap::ValueEnum>::from_str(name, false).ok())
        .collect();
    let listed = |of: &mut dyn Iterator<Item = &'static str>| {
        let of: Vec<&str> = of.collect();
        match of.split_last() {
            None => "–".to_owned(),
            Some((last, [])) => (*last).to_owned(),
            Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        }
    };
    md.push_str("# Phase 1's SLOs under failure\n\n");
    md.push_str(&format!(
        "The Phase 1 chaos suite's kill -9 of each process (`docs/design/reliability-and-scale.md` \
         §6), on one node (SQLite): `salsa-dev bench chaos` kills {}{}, \
         under people's terminal sessions with every viewer attached, while a launch is begun \
         every 250 ms.",
        listed(&mut faults.iter().map(|f| f.process())),
        if faults.len() > 1 { " in turn" } else { "" },
    ));
    if faults.iter().any(|f| f.stops_serve()) {
        md.push_str(&format!(
            " After the death of {} it starts salsa serve again, as the operator guide's systemd \
             unit does (`RestartSec=1s`).",
            listed(
                &mut faults
                    .iter()
                    .filter(|f| f.stops_serve())
                    .map(|f| f.process())
            ),
        ));
    }
    md.push_str(
        " Its doc comment (`crates/salsa-dev/src/bench/chaos.rs`) says how each figure is taken. \
         The whole suite runs on `main` every day (`sandbox.chaos`), and holds each SLO below \
         to its target.",
    );
    let left_out = Fault::ALL.iter().filter(|f| !faults.contains(f)).count();
    if left_out > 0 {
        md.push_str(&format!(
            " This run is part of the suite: {} of its {} faults, without {}.",
            faults.len(),
            Fault::ALL.len(),
            listed(
                &mut Fault::ALL
                    .iter()
                    .filter(|f| !faults.contains(f))
                    .map(|f| f.name())
            ),
        ));
    }
    md.push_str("\n\n");
    let written_by = match run["args"].as_array() {
        Some(args) => format!(
            " Written by `salsa-dev {}`.",
            args.iter()
                .filter_map(|a| a.as_str())
                .map(|a| {
                    if a.is_empty()
                        || a.contains(|c: char| c.is_whitespace() || "'\"$`\\".contains(c))
                    {
                        format!("'{}'", a.replace('\'', "'\\''"))
                    } else {
                        a.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        ),
        None => String::new(),
    };
    md.push_str(&format!(
        "This run: {}, commit `{}`, {} sessions held, {} CPUs, load {}; it took {} s.{written_by}\n\n",
        run["at"].as_str().unwrap_or("–"),
        run["commit"].as_str().unwrap_or("–"),
        num(&report["sessions"]),
        num(&run["cpus"]),
        run["load"]
            .as_array()
            .map(|l| l.iter().map(num).collect::<Vec<_>>().join(", "))
            .unwrap_or_default(),
        num(&run["seconds"]),
    ));
    md.push_str("## The SLOs\n\n| SLO | Target | This run | Met |\n|---|---|---|---|\n");
    if let Some(slos) = report["slos"].as_object() {
        for (key, slo) in slos {
            md.push_str(&format!(
                "| {} | {} | {} | {} |\n",
                slo["what"].as_str().unwrap_or_default(),
                slo["target"].as_str().unwrap_or_default(),
                match slo["missing"].as_array().filter(|m| !m.is_empty()) {
                    Some(missing) => format!(
                        "– (none from {})",
                        missing
                            .iter()
                            .filter_map(|m| m.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    None if slo["applies"] == false =>
                        "– (no failure in this run applies)".to_owned(),
                    None if key.ends_with("_ms") => ms(&slo["measured"]),
                    None => num(&slo["measured"]),
                },
                if slo["applies"] == false {
                    "n/a"
                } else if slo["met"] == true {
                    "yes"
                } else {
                    "**no**"
                },
            ));
        }
    }
    md.push_str(&format!(
        "\nLaunches over the run: {} of {} succeeded",
        num(&report["launches"]["succeeded"]),
        num(&report["launches"]["begun"]),
    ));
    match report["launches"]["failures"]
        .as_object()
        .filter(|f| !f.is_empty())
    {
        Some(failures) => {
            md.push_str("; those that failed ended with:\n\n");
            for (why, n) in failures {
                md.push_str(&format!("- {} × {}\n", num(n), why.replace('\n', " ")));
            }
            md.push('\n');
        }
        None => md.push_str(".\n\n"),
    }
    md.push_str(
        "## Each failure\n\n\
         | kill -9 of | Ends (the operator guide) | Sessions | Ended | Outside the radius | \
         Resumed after a break | Resume p95 | serve exited | serve back | Launch back | RPO |\n\
         |---|---|---|---|---|---|---|---|---|---|---|\n",
    );
    for f in report["faults"].as_array().into_iter().flatten() {
        md.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            f["process"].as_str().unwrap_or_default(),
            f["blast_radius"].as_str().unwrap_or_default(),
            num(&f["sessions"]),
            num(&f["ended"]),
            num(&f["unexpected_ended"]),
            num(&f["resumed"]),
            ms(&f["resume_ms"]["p95"]),
            ms(&f["serve_exit_ms"]),
            ms(&f["serve_back_ms"]),
            ms(&f["launch_back_ms"]),
            ms(&f["rpo_ms"]),
        ));
    }
    let failures: Vec<String> = report["faults"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|f| {
            let name = f["fault"].as_str().unwrap_or_default().to_owned();
            f["failures"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|w| w.as_str())
                .map(move |w| format!("- {name}: {w}\n"))
        })
        .collect();
    if !failures.is_empty() {
        md.push_str("\nWhat went wrong:\n\n");
        md.extend(failures);
    }
    md.push_str(
        "\n## What this report doesn't cover yet\n\n\
         - **Kill p99** is the check `22.killperf`'s measure; an outage across nodes isn't \
         measured here.\n\
         - **Terminations per session-hour** in production need the server's own counts \
         (OpenTelemetry, §6's observability); this run counts each failure's.\n\
         - **Desktops and agents' sessions** in the population, and kill -9 of `salsa frame`, \
         `salsa encode` and the GPU broker.\n\
         - **A full spool, S3 503s and clock skew.**\n\
         - **Initial floods.**\n\
         - **A reconnect storm of 1,000 sessions on a 16 vCPU / 64 GB machine.**\n\
         - **Fuzzing the rest of the parsers, and a standing campaign.**\n",
    );
    md
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_tick_takes_the_largest_whole_tick() {
        let text =
            "printf 'T-%s\\n'\nT-1733800000123\nT-1733800000143\nT-17338000001\nT-1733800000163";
        assert_eq!(last_tick(text), Some(1_733_800_000_163));
        // In a cast, a tick ends at an escape; one cut by a record's end isn't 13 digits.
        assert_eq!(
            last_tick(r#"[0.1,"o","T-1733800000200\r\nT-17338"]"#),
            Some(1_733_800_000_200)
        );
        assert_eq!(last_tick("T-12345678901234"), None);
        assert_eq!(last_tick("no ticks"), None);
    }

    fn fault(name: &str, n: u64, expected_ended: u64, ended: u64, unexpected: u64) -> Value {
        let survivors = n - expected_ended;
        json!({
            "fault": name, "sessions": n, "expected_ended": expected_ended, "ended": ended,
            "unexpected_ended": unexpected, "expected_survivors": survivors,
            "survived": n - ended, "survived_unexpectedly": 0,
            "resumed": if name == "edge" { n - ended } else { 0 },
            "resume_ms": if name == "edge" { json!({"p50": 900.0, "p95": 1200.0, "max": 1300.0}) } else { Value::Null },
            "launch_back_ms": 800.0,
            "rpo_ms": if expected_ended > 0 { json!(20.0) } else { Value::Null },
        })
    }

    #[test]
    fn every_slo_is_met_when_each_failure_ends_only_its_radius() {
        let faults = [
            fault("adapter", 10, 1, 1, 0),
            fault("edge", 10, 0, 0, 0),
            fault("keys", 10, 10, 10, 0),
        ];
        let slos = slos(&faults);
        for (name, slo) in slos.as_object().unwrap() {
            assert_eq!(slo["met"], true, "{name}: {slo}");
        }
        assert_eq!(slos["resumed_ratio"]["measured"], 1.0);
        assert_eq!(slos["resume_p95_ms"]["measured"], 1200.0);
    }

    #[test]
    fn a_session_ended_outside_the_radius_misses_two_slos() {
        // The edge's kill ended one of ten people's terminals.
        let faults = [fault("adapter", 10, 1, 1, 0), fault("edge", 10, 0, 1, 1)];
        let slos = slos(&faults);
        assert_eq!(slos["unexpected_ended"]["measured"], 1);
        assert_eq!(slos["unexpected_ended"]["met"], false);
        // 18 of the 19 sessions the two leave standing.
        assert_eq!(slos["resumed_ratio"]["measured"], 0.9474);
        assert_eq!(slos["resumed_ratio"]["met"], false);
    }

    #[test]
    fn a_failure_with_no_launch_after_it_or_no_rpo_misses_its_slo() {
        let mut keys = fault("keys", 10, 10, 10, 0);
        keys["launch_back_ms"] = Value::Null;
        keys["rpo_ms"] = Value::Null;
        let slos = slos(&[fault("adapter", 10, 1, 1, 0), keys]);
        for name in ["launch_back_max_ms", "rpo_max_ms"] {
            let slo = &slos[name];
            assert_eq!(slo["met"], false, "{name}: {slo}");
            // Null, not the adapter's figure: sandbox.chaos's metric on it fails.
            assert_eq!(slo["measured"], Value::Null, "{name}: {slo}");
            assert_eq!(slo["missing"], json!(["keys"]), "{name}: {slo}");
        }
    }

    #[test]
    fn a_run_that_leaves_no_session_standing_has_no_resume_to_meet() {
        // `--fault keys` alone: every session ends by design.
        let slos = slos(&[fault("keys", 10, 10, 10, 0)]);
        for (name, slo) in slos.as_object().unwrap() {
            assert_eq!(slo["met"], true, "{name}: {slo}");
        }
        assert_eq!(slos["resumed_ratio"]["applies"], false);
        assert_eq!(slos["resumed_ratio"]["measured"], Value::Null);
        assert_eq!(slos["resume_p95_ms"]["applies"], false);
        assert_eq!(slos["rpo_max_ms"]["applies"], true);
        // `--fault edge` alone ends none: no recording to read.
        let slos = slos_of_edge_alone();
        assert_eq!(slos["rpo_max_ms"]["applies"], false);
        assert_eq!(slos["rpo_max_ms"]["met"], true);
        assert_eq!(slos["resumed_ratio"]["met"], true);
    }

    fn slos_of_edge_alone() -> Value {
        slos(&[fault("edge", 10, 0, 0, 0)])
    }

    fn launch(at: Instant, begun_ms: u64, took_ms: u64, failed: Option<&str>) -> Launch {
        let begun = at + Duration::from_millis(begun_ms);
        Launch {
            begun,
            ended: begun + Duration::from_millis(took_ms),
            failed: failed.map(str::to_owned),
        }
    }

    #[test]
    fn the_launches_go_on_until_one_after_the_last_kill_succeeds() {
        let at = Instant::now();
        let before = launch(at, 0, 100, None);
        let kill = at + Duration::from_millis(50);
        // A launch begun before the kill doesn't count, nor one that failed after it.
        let failed = launch(at, 100, 50, Some("connection refused"));
        assert!(!launched_back(&[before, failed], kill, kill));
        let ok = launch(at, 300, 100, None);
        assert!(launched_back(&[ok], kill, kill));
        // Past the SLO's 10 s none begun from then on could meet it.
        assert!(launched_back(&[], kill, kill + Duration::from_secs(10)));
        assert!(!launched_back(
            &[],
            kill,
            kill + Duration::from_millis(9999)
        ));
    }

    #[test]
    fn a_missed_launch_back_says_why() {
        let at = Instant::now();
        let kill = at + Duration::from_millis(50);
        assert_eq!(
            no_launch_back(&[launch(at, 0, 100, None)], kill),
            "no launch was begun after the kill"
        );
        assert_eq!(
            no_launch_back(
                &[
                    launch(at, 100, 50, Some("connection refused")),
                    launch(at, 350, 50, Some("refused again"))
                ],
                kill
            ),
            "none of the 2 launches begun after the kill succeeded: connection refused"
        );
    }

    #[test]
    fn a_part_of_the_suite_is_reported_as_what_it_ran() {
        let mut edge = fault("edge", 10, 0, 0, 0);
        edge["process"] = json!("the edge");
        edge["launch_back_ms"] = Value::Null;
        edge["failures"] = json!(["no launch was begun after the kill"]);
        let faults = vec![edge];
        let slos = slos(&faults);
        let report = json!({
            "sessions": 10, "faults_run": 1, "slos": slos, "faults": faults,
            "run": {"args": ["bench", "chaos", "--fault", "edge", "--report", "my slo.md"]},
            "launches": {"begun": 4, "succeeded": 4, "failures": {}},
        });
        let md = render(&report);
        assert!(md.contains("kills the edge, under"), "{md}");
        assert!(!md.contains("starts salsa serve again"), "{md}");
        assert!(
            md.contains("This run is part of the suite: 1 of its 5 faults, without adapter, keys, dialer and supervisor."),
            "{md}"
        );
        assert!(
            md.contains("Written by `salsa-dev bench chaos --fault edge --report 'my slo.md'`."),
            "{md}"
        );
        assert!(
            md.contains("Launches over the run: 4 of 4 succeeded.\n"),
            "{md}"
        );
        assert!(
            md.contains("| ≤ 10000 ms | – (none from edge) | **no** |"),
            "{md}"
        );
        assert!(
            md.contains("| – (no failure in this run applies) | n/a |"),
            "{md}"
        );
        assert!(
            md.contains("- edge: no launch was begun after the kill\n"),
            "{md}"
        );
    }

    #[test]
    fn a_fault_is_named_on_the_command_line_as_in_the_report() {
        use clap::ValueEnum;
        for f in Fault::ALL {
            assert_eq!(Fault::from_str(f.name(), false), Ok(f));
        }
        assert_eq!(Fault::value_variants(), Fault::ALL);
    }

    #[test]
    fn the_report_says_which_slo_was_missed_and_why() {
        let mut edge = fault("edge", 10, 0, 1, 1);
        edge["failures"] = json!(["session 3 ended outside the blast radius: unknown_session"]);
        let faults = vec![fault("adapter", 10, 1, 1, 0), edge];
        let report =
            json!({"sessions": 10, "faults_run": 2, "slos": slos(&faults), "faults": faults});
        let md = render(&report);
        assert!(
            md.contains("| Salsa-caused terminations: sessions a failure ended outside its blast radius | 0 | 1 | **no** |"),
            "{md}"
        );
        assert!(
            md.contains("- edge: session 3 ended outside the blast radius: unknown_session"),
            "{md}"
        );
    }

    /// The committed report is the rendering of the committed run.
    #[test]
    fn the_slo_report_is_rendered_from_its_run() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/reports");
        let run: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("slo.json")).unwrap()).unwrap();
        let md = std::fs::read_to_string(dir.join("slo.md")).unwrap();
        assert_eq!(
            md,
            render(&run),
            "docs/reports/slo.md isn't slo.json's rendering: write both from one run"
        );
        assert_eq!(run["faults_run"], Fault::ALL.len());
        assert_eq!(run["met"], true, "the committed run missed an SLO");
    }
}
