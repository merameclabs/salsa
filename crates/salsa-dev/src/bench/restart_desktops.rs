//! `salsa-dev bench restart --desktops N` (edge-restart survival for desktops, and the storm
//! control's bucket: `docs/design/reliability-and-scale.md` §1): a release `salsa serve --dev` on
//! one vnc testenv (x11vnc, shared), `dev-vnc`, with room for N desktops and `[resync]
//! events_per_s` of `--resyncs-per-s` (the default's 50 lets tens of desktops through in its
//! first second's burst: a smaller rate shows the bucket spreading them). In order:
//! 1. **Open:** N person's desktops over V, each a `salsa-dev probe desktop` of its own that holds
//!    it [`HOLD`] and resumes a connection the server lost as a page does (`--resume-on-loss`).
//! 2. **Kill:** once every one has its first frame and [`SETTLE`] has passed (the bucket full
//!    again), `kill -9` of the edge, with every viewer attached.
//! 3. **Resume:** each probe resumes and waits for its first key frame on the new edge, which
//!    adopted every desktop with its adapter (the same remote session) and starts its display
//!    again once the node's bucket allows.
//!
//! It prints one JSON object: `desktops`, `resumed` (probes that resumed once and drew a key
//! frame after, and closed cleanly at their hold's end), `same_adapters` (the adapters after the
//! kill are those before), `resume_ms` and `first_key_ms` ({p50, p99, max}, from each probe's
//! loss), up to five `failures`, and `resyncs`: the new edge's bucket (`GET /api/dev/resyncs`:
//! its rates, what it let through and held back, and the most resyncs and bytes any second saw),
//! with `rate_held`: whether those peaks stayed within a second's burst on top of a second's rate.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use super::restart::{percentile, round};
use super::{Server, adapters_of, children_of};
use crate::client::get_json;
use crate::testenv::Sshd;
use crate::vnc::VncEnv;

/// How long each probe holds its desktop, from its first frame.
const HOLD: Duration = Duration::from_secs(45);
/// How long the desktops may take to open, all of them.
const OPEN_LIMIT: Duration = Duration::from_secs(30);
/// How long the open desktops are held before the kill: the bucket fills again meanwhile.
const SETTLE: Duration = Duration::from_secs(2);
/// How long after the kill the new edge may take to be the one edge.
const EDGE_LIMIT: Duration = Duration::from_secs(10);
/// The failures the report names.
const FAILURES_SHOWN: usize = 5;

/// What the bench is given.
#[derive(Debug, Clone)]
pub struct Options {
    /// The salsa binary to start: the release build by default.
    pub bin: Option<PathBuf>,
    pub desktops: usize,
    /// `[resync] events_per_s`, if not the default.
    pub resyncs_per_s: Option<u32>,
}

/// One desktop's probe.
struct Probe {
    child: Child,
    out: PathBuf,
    session_file: PathBuf,
}

/// Runs the bench and returns its JSON report.
pub async fn run(options: &Options) -> Result<Value> {
    let n = options.desktops;
    if n == 0 {
        bail!("--desktops must be at least 1");
    }
    let bin = match &options.bin {
        Some(bin) => bin.clone(),
        None => super::salsa_bin()?,
    };
    let dev = std::env::current_exe().context("salsa-dev's own path")?;
    let vnc = VncEnv::start((1024, 768), None)?;
    let sshd = Sshd::start()?;
    let resync = options
        .resyncs_per_s
        .map_or_else(String::new, |r| format!("[resync]\nevents_per_s = {r}\n\n"));
    let tables = format!(
        "[limits]\nsessions = 1000\ncalls_per_minute = 100000\n\n[budget]\ndesktops = {}\nencode_units = 1000000\n\n{resync}[[target]]\nname = \"dev-vnc\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\nport = {}\n\n",
        n + 4,
        vnc.port
    );
    let server = Server::start_with(&bin, &sshd, &tables)?;
    eprintln!(
        "bench restart: {} on vnc port {}, {n} desktops, resyncs {}",
        bin.display(),
        vnc.port,
        options
            .resyncs_per_s
            .map_or_else(|| "at the default rate".to_owned(), |r| format!("at {r}/s"))
    );
    let dir = tempfile::Builder::new()
        .prefix("salsa-bench-desktops-")
        .tempdir()?;
    let mut probes = Vec::with_capacity(n);
    for i in 0..n {
        let out = dir.path().join(format!("{i}.json"));
        let session_file = dir.path().join(format!("{i}.session"));
        let child = Command::new(&dev)
            .args(["probe", "desktop", "--url", &server.swp, "--insecure"])
            .args(["--target", "dev-vnc", "--egress", "v", "--resume-on-loss"])
            .args(["--hold-ms", &HOLD.as_millis().to_string()])
            .arg("--session-file")
            .arg(&session_file)
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(&out)?)
            .stderr(std::fs::File::create(dir.path().join(format!("{i}.err")))?)
            .spawn()
            .context("starting a desktop probe")?;
        probes.push(Probe {
            child,
            out,
            session_file,
        });
    }
    // Each is open once its session has an adapter and its first frame came.
    let opened_by = Instant::now() + OPEN_LIMIT;
    loop {
        let open = probes.iter().filter(|p| p.session_file.exists()).count();
        if open == n && adapters_of(server.pid).len() == n {
            break;
        }
        if let Some(p) = probes
            .iter_mut()
            .find_map(|p| p.child.try_wait().ok().flatten())
        {
            bail!("a probe exited ({p}) before the kill: {}", tail(dir.path()));
        }
        if Instant::now() >= opened_by {
            bail!("{open} of {n} desktops opened within {OPEN_LIMIT:?}");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(SETTLE).await;
    let mut before = adapters_of(server.pid);
    before.sort_unstable();
    let edges = children_of(server.pid, "edge");
    let [edge] = edges[..] else {
        bail!("expected one edge, found {edges:?}");
    };
    eprintln!("bench restart: {n} desktops open; kill -9 of the edge {edge}");
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(edge as i32),
        nix::sys::signal::Signal::SIGKILL,
    )
    .context("kill -9 of the edge")?;
    let killed = Instant::now();
    loop {
        let edges = children_of(server.pid, "edge");
        if edges.len() == 1 && edges[0] != edge {
            break;
        }
        if killed.elapsed() >= EDGE_LIMIT {
            bail!("no other edge within {EDGE_LIMIT:?} of the kill: {edges:?}");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut after = adapters_of(server.pid);
    after.sort_unstable();
    // Each probe ends at its hold's end; the resyncs are all made well before.
    for p in &mut probes {
        p.child.wait()?;
    }
    let resyncs = get_json(&server.url, "/api/dev/resyncs", true).await?;
    let (mut resume_ms, mut first_key_ms, mut failures) = (Vec::new(), Vec::new(), Vec::new());
    for (i, p) in probes.iter().enumerate() {
        let report: Value = match std::fs::read(&p.out)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
        {
            Some(r) => r,
            None => {
                failures.push(format!("desktop {i}: no report"));
                continue;
            }
        };
        let losses = report["losses"].as_array().cloned().unwrap_or_default();
        let key = losses.first().and_then(|l| l["first_key_ms"].as_f64());
        let ok = report["error"].is_null()
            && report["closed"] == "client_closed"
            && losses.len() == 1
            && key.is_some();
        if ok {
            resume_ms.extend(losses[0]["ms"].as_f64());
            first_key_ms.extend(key);
        } else {
            failures.push(format!(
                "desktop {i}: error {}, closed {}, losses {}",
                report["error"],
                report["closed"],
                Value::Array(losses)
            ));
        }
    }
    let resumed = resume_ms.len();
    failures.truncate(FAILURES_SHOWN);
    let rate = resyncs["events_per_s"].as_u64().unwrap_or(0);
    let bytes_rate = resyncs["bytes_per_s"].as_u64().unwrap_or(0);
    let rate_held = resyncs["peak_events_per_s"].as_u64().unwrap_or(u64::MAX) <= 2 * rate
        && resyncs["peak_bytes_per_s"].as_u64().unwrap_or(u64::MAX) <= 2 * bytes_rate;
    let summary = |v: &[f64]| {
        json!({
            "p50": round(percentile(v, 50.0)),
            "p99": round(percentile(v, 99.0)),
            "max": round(percentile(v, 100.0)),
        })
    };
    drop(vnc);
    Ok(json!({
        "desktops": n,
        "resumed": resumed,
        "resumed_ratio": resumed as f64 / n as f64,
        "same_adapters": before == after,
        "resume_ms": summary(&resume_ms),
        "first_key_ms": summary(&first_key_ms),
        "failures": failures,
        "resyncs": resyncs,
        "rate_held": rate_held,
    }))
}

/// The end of the first probe's stderr that has any, for a failure.
fn tail(dir: &std::path::Path) -> String {
    let mut errs: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "err"))
        .collect();
    errs.sort();
    errs.iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .find(|t| !t.trim().is_empty())
        .map(|t| {
            t.chars()
                .rev()
                .take(600)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect()
        })
        .unwrap_or_default()
}
