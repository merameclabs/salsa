//! Benches against a test sshd and a release `salsa serve` (real binaries, real processes).
//!
//! `salsa-dev bench ssh`:
//! - `open_ms`: 20 sequential sessions, from `Open` sent to the first `Diff`;
//! - `echo_ms`: under `cat >/dev/null` (cooked mode), one printable character at a time, from
//!   `Key` sent to its echo in the client's model: 20 warm-ups, then 300 samples, with a newline
//!   after every 60;
//! - `flood_mb_s`: 64 MB of base64 through the session, divided by the time until the end
//!   marker shows in the client's model (the session's `pty_bytes` must reach 64 MB);
//! - `adapter_pss_mb`, `edge_pss_mb`, `supervisor_pss_mb`, `dialer_pss_mb`: PSS while one idle
//!   session is open. `salsa serve` is the supervisor; the edge and the dialer are its children.
//!   The adapter is sandboxed and not dumpable, so it reports its own PSS in its dev stats;
//! - `orphans`: adapters still alive 3 s after every session was closed with `Close`.
//!
//! `salsa-dev bench term` (with a headless client that applies diffs to its own
//! libghostty-vt):
//! - `echo_ms`: as above;
//! - `ctrl_c_ms`: run `yes`, send Ctrl-C after 2 s, and time until the prompt shows in the
//!   client's model and the rows stop changing; 10 trials;
//! - `flood`: during 5 s of `yes` with one 80×24 viewer, the `Diff` bytes received (`client_mb`)
//!   and `diffs_per_s`;
//! - `flood_mb_s`: as above;
//! - `divergent_cells`: every fixture plus 200 seeded random 64 KiB streams, replayed through
//!   engine, diff and client model, counting the cells that differ after each diff;
//! - `adapter_pss_mb`: a 200×60 session after `seq 1 100000`.
//!
//! `salsa-dev bench record` (the recording spool, through the dev recording endpoint):
//! - `recorded_mb_s`: a flood (64 MB of base64) between two markers; the output bytes
//!   captured, over the time from the command's Enter until every one is durable
//!   (`durable_output_bytes` reaches `output_bytes` with `pending_bytes` 0, polled every 5 ms).
//!   Not `seq 1 8000000`: its eight million short lines pass through this box's PTY at about
//!   42 MB/s before any of Salsa sees them, so the spool's rate wouldn't show;
//! - `lost_records`: the endpoint's, after that flood;
//! - `durable_ms`: 50 short `echo`s, each from its output on the client's screen until the
//!   endpoint reports `pending_bytes` 0;
//! - `cast_mb_s`: the flood's recording file size, over the time to download its cast from
//!   the API's `recording_cast` (`GET /api/v1/recordings/{id}/cast`) after the session closed.
//!
//! `salsa-dev bench playback` (the records endpoint): the same flood, until
//! its recording holds 64 MB, then the session closed and one download of the API's
//! `recording_records` (`GET /api/v1/recordings/{id}/records`) to its end marker:
//! - `records_first_byte_ms`: from the request to the body's first byte (the edge verifies the
//!   whole recording first);
//! - `records_mb_s`: the recording's size over the time to the body's end (two passes over it);
//! - `records_rss_mb`: the edge's highest `VmRSS`, sampled every 20 ms during the download, less
//!   its `VmRSS` just before.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::client::get_json;

mod chaos;
mod density;
mod relay;
mod restart;
mod restart_desktops;
use crate::probe::percentile_ms;
use crate::term::{Term, TermEvent};
use crate::testenv::Sshd;
pub use chaos::{
    Fault as ChaosFault, Options as ChaosOptions, render as chaos_report, run as chaos,
};
pub use density::{Options as DensityOptions, run as density};
pub use relay::{Options as RelayOptions, run as relay};
pub use restart::{Options as RestartOptions, run as restart};
pub use restart_desktops::{Options as RestartDesktopsOptions, run as restart_desktops};

const OPEN_SAMPLES: usize = 20;
const ECHO_WARMUP: usize = 20;
const ECHO_SAMPLES: usize = 300;
const ECHO_LINE: usize = 60;
const FLOOD_BYTES: u64 = 64_000_000;
const FLOOD_COMMAND: &str =
    "base64 -w 76 /dev/urandom | head -c 64000000; echo __SALSA_FLOOD_$((1+1))__\r";
const FLOOD_MARKER: &str = "__SALSA_FLOOD_2__";
const STEP: Duration = Duration::from_secs(10);
const FLOOD_TIMEOUT: Duration = Duration::from_secs(120);
/// How long after the last `Close` an adapter counts as an orphan.
const ORPHAN_GRACE: Duration = Duration::from_secs(3);
const CTRL_C_TRIALS: usize = 10;
/// How long `yes` runs before each Ctrl-C.
const CTRL_C_AFTER: Duration = Duration::from_secs(2);
/// The rows must stay unchanged this long after the prompt shows.
const STILL_FOR: Duration = Duration::from_millis(300);
const YES_FLOOD: Duration = Duration::from_secs(5);
const RANDOM_STREAMS: u64 = 200;
const RECORD_COMMAND: &str = "printf 'REC-%s\\n' BEGIN; base64 -w 76 /dev/urandom | head -c 64000000; \
                              echo; printf 'REC-%s\\n' END\r";
const RECORD_MARKER: &str = "REC-END";
const DURABLE_SAMPLES: usize = 50;
/// How often the recording endpoint is polled.
const RECORD_POLL: Duration = Duration::from_millis(5);
const RANDOM_STREAM_BYTES: usize = 64 * 1024;

/// A running `salsa serve`, stopped on drop.
struct Server {
    child: Child,
    pid: u32,
    swp: String,
    url: String,
    dir: tempfile::TempDir,
}

impl Server {
    fn start(bin: &Path, sshd: &Sshd) -> Result<Self> {
        Self::start_with(bin, sshd, "")
    }

    /// [`Server::start`], with `tables` first in its config.
    fn start_with(bin: &Path, sshd: &Sshd, tables: &str) -> Result<Self> {
        let dir = tempfile::Builder::new().prefix("salsa-bench-").tempdir()?;
        let info = sshd.info();
        let config = dir.path().join("salsa.toml");
        std::fs::write(
            &config,
            format!("{tables}{}", info.target_toml("dev-ssh", &info.pin())),
        )?;
        info.allow("dev-ssh")?;
        let web = dir.path().join("web");
        std::fs::create_dir_all(web.join("app"))?;
        std::fs::write(
            web.join("app/index.html"),
            "<div data-testid=\"app\"></div>",
        )?;
        let (child, swp, url) = spawn_serve(bin, dir.path(), "127.0.0.1:0")?;
        // Sessions log in with certificates from the server's user CA, made before it
        // listened.
        info.trust_state(&dir.path().join("state"))?;
        Ok(Self {
            pid: child.id(),
            swp,
            url,
            child,
            dir,
        })
    }

    /// The address salsa serve listens on, to start it again on (the chaos suite).
    fn listen(&self) -> Result<String> {
        url::Url::parse(&self.url)
            .ok()
            .and_then(|u| Some(format!("{}:{}", u.host_str()?, u.port()?)))
            .with_context(|| format!("no address in {}", self.url))
    }

    /// Takes `started` ([`spawn_serve`]'s, on this server's directory and [`Server::listen`]) as
    /// this server, once the last salsa serve has exited, as a service manager starts it again.
    fn replace(&mut self, started: (Child, String, String)) -> Result<()> {
        let (child, swp, url) = started;
        self.pid = child.id();
        self.child = child;
        if swp != self.swp || url != self.url {
            bail!(
                "salsa serve started again at {url} ({swp}), not {}",
                self.url
            );
        }
        Ok(())
    }

    /// The state directory.
    fn state(&self) -> PathBuf {
        self.dir.path().join("state")
    }

    /// The server's live adapter processes.
    fn adapters(&self) -> Vec<u32> {
        adapters_of(self.pid)
    }

    /// The PSS of the server's only adapter, `session_id`'s. The sandbox hides its
    /// `/proc/PID/smaps_rollup`, so it comes from the adapter's own dev stats.
    async fn adapter_pss_mb(&self, session_id: &str) -> Result<f64> {
        let adapters = self.adapters();
        if adapters.len() != 1 {
            bail!("expected one adapter with one session open, found {adapters:?}");
        }
        let kb = self.stats(session_id).await?["pss_kb"]
            .as_f64()
            .context("the adapter's stats have no pss_kb")?;
        Ok(round_mb(kb))
    }

    /// The PSS of the server's one child that runs `role`: `edge` or `dialer`.
    fn child_pss_mb(&self, role: &str) -> Result<f64> {
        let children = children_of(self.pid, role);
        let [child] = children.as_slice() else {
            bail!("expected one {role} child of salsa serve, found {children:?}");
        };
        pss_mb(*child)
    }

    /// A session's recorder (`GET /api/dev/sessions/{id}/recording`).
    async fn recording(&self, session_id: &str) -> Result<serde_json::Value> {
        get_json(
            &self.url,
            &format!("/api/dev/sessions/{session_id}/recording"),
            true,
        )
        .await
    }

    /// Polls the recorder every [`RECORD_POLL`] until `done` holds; returns its last answer.
    async fn recording_until(
        &self,
        session_id: &str,
        limit: Duration,
        done: impl Fn(&serde_json::Value) -> bool,
    ) -> Result<serde_json::Value> {
        let deadline = Instant::now() + limit;
        loop {
            let r = self.recording(session_id).await?;
            if done(&r) {
                return Ok(r);
            }
            if Instant::now() > deadline {
                bail!("the recorder didn't get there in {limit:?}: {r}");
            }
            tokio::time::sleep(RECORD_POLL).await;
        }
    }

    /// A session's dev stats (`GET /api/dev/sessions/{id}/stats`).
    async fn stats(&self, session_id: &str) -> Result<serde_json::Value> {
        get_json(
            &self.url,
            &format!("/api/dev/sessions/{session_id}/stats"),
            true,
        )
        .await
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Starts `salsa serve --dev` on `dir`'s state, config and web root, listening on `listen`, and
/// reads its startup line: the child, its SWP URL and its URL.
fn spawn_serve(bin: &Path, dir: &Path, listen: &str) -> Result<(Child, String, String)> {
    let mut child = Command::new(bin)
        .args(["serve", "--dev", "--listen", listen, "--state-dir"])
        .arg(dir.join("state"))
        .arg("--web-root")
        .arg(dir.join("web"))
        .arg("--config")
        .arg(dir.join("salsa.toml"))
        .env(
            "RUST_LOG",
            std::env::var("RUST_LOG").unwrap_or_else(|_| "warn".into()),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| format!("starting {}", bin.display()))?;
    let mut line = String::new();
    BufReader::new(child.stdout.take().context("no stdout")?).read_line(&mut line)?;
    let startup: serde_json::Value = match serde_json::from_str(&line) {
        Ok(startup) => startup,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            bail!("{} printed {line:?}", bin.display());
        }
    };
    let field = |name: &str| {
        startup[name]
            .as_str()
            .map(str::to_owned)
            .with_context(|| format!("no {name} in {line:?}"))
    };
    Ok((child, field("swp")?, field("url")?))
}

/// The children of `pid` that run `adapter`.
pub fn adapters_of(pid: u32) -> Vec<u32> {
    children_of(pid, "adapter")
}

/// The children of `pid` that run `salsa ROLE`: `edge`, `dialer` or `adapter`.
pub fn children_of(pid: u32, role: &str) -> Vec<u32> {
    let mut found = Vec::new();
    let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
        return found;
    };
    for task in tasks.flatten() {
        let list = std::fs::read_to_string(task.path().join("children")).unwrap_or_default();
        for child in list
            .split_whitespace()
            .filter_map(|p| p.parse::<u32>().ok())
        {
            let cmdline = std::fs::read(format!("/proc/{child}/cmdline")).unwrap_or_default();
            if cmdline.split(|&b| b == 0).nth(1) == Some(role.as_bytes()) {
                found.push(child);
            }
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

/// PSS in MB (kB / 1024), from `/proc/PID/smaps_rollup`.
fn pss_mb(pid: u32) -> Result<f64> {
    let rollup = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup"))?;
    let kb: f64 = rollup
        .lines()
        .find_map(|l| l.strip_prefix("Pss:"))
        .and_then(|v| v.split_whitespace().next())
        .and_then(|v| v.parse().ok())
        .context("no Pss line")?;
    Ok(round_mb(kb))
}

/// kB as MB, to three decimals.
fn round_mb(kb: f64) -> f64 {
    (kb / 1024.0 * 1000.0).round() / 1000.0
}

/// The `salsa` binary: `$SALSA_BIN`, or the one next to this executable.
fn salsa_bin() -> Result<PathBuf> {
    if let Some(bin) = std::env::var_os("SALSA_BIN") {
        return Ok(bin.into());
    }
    let exe = std::env::current_exe()?;
    let bin = exe.with_file_name("salsa");
    if !bin.is_file() {
        bail!(
            "{} is missing; build it (cargo build --release -p salsa) or set SALSA_BIN",
            bin.display()
        );
    }
    Ok(bin)
}

async fn shell(swp: &str, cols: u16, rows: u16) -> Result<Term> {
    let (mut term, _) = Term::open(swp, true, "dev-ssh", cols, rows).await?;
    term.wait_for(STEP, Term::at_prompt).await?;
    Ok(term)
}

async fn close(mut term: Term) -> Result<()> {
    term.close().await?;
    term.wait_closed(STEP).await?;
    Ok(())
}

fn summary(samples: &[Duration]) -> serde_json::Value {
    serde_json::json!({
        "p50": percentile_ms(samples, 50.0),
        "p95": percentile_ms(samples, 95.0),
        "n": samples.len(),
    })
}

/// Echo latency under `cat >/dev/null`: `Key` sent → the character in the client's model.
async fn echo(swp: &str) -> Result<Vec<Duration>> {
    let mut term = shell(swp, 80, 24).await?;
    term.type_text("cat >/dev/null\r").await?;
    term.wait_for(STEP, |t| t.cursor_row_is("")).await?;
    // Let cat start reading before the first sample.
    term.pump(Duration::from_millis(200)).await?;
    let mut echoes = Vec::with_capacity(ECHO_SAMPLES);
    let mut line = String::new();
    for i in 0..ECHO_WARMUP + ECHO_SAMPLES {
        let c = char::from(b'a' + (i % 26) as u8);
        line.push(c);
        let start = Instant::now();
        term.type_text(&c.to_string()).await?;
        term.wait_for(STEP, |t| t.cursor_row_is(&line)).await?;
        if i >= ECHO_WARMUP {
            echoes.push(start.elapsed());
        }
        if (i + 1) % ECHO_LINE == 0 {
            term.type_text("\r").await?;
            term.wait_for(STEP, |t| t.cursor_row_is("")).await?;
            line.clear();
        }
    }
    close(term).await?;
    Ok(echoes)
}

/// 64 MB of base64 through the session; returns MB/s.
async fn flood(server: &Server) -> Result<(f64, Term)> {
    let mut term = shell(&server.swp, 80, 24).await?;
    let start = Instant::now();
    term.type_text(FLOOD_COMMAND).await?;
    // `head -c` cuts the last line short, so the marker may wrap onto the next row: search the
    // rows joined. The echoed command line holds `$((1+1))`, not the marker.
    term.wait_for(FLOOD_TIMEOUT, |t| {
        t.screen().lines().concat().contains(FLOOD_MARKER)
    })
    .await
    .context("the flood didn't finish in time")?;
    let flood_s = start.elapsed().as_secs_f64();
    let pty_bytes = server.stats(&term.session_id).await?["pty_bytes"]
        .as_u64()
        .unwrap_or(0);
    if pty_bytes < FLOOD_BYTES {
        bail!("the flood delivered only {pty_bytes} bytes to the terminal");
    }
    term.wait_for(STEP, Term::at_prompt).await?;
    Ok((
        ((FLOOD_BYTES as f64 / 1e6 / flood_s) * 100.0).round() / 100.0,
        term,
    ))
}

/// Runs `bench ssh` and returns its JSON report.
pub async fn ssh() -> Result<serde_json::Value> {
    let bin = salsa_bin()?;
    let sshd = Sshd::start()?;
    let server = Server::start(&bin, &sshd)?;
    eprintln!(
        "bench ssh: {} against sshd on port {}",
        bin.display(),
        sshd.info().port
    );

    // open_ms: the launch request → first Diff, on fresh connections (the ticket path included).
    let mut opens = Vec::with_capacity(OPEN_SAMPLES);
    for _ in 0..OPEN_SAMPLES {
        let start = Instant::now();
        let (mut term, _) = Term::open(&server.swp, true, "dev-ssh", 80, 24).await?;
        tokio::time::timeout(STEP, term.next()).await??;
        opens.push(start.elapsed());
        close(term).await?;
    }
    eprintln!("bench ssh: open p50 {:.3} ms", percentile_ms(&opens, 50.0));

    let echoes = echo(&server.swp).await?;
    eprintln!(
        "bench ssh: echo p50 {:.3} ms, p95 {:.3} ms",
        percentile_ms(&echoes, 50.0),
        percentile_ms(&echoes, 95.0)
    );

    let (flood_mb_s, mut term) = flood(&server).await?;
    eprintln!("bench ssh: flood {flood_mb_s} MB/s");

    // PSS with this one idle session open.
    term.pump(Duration::from_millis(500)).await?;
    let adapter_pss_mb = server.adapter_pss_mb(&term.session_id).await?;
    let edge_pss_mb = server.child_pss_mb("edge")?;
    let supervisor_pss_mb = pss_mb(server.pid)?;
    let dialer_pss_mb = server.child_pss_mb("dialer")?;
    eprintln!(
        "bench ssh: PSS adapter {adapter_pss_mb} MB, edge {edge_pss_mb} MB, supervisor \
         {supervisor_pss_mb} MB, dialer {dialer_pss_mb} MB"
    );
    close(term).await?;

    // orphans.
    tokio::time::sleep(ORPHAN_GRACE).await;
    let orphans = server.adapters().len();

    Ok(serde_json::json!({
        "open_ms": summary(&opens),
        "echo_ms": summary(&echoes),
        "flood_mb_s": flood_mb_s,
        "adapter_pss_mb": adapter_pss_mb,
        "edge_pss_mb": edge_pss_mb,
        "supervisor_pss_mb": supervisor_pss_mb,
        "dialer_pss_mb": dialer_pss_mb,
        "orphans": orphans,
    }))
}

/// One Ctrl-C trial: `yes` for [`CTRL_C_AFTER`], then Ctrl-C; the time until the prompt shows
/// and the screen then stays still for [`STILL_FOR`].
async fn ctrl_c(term: &mut Term) -> Result<Duration> {
    term.type_text("yes\r").await?;
    term.pump(CTRL_C_AFTER).await?;
    let start = Instant::now();
    term.ctrl('c').await?;
    let mut prompt_at: Option<Duration> = None;
    let mut last = term.screen();
    let deadline = tokio::time::Instant::now() + STEP;
    loop {
        let wait = if prompt_at.is_some() { STILL_FOR } else { STEP };
        match tokio::time::timeout(wait, term.next()).await {
            Err(_) if prompt_at.is_some() => break,
            Err(_) => bail!("no prompt within {STEP:?} of Ctrl-C:\n{}", term.text()),
            Ok(event) => match event? {
                TermEvent::Closed(closed) => bail!("the session closed: {closed:?}"),
                TermEvent::Diff(_) => {
                    let screen = term.screen();
                    if !screen.same_cells(&last) {
                        // The rows changed: the prompt counts from the latest change.
                        prompt_at = term.at_prompt().then(|| start.elapsed());
                    }
                    last = screen;
                }
            },
        }
        if tokio::time::Instant::now() > deadline {
            bail!("the screen kept changing after Ctrl-C");
        }
    }
    prompt_at.context("no prompt after Ctrl-C")
}

/// Runs `bench term` and returns its JSON report.
pub async fn term() -> Result<serde_json::Value> {
    let bin = salsa_bin()?;
    let sshd = Sshd::start()?;
    let server = Server::start(&bin, &sshd)?;
    eprintln!(
        "bench term: {} against sshd on port {}",
        bin.display(),
        sshd.info().port
    );

    let echoes = echo(&server.swp).await?;
    eprintln!(
        "bench term: echo p50 {:.3} ms, p95 {:.3} ms",
        percentile_ms(&echoes, 50.0),
        percentile_ms(&echoes, 95.0)
    );

    let mut term = shell(&server.swp, 80, 24).await?;
    let mut ctrl_cs = Vec::with_capacity(CTRL_C_TRIALS);
    for _ in 0..CTRL_C_TRIALS {
        ctrl_cs.push(ctrl_c(&mut term).await?);
    }
    eprintln!(
        "bench term: ctrl-c p50 {:.3} ms, p95 {:.3} ms",
        percentile_ms(&ctrl_cs, 50.0),
        percentile_ms(&ctrl_cs, 95.0)
    );

    // 5 s of `yes` to one 80×24 viewer.
    term.type_text("yes\r").await?;
    term.wait_for(STEP, |t| t.text().contains("y\ny\ny"))
        .await?;
    let (bytes0, diffs0) = (term.bytes, term.diffs);
    term.pump(YES_FLOOD).await?;
    let (bytes, diffs) = (term.bytes - bytes0, term.diffs - diffs0);
    term.ctrl('c').await?;
    term.wait_for(STEP, Term::at_prompt).await?;
    let client_mb = (bytes as f64 / 1e6 * 1000.0).round() / 1000.0;
    let diffs_per_s = ((diffs as f64 / YES_FLOOD.as_secs_f64()) * 10.0).round() / 10.0;
    eprintln!("bench term: yes flood {client_mb} MB in {diffs} diffs");
    close(term).await?;

    let (flood_mb_s, term) = flood(&server).await?;
    eprintln!("bench term: base64 flood {flood_mb_s} MB/s");
    close(term).await?;

    let divergent_cells = divergence()?;
    eprintln!("bench term: {divergent_cells} divergent cells");

    // PSS of a 200×60 session with full scrollback.
    let mut term = shell(&server.swp, 200, 60).await?;
    term.type_text("seq 1 100000\r").await?;
    term.wait_for(FLOOD_TIMEOUT, |t| {
        t.text().contains("\n100000\n") && t.at_prompt()
    })
    .await?;
    term.pump(Duration::from_millis(500)).await?;
    let adapter_pss_mb = server.adapter_pss_mb(&term.session_id).await?;
    eprintln!("bench term: adapter PSS {adapter_pss_mb} MB");
    close(term).await?;

    Ok(serde_json::json!({
        "echo_ms": summary(&echoes),
        "ctrl_c_ms": summary(&ctrl_cs),
        "flood": {"client_mb": client_mb, "diffs_per_s": diffs_per_s},
        "flood_mb_s": flood_mb_s,
        "divergent_cells": divergent_cells,
        "adapter_pss_mb": adapter_pss_mb,
    }))
}

/// Everything captured is durable, and nothing waits.
fn all_durable(r: &serde_json::Value) -> bool {
    r["pending_bytes"] == 0 && r["durable_output_bytes"] == r["output_bytes"]
}

/// Waits until `salsa recording verify` calls the flood's recording (session `id`'s) complete:
/// its size in bytes.
async fn complete_size(server: &Server, bin: &Path, id: &str) -> Result<u64> {
    let state = server.dir.path().join("state");
    let complete = || -> Result<bool> {
        let out = Command::new(bin)
            .args(["recording", "verify", id, "--json", "--state-dir"])
            .arg(&state)
            .output()?;
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
        Ok(v["state"] == "complete")
    };
    let deadline = Instant::now() + STEP;
    while !complete()? {
        if Instant::now() > deadline {
            bail!("the flood's recording isn't complete");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let file = state.join("spool").join(format!("{id}.rec"));
    Ok(std::fs::metadata(&file)?.len())
}

/// Runs `bench record` and returns its JSON report.
pub async fn record() -> Result<serde_json::Value> {
    let bin = salsa_bin()?;
    let sshd = Sshd::start()?;
    let server = Server::start(&bin, &sshd)?;
    eprintln!(
        "bench record: {} against sshd on port {}",
        bin.display(),
        sshd.info().port
    );

    // The flood, from its Enter until every byte of it is durable.
    let mut term = shell(&server.swp, 80, 24).await?;
    let id = term.session_id.clone();
    let before = server.recording_until(&id, STEP, all_durable).await?["output_bytes"]
        .as_u64()
        .unwrap_or(0);
    let start = Instant::now();
    term.type_text(RECORD_COMMAND).await?;
    term.wait_for(FLOOD_TIMEOUT, |t| {
        t.text().contains(RECORD_MARKER) && t.at_prompt()
    })
    .await
    .context("the flood didn't finish in time")?;
    let after = server
        .recording_until(&id, FLOOD_TIMEOUT, all_durable)
        .await?;
    let flood_s = start.elapsed().as_secs_f64();
    let recorded = after["output_bytes"].as_u64().unwrap_or(0) - before;
    let recorded_mb_s = ((recorded as f64 / 1e6 / flood_s) * 100.0).round() / 100.0;
    let lost_records = after["lost_records"].as_u64().unwrap_or(u64::MAX);
    eprintln!(
        "bench record: {recorded} bytes recorded at {recorded_mb_s} MB/s, {lost_records} lost"
    );

    // Short echoes: from the output on the screen until nothing waits.
    let mut durable = Vec::with_capacity(DURABLE_SAMPLES);
    for i in 0..DURABLE_SAMPLES {
        let marker = format!("D-{i}");
        term.type_text(&format!("printf 'D-%s\\n' {i}\r")).await?;
        term.wait_for(STEP, |t| t.text().lines().any(|l| l == marker))
            .await?;
        let shown = Instant::now();
        server
            .recording_until(&id, STEP, |r| r["pending_bytes"] == 0)
            .await?;
        durable.push(shown.elapsed());
        term.wait_for(STEP, Term::at_prompt).await?;
    }
    eprintln!(
        "bench record: durable p50 {:.3} ms, p95 {:.3} ms",
        percentile_ms(&durable, 50.0),
        percentile_ms(&durable, 95.0)
    );

    // The flood's recording, once complete, as a cast.
    close(term).await?;
    let size = complete_size(&server, &bin, &id).await?;
    let start = Instant::now();
    let (status, body) =
        crate::client::http_get(&server.url, &format!("/api/v1/recordings/{id}/cast"), true)
            .await?;
    let cast_s = start.elapsed().as_secs_f64();
    if status != 200 || !body.starts_with(b"{\"version\":2") {
        bail!(
            "the cast answered {status}: {}",
            String::from_utf8_lossy(&body[..body.len().min(200)])
        );
    }
    let cast_mb_s = ((size as f64 / 1e6 / cast_s) * 100.0).round() / 100.0;
    eprintln!("bench record: a {size}-byte recording's cast in {cast_s:.3} s: {cast_mb_s} MB/s");

    Ok(serde_json::json!({
        "recorded_mb_s": recorded_mb_s,
        "lost_records": lost_records,
        "durable_ms": {
            "n": durable.len(),
            "p50": percentile_ms(&durable, 50.0),
            "p95": percentile_ms(&durable, 95.0),
            "max": percentile_ms(&durable, 100.0),
        },
        "cast_mb_s": cast_mb_s,
        "recorded_bytes": recorded,
        "recording_bytes": size,
    }))
}

/// How often `bench playback` samples the edge's `VmRSS`.
const RSS_EVERY: Duration = Duration::from_millis(20);
/// The size `bench playback`'s recording reaches.
const PLAYBACK_BYTES: u64 = 64_000_000;

/// A process's `VmRSS` in kB.
fn rss_kb(pid: u32) -> Option<u64> {
    std::fs::read_to_string(format!("/proc/{pid}/status"))
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

/// Runs `bench playback` and returns its JSON report: a terminal
/// session's 64 MB recording, downloaded once from `recording_records` to its end
/// marker, with the edge's `VmRSS` sampled every 20 ms meanwhile.
pub async fn playback() -> Result<serde_json::Value> {
    let bin = salsa_bin()?;
    let sshd = Sshd::start()?;
    let server = Server::start(&bin, &sshd)?;
    eprintln!(
        "bench playback: {} against sshd on port {}",
        bin.display(),
        sshd.info().port
    );
    let edge = match children_of(server.pid, "edge").as_slice() {
        [edge] => *edge,
        other => bail!("expected one edge child of salsa serve, found {other:?}"),
    };

    // A flood, until the recording holds 64 MB; then the session closes.
    let mut term = shell(&server.swp, 80, 24).await?;
    let id = term.session_id.clone();
    term.type_text(RECORD_COMMAND).await?;
    term.wait_for(FLOOD_TIMEOUT, |t| {
        t.text().contains(RECORD_MARKER) && t.at_prompt()
    })
    .await
    .context("the flood didn't finish in time")?;
    close(term).await?;
    let size = complete_size(&server, &bin, &id).await?;
    if size < PLAYBACK_BYTES {
        bail!("the recording holds {size} bytes, under {PLAYBACK_BYTES}");
    }

    // The download, with the edge's VmRSS sampled meanwhile.
    let before = rss_kb(edge).context("the edge's VmRSS")?;
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sampler = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let mut peak = 0u64;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                peak = peak.max(rss_kb(edge).unwrap_or(0));
                std::thread::sleep(RSS_EVERY);
            }
            peak.max(rss_kb(edge).unwrap_or(0))
        })
    };
    let got = crate::client::http_get_timed(
        &server.url,
        &format!("/api/v1/recordings/{id}/records"),
        true,
    )
    .await;
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let peak = sampler
        .join()
        .map_err(|_| anyhow::anyhow!("the sampler panicked"))?;
    let got = got?;
    if got.status != 200 {
        bail!(
            "the records answered {}: {}",
            got.status,
            String::from_utf8_lossy(&got.body[..got.body.len().min(200)])
        );
    }
    let records = records_in(&got.body)?;
    let total_s = got.total.as_secs_f64();
    let records_mb_s = ((size as f64 / 1e6 / total_s) * 100.0).round() / 100.0;
    let first_byte_ms = (got.first_byte.as_secs_f64() * 1e6).round() / 1000.0;
    let rss_mb = round_mb(peak.saturating_sub(before) as f64);
    eprintln!(
        "bench playback: a {size}-byte recording's {records} records in {total_s:.3} s \
         ({records_mb_s} MB/s), first byte at {first_byte_ms} ms, the edge's RSS {rss_mb} MB up"
    );
    Ok(serde_json::json!({
        "recording_bytes": size,
        "records_first_byte_ms": first_byte_ms,
        "records_mb_s": records_mb_s,
        "records_rss_mb": rss_mb,
    }))
}

/// The records in a records body: an error unless it holds a summary, whole
/// records and the end marker last.
fn records_in(body: &[u8]) -> Result<u64> {
    let n = u32::from_be_bytes(body.get(..4).context("no summary")?.try_into()?) as usize;
    let mut pos = 4 + n;
    let mut records = 0;
    loop {
        let head = body
            .get(pos..pos + salsa_rec::RECORD_HEAD)
            .context("the records end without their end marker")?;
        let len = u32::from_be_bytes(head[9..13].try_into()?) as usize;
        pos += salsa_rec::RECORD_HEAD;
        if head == [0u8; salsa_rec::RECORD_HEAD] {
            if pos != body.len() {
                bail!("{} bytes after the end marker", body.len() - pos);
            }
            return Ok(records);
        }
        pos += len;
        records += 1;
    }
}

/// Divergent cells over the fixture corpus and the seeded random streams.
fn divergence() -> Result<usize> {
    use salsa_term::differential::{Rng, random_stream, replay};
    let dir = fixtures_dir()?;
    let mut total = 0;
    let mut fixtures = 0;
    for entry in std::fs::read_dir(&dir)? {
        let path = entry?.path();
        if path.extension().is_none_or(|e| e != "bin") {
            continue;
        }
        let meta: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path.with_extension("json"))?)?;
        let size = |k: &str| meta[k].as_u64().map(|n| n as u16).context("fixture size");
        let data = std::fs::read(&path)?;
        let session = replay(&data, size("cols")?, size("rows")?, 1, 4096)?;
        total += session.result.divergent_cells;
        fixtures += 1;
    }
    if fixtures < 9 {
        bail!("found only {fixtures} fixtures in {}", dir.display());
    }
    for seed in 0..RANDOM_STREAMS {
        let mut rng = Rng::new(seed ^ 0xbe7c);
        let (cols, rows) = (rng.range(20, 200) as u16, rng.range(5, 60) as u16);
        let data = random_stream(seed, RANDOM_STREAM_BYTES, cols, rows);
        total += replay(&data, cols, rows, seed, 1024)?
            .result
            .divergent_cells;
    }
    Ok(total)
}

/// `testdata/term`, found from the working directory or from this executable's repository.
fn fixtures_dir() -> Result<PathBuf> {
    let mut candidates = vec![PathBuf::from("testdata/term")];
    if let Ok(exe) = std::env::current_exe() {
        candidates.extend(exe.ancestors().map(|a| a.join("testdata/term")));
    }
    candidates
        .into_iter()
        .find(|d| d.join("vim.bin").is_file())
        .context("no testdata/term directory (run from the repository root)")
}
