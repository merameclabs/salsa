//! `salsa-dev bench density`: S7 for SSH on the reference machine. A release
//! `salsa serve --dev` on the test sshd's `dev-ssh`, with `[limits] sessions = 1000` and
//! `calls_per_minute = 100000`. In order:
//! 1. **Idle:** the edge's PSS.
//! 2. **Density:** N terminal sessions, one after another, each running `seq 1 2000` and then
//!    idle, with every viewer kept connected; then N agent sessions, each running one `echo` job.
//!    Each session's PSS is its adapter's (dev stats `pss_kb`) plus the edge's growth per
//!    session: the edge's PSS now, minus its idle PSS, over 2N.
//! 3. **Relay:** four of the terminal sessions each `cat` a 64 MB base64 file at once, then print
//!    an end marker. `cpu_seconds` is the `utime` + `stime` of the supervisor, the keys process,
//!    the edge, the dialer and every adapter over that time (a non-dumpable process's `stat` is
//!    readable), and `vcpu_per_gbps` = `cpu_seconds` / (`mb` × 8 / 1000).
//! 4. **Heavy work,** with `--cgroup-dir` (salsa serve's own delegated cgroup), in two fresh
//!    sessions: a terminal session floods 64 MB of base64, then runs `seq 1 20000`; an agent
//!    session reads a 16 MiB file (`fs_read`), runs a 32 MB job and reads its output to the end,
//!    then a tty job printing `seq 1 300000`. Each class's `memory.stat` `anon` is sampled every
//!    10 ms during its work, then its `pids.peak` and `memory.events` `oom_kill` are read.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use super::{FLOOD_COMMAND, FLOOD_MARKER, FLOOD_TIMEOUT, STEP, Server, children_of, close};
use crate::agent::{AgentFile, Conn, HttpResponse};
use crate::term::Term;
use crate::testenv::Sshd;

/// The relay's sessions, and each one's file.
const RELAY_SESSIONS: usize = 4;
const RELAY_BYTES: u64 = 64_000_000;
/// How often the heavy work's `anon` is sampled.
const SAMPLE: Duration = Duration::from_millis(10);
/// The heavy agent work's file and job.
const HEAVY_FILE_BYTES: usize = 16 * 1024 * 1024;
const HEAVY_JOB: &str = "base64 -w 76 /dev/urandom | head -c 32000000";
const HEAVY_JOB_BYTES: u64 = 32_000_000;

/// What the bench is given.
#[derive(Debug, Clone)]
pub struct Options {
    /// The salsa binary to start: the release build by default.
    pub bin: Option<PathBuf>,
    /// salsa serve's own delegated cgroup (OWN), where each session gets a cgroup.
    pub cgroup_dir: Option<PathBuf>,
    /// Terminal sessions, and as many agent sessions.
    pub sessions: usize,
}

/// The agent API, as the dev principal (`<state>/dev-agent.json`), on one connection.
struct Api {
    agent: AgentFile,
    agent_file: PathBuf,
    key: crate::ticket::PopKey,
    token: String,
    conn: Conn,
}

impl Api {
    async fn open(agent_file: &Path) -> Result<Self> {
        let agent = AgentFile::read(agent_file)?;
        let key = crate::agent::load_key(&agent.key_file)?;
        let token = crate::agent::fetch_token(agent_file, true).await?;
        let conn = Conn::open(&agent.url, None, true).await?;
        Ok(Self {
            agent,
            agent_file: agent_file.to_owned(),
            key,
            token,
            conn,
        })
    }

    /// `METHOD /api/v1PATH` with `body`, with a proof; a new token when the old one has expired.
    async fn call(
        &mut self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<HttpResponse> {
        let path = format!("/api/v1{path}");
        let url = format!("{}{path}", self.agent.url.trim_end_matches('/'));
        let body = body.map(|b| b.to_string());
        for fresh in [false, true] {
            if fresh {
                self.token = crate::agent::fetch_token(&self.agent_file, true).await?;
            }
            let proof = crate::agent::proof(
                &self.key,
                method,
                &url,
                crate::agent::now(),
                &crate::agent::random_jti(),
                Some(&crate::agent::ath(&self.token)),
            );
            let auth = format!("DPoP {}", self.token);
            let mut headers = vec![("Authorization", auth.as_str()), ("DPoP", proof.as_str())];
            if body.is_some() {
                headers.push(("Content-Type", "application/json"));
            }
            let response = self
                .conn
                .request(method, &path, &headers, body.as_deref().map(str::as_bytes))
                .await?;
            if response.status != 401 {
                return Ok(response);
            }
        }
        bail!("{method} {path}: 401 with a fresh token")
    }

    /// The call's JSON body, which must have status `want`.
    async fn expect(
        &mut self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        want: u16,
    ) -> Result<Value> {
        let r = self.call(method, path, body).await?;
        if r.status != want {
            bail!(
                "{method} {path} answered HTTP {}, want {want}: {}",
                r.status,
                r.body_value()
            );
        }
        Ok(r.body_value())
    }
}

/// A process's CPU time so far, in seconds: `utime` + `stime` from `/proc/PID/stat`.
fn cpu_seconds(pid: u32) -> Result<f64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
    let rest = stat
        .rsplit_once(')')
        .context("a stat line without its comm")?
        .1;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // After the comm: state is field 3, utime 14 and stime 15.
    let ticks = |i: usize| -> Result<f64> {
        Ok(fields
            .get(i - 3)
            .context("a short stat line")?
            .parse::<f64>()?)
    };
    let hz = nix::unistd::sysconf(nix::unistd::SysconfVar::CLK_TCK)?.unwrap_or(100) as f64;
    Ok((ticks(14)? + ticks(15)?) / hz)
}

/// The Salsa tree's processes: the supervisor, the keys process, the edge, the dialer and every
/// adapter.
fn tree(supervisor: u32) -> Vec<u32> {
    let mut pids = vec![supervisor];
    for role in ["keys", "edge", "dialer", "adapter"] {
        pids.extend(children_of(supervisor, role));
    }
    pids
}

fn tree_cpu(pids: &[u32]) -> Result<f64> {
    pids.iter().map(|p| cpu_seconds(*p)).sum()
}

/// The session an adapter serves: its `--session` argument.
fn session_of(pid: u32) -> Option<String> {
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let args: Vec<&[u8]> = cmdline.split(|b| *b == 0).collect();
    let i = args.iter().position(|a| *a == b"--session")?;
    Some(String::from_utf8_lossy(args.get(i + 1)?).into_owned())
}

/// `p` (0–100) of `values`, nearest rank.
fn percentile(values: &[f64], p: f64) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    crate::probe::nearest_rank(&sorted, p).unwrap_or(0.0)
}

pub(super) fn round(v: f64, places: i32) -> f64 {
    let f = 10f64.powi(places);
    (v * f).round() / f
}

fn spread(values: &[f64]) -> Value {
    json!({
        "p50": round(percentile(values, 50.0), 3),
        "p99": round(percentile(values, 99.0), 3),
        "max": round(percentile(values, 100.0), 3),
    })
}

/// Samples a session cgroup's `memory.stat` `anon` every [`SAMPLE`] until stopped; its peak, in
/// bytes.
struct Sampler {
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<u64>,
}

impl Sampler {
    fn start(dir: PathBuf) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut peak = 0;
            loop {
                if let Ok(stat) = std::fs::read_to_string(dir.join("memory.stat"))
                    && let Some(anon) = stat
                        .lines()
                        .find_map(|l| l.strip_prefix("anon "))
                        .and_then(|v| v.trim().parse::<u64>().ok())
                {
                    peak = peak.max(anon);
                }
                if flag.load(Ordering::Relaxed) {
                    return peak;
                }
                std::thread::sleep(SAMPLE);
            }
        });
        Self { stop, thread }
    }

    fn finish(self) -> u64 {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.join().unwrap_or(0)
    }
}

/// A heavy session's peaks: `anon` (MiB), `pids.peak` and the OOM kills.
fn peaks(dir: &Path, anon: u64) -> Result<Value> {
    let read = |name: &str| {
        std::fs::read_to_string(dir.join(name))
            .with_context(|| format!("reading {name} in {}", dir.display()))
    };
    let pids_peak: u64 = read("pids.peak")?.trim().parse()?;
    let oom_kills: u64 = read("memory.events")?
        .lines()
        .find_map(|l| l.strip_prefix("oom_kill "))
        .and_then(|v| v.trim().parse().ok())
        .context("memory.events has no oom_kill")?;
    Ok(json!({
        "anon_peak_mib": round(anon as f64 / 1_048_576.0, 1),
        "pids_peak": pids_peak,
        "oom_kills": oom_kills,
    }))
}

/// Runs `work` while every one of `terms` keeps applying diffs and answering pings, so that no
/// held viewer misses a heartbeat.
async fn while_pumping<T>(terms: &mut [Term], work: impl Future<Output = Result<T>>) -> Result<T> {
    let pump = async {
        loop {
            for done in futures_util::future::join_all(
                terms.iter_mut().map(|t| t.pump(Duration::from_millis(100))),
            )
            .await
            {
                if let Err(e) = done {
                    return e;
                }
            }
            if terms.is_empty() {
                std::future::pending::<()>().await;
            }
        }
    };
    tokio::select! {
        out = work => out,
        err = pump => Err::<T, anyhow::Error>(err).context("a held terminal session"),
    }
}

/// Opens an agent session; its handle and its adapter's session id.
async fn agent_session(api: &mut Api, server: &Server) -> Result<(String, String)> {
    let before = server.adapters();
    let opened = api
        .expect(
            "POST",
            "/sessions",
            Some(&json!({"target": "dev-ssh"})),
            201,
        )
        .await?;
    let handle = opened["handle"].as_str().context("no handle")?.to_owned();
    let adapter = server
        .adapters()
        .into_iter()
        .find(|p| !before.contains(p))
        .context("the agent session has no adapter")?;
    let session = session_of(adapter).context("the adapter has no --session")?;
    Ok((handle, session))
}

/// Runs `cmd` as a job and waits for it to exit; its result.
async fn run_job(api: &mut Api, handle: &str, body: Value) -> Result<Value> {
    let mut r = api
        .expect(
            "POST",
            &format!("/sessions/{handle}/jobs"),
            Some(&body),
            201,
        )
        .await?;
    let job = r["job"].as_str().context("no job id")?.to_owned();
    while r["status"] == "running" {
        r = api
            .expect(
                "POST",
                &format!("/sessions/{handle}/jobs/{job}"),
                Some(&json!({"yield_ms": 300_000, "offset": r["next_offset"]})),
                200,
            )
            .await?;
    }
    Ok(r)
}

/// Reads a finished job's output from its start to its end, a page at a time.
async fn read_to_end(api: &mut Api, handle: &str, job: &str) -> Result<u64> {
    let mut offset = 0u64;
    loop {
        let r = api
            .expect(
                "POST",
                &format!("/sessions/{handle}/jobs/{job}"),
                Some(&json!({"offset": offset, "yield_ms": 0, "max_output_tokens": 50_000})),
                200,
            )
            .await?;
        // A cut page continues where its middle was omitted.
        let next = match r["omitted"]["from"].as_u64() {
            Some(from) if from > offset => from,
            _ => r["next_offset"].as_u64().context("no next_offset")?,
        };
        if next <= offset {
            return Ok(offset);
        }
        offset = next;
    }
}

/// Runs the bench and returns its JSON report.
pub async fn run(options: &Options) -> Result<Value> {
    let n = options.sessions;
    if n < RELAY_SESSIONS {
        bail!("--sessions must be at least {RELAY_SESSIONS}");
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
        "bench density: {} against sshd on port {}, {n} sessions of each class",
        bin.display(),
        sshd.info().port
    );
    let files = tempfile::Builder::new()
        .prefix("salsa-density-")
        .tempdir()?;

    // 1. Idle.
    let idle = server.child_pss_mb("edge")?;

    // 2. Density.
    let mut terms: Vec<Term> = Vec::with_capacity(n);
    for i in 0..n {
        let opened = async {
            let mut term = super::shell(&server.swp, 80, 24).await?;
            term.type_text("seq 1 2000\r").await?;
            term.wait_for(STEP, |t| t.text().contains("\n2000\n") && t.at_prompt())
                .await?;
            anyhow::Ok(term)
        };
        let term = while_pumping(&mut terms, opened)
            .await
            .with_context(|| format!("terminal session {i}"))?;
        terms.push(term);
    }
    let mut api = Api::open(&server.dir.path().join("state/dev-agent.json")).await?;
    let mut agents = Vec::with_capacity(n);
    let opened = async {
        for i in 0..n {
            let (handle, session) = agent_session(&mut api, &server).await?;
            let r = run_job(
                &mut api,
                &handle,
                json!({"cmd": format!("echo density-{i}")}),
            )
            .await?;
            if !r["head"]
                .as_str()
                .is_some_and(|h| h.contains(&format!("density-{i}")))
            {
                bail!("agent session {i}'s echo: {r}");
            }
            agents.push((handle, session));
        }
        anyhow::Ok(())
    };
    while_pumping(&mut terms, opened).await?;
    // Every viewer stays connected, and every session idle, while PSS is read.
    let held = server.adapters().len();
    if held < 2 * n {
        bail!("{held} adapters for {} sessions", 2 * n);
    }
    let edge_now = server.child_pss_mb("edge")?;
    let growth = ((edge_now - idle) / (2 * n) as f64).max(0.0);
    let pss = async |server: &Server, session: &str| -> Result<f64> {
        let kb = server.stats(session).await?["pss_kb"]
            .as_f64()
            .context("no pss_kb")?;
        Ok(kb / 1024.0 + growth)
    };
    let ids: Vec<String> = terms.iter().map(|t| t.session_id.clone()).collect();
    let read = async {
        let mut terminal = Vec::with_capacity(n);
        for id in &ids {
            terminal.push(pss(&server, id).await?);
        }
        let mut agent = Vec::with_capacity(n);
        for (_, session) in &agents {
            agent.push(pss(&server, session).await?);
        }
        anyhow::Ok((terminal, agent))
    };
    let (terminal, agent) = while_pumping(&mut terms, read).await?;
    eprintln!(
        "bench density: {n} + {n} sessions; edge {idle} MB idle, {edge_now} MB now; terminal PSS \
         p50 {:.3} MB, agent p50 {:.3} MB",
        percentile(&terminal, 50.0),
        percentile(&agent, 50.0)
    );

    // 3. Relay.
    let file = files.path().join("relay.b64");
    let made = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!(
            "base64 -w 76 /dev/urandom | head -c {RELAY_BYTES} >\"$0\"; echo >>\"$0\""
        ))
        .arg(&file)
        .status()?;
    if !made.success() {
        bail!("making {}: {made}", file.display());
    }
    let file_bytes = std::fs::metadata(&file)?.len();
    let pids = tree(server.pid);
    let (relays, idle_terms) = terms.split_at_mut(RELAY_SESSIONS);
    let relay = async {
        let cpu_before = tree_cpu(&pids)?;
        let start = Instant::now();
        for (i, term) in relays.iter_mut().enumerate() {
            term.type_text(&format!(
                "cat {}; echo RELAY-{i}-$((1+1))-DONE\r",
                file.display()
            ))
            .await?;
        }
        let waits = relays.iter_mut().enumerate().map(|(i, term)| {
            let marker = format!("RELAY-{i}-2-DONE");
            async move {
                term.wait_for(FLOOD_TIMEOUT, |t| {
                    t.screen().lines().concat().contains(&marker)
                })
                .await
            }
        });
        for done in futures_util::future::join_all(waits).await {
            done.context("a relay didn't finish in time")?;
        }
        let seconds = start.elapsed().as_secs_f64();
        anyhow::Ok((seconds, tree_cpu(&pids)? - cpu_before))
    };
    let (seconds, cpu) = while_pumping(idle_terms, relay).await?;
    let mb = (file_bytes * RELAY_SESSIONS as u64) as f64 / 1e6;
    let vcpu_per_gbps = cpu / (mb * 8.0 / 1000.0);
    eprintln!(
        "bench density: relayed {mb:.1} MB in {seconds:.2} s with {cpu:.2} CPU s: {vcpu_per_gbps:.2} \
         vCPU/Gbps"
    );

    // 4. Heavy work.
    let heavy = async {
        let Some(own) = &options.cgroup_dir else {
            return anyhow::Ok(Value::Null);
        };
        // The terminal class.
        let mut term = super::shell(&server.swp, 80, 24).await?;
        let dir = own.join(&term.session_id);
        if !dir.is_dir() {
            bail!(
                "the terminal session {} has no cgroup in {}",
                term.session_id,
                own.display()
            );
        }
        let sampler = Sampler::start(dir.clone());
        term.type_text(FLOOD_COMMAND).await?;
        term.wait_for(FLOOD_TIMEOUT, |t| {
            t.screen().lines().concat().contains(FLOOD_MARKER)
        })
        .await
        .context("the heavy flood didn't finish in time")?;
        term.wait_for(STEP, Term::at_prompt).await?;
        term.type_text("seq 1 20000\r").await?;
        term.wait_for(FLOOD_TIMEOUT, |t| {
            t.text().contains("\n20000\n") && t.at_prompt()
        })
        .await?;
        let terminal_heavy = peaks(&dir, sampler.finish())?;
        close(term).await?;

        // The agent class.
        let big = files.path().join("big.bin");
        let mut data = vec![0u8; HEAVY_FILE_BYTES];
        getrandom::fill(&mut data).map_err(|e| anyhow::anyhow!("random bytes: {e}"))?;
        std::fs::write(&big, &data)?;
        drop(data);
        let (handle, session) = agent_session(&mut api, &server).await?;
        let dir = own.join(&session);
        if !dir.is_dir() {
            bail!(
                "the agent session {session} has no cgroup in {}",
                own.display()
            );
        }
        let sampler = Sampler::start(dir.clone());
        let read = api
            .call(
                "POST",
                &format!("/sessions/{handle}/fs/read"),
                Some(&json!({"path": big.display().to_string()})),
            )
            .await?;
        if read.status != 200 {
            bail!(
                "the 16 MiB fs_read answered HTTP {}: {}",
                read.status,
                read.body_value()
            );
        }
        let r = run_job(
            &mut api,
            &handle,
            json!({"cmd": HEAVY_JOB, "yield_ms": 300_000}),
        )
        .await?;
        let job = r["job"].as_str().context("no job id")?.to_owned();
        let end = read_to_end(&mut api, &handle, &job).await?;
        if end < HEAVY_JOB_BYTES {
            bail!("the 32 MB job's output ended at {end}");
        }
        let r = run_job(
            &mut api,
            &handle,
            json!({"cmd": "seq 1 300000", "tty": true, "yield_ms": 300_000}),
        )
        .await?;
        if r["status"] != "exited" {
            bail!("the tty job: {r}");
        }
        let agent_heavy = peaks(&dir, sampler.finish())?;
        api.call("DELETE", &format!("/sessions/{handle}"), None)
            .await?;
        eprintln!("bench density: heavy terminal {terminal_heavy}, agent {agent_heavy}");
        Ok(json!({"terminal": terminal_heavy, "agent": agent_heavy}))
    };
    let heavy = while_pumping(&mut terms, heavy).await?;

    for term in terms {
        close(term).await?;
    }
    Ok(json!({
        "sessions": n,
        "edge_pss_per_session_mb": round(growth, 3),
        "edge_idle_pss_mb": idle,
        "terminal_session_pss_mb": spread(&terminal),
        "agent_session_pss_mb": spread(&agent),
        "relay": {
            "sessions": RELAY_SESSIONS,
            "mb": round(mb, 1),
            "seconds": round(seconds, 3),
            "cpu_seconds": round(cpu, 3),
            "vcpu_per_gbps": round(vcpu_per_gbps, 3),
        },
        "heavy": heavy,
    }))
}
