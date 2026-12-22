//! `salsa-dev fleet`: many simulated computers behind the Salsa client, in
//! one process, against one server or a cluster's front.
//!
//! - **Enrolment:** each computer enrols with an enrolment key, as `salsa-client
//!   enrol URL --key KEY` does: `POST /client/enrol` `{"key", "hostname"}`, with the sshd's host key
//!   when `--ssh` offers a shell, else `"shell": false`. At most `--enrol-at-once` go at once; a
//!   `rate_limited` answer, or a `store_away` one (the server's store was busy: counted among the
//!   errors as `enrol_store_away`), is waited out (its `retry_after`, and up to half again). With
//!   `--state FILE` the enrolments are kept there (0600), and a fleet started again with it enrols
//!   only the computers it lacks.
//! - **The link:** each holds the real client's link, `GET /client/link` with its token, and dials
//!   it again as the real client does, with the same waits ([`backoff`], which is the client's own
//!   source file): about 1 s after a drop, doubling to 30 s, each wait drawn at random from its
//!   upper half; within a second when the server asks the link to move (4003). A computer removed
//!   (4001, or its token refused) or replaced (4002) stops, as the real client exits. With
//!   `--link-at-once N` at most N dial their first link at once: a measure of idle links then
//!   reads them alone, not what a crowd of dials waiting their turn left in the server's memory.
//! - **An open:** `{"open": ID}` dials `/client/stream/ID` back and serves a stub desktop over it:
//!   an RFB 3.8 server with no security, a 64 × 48 grey screen, which answers each full update
//!   request and ignores input. `{"open": ID, "stream": "ssh"}` relays the stream to `--ssh`'s
//!   sshd, or says `failed` when none was given.
//! - **Updates**: with `--build SHA256`, each computer says it runs that build
//!   as its link opens (`Salsa-Client-Build`, with its version and `--platform`), as the real
//!   client does. An offer (`{"update": …}`) is fetched from `/download/FILE` (at most 8 at once)
//!   and checked as the real client checks it ([`update`], its own source file): its SHA-256 and
//!   the server's build key's signature. A build that holds is taken at once (a computer has no
//!   session of its own to wait for): the computer links again, saying the new build; one that
//!   doesn't is refused, and its next link says so (`Salsa-Client-Failed`). Without `--build`
//!   a computer says nothing, as a client from before updates, and is offered none.
//! - **What it saw:** a JSON line every `--every` seconds, and a last one (`"done": true`) at SIGTERM,
//!   SIGINT or the end of `--for`: links up, opens answered, reconnects, errors ([`Report`]).
//!
//! One process holds thousands: each computer is two tasks and one TLS connection.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use futures_util::{SinkExt, StreamExt};
use rustls::pki_types::ServerName;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::{Bytes, Message};

/// The Salsa client's own waits between tries of its link (`crates/salsa-client/src/backoff.rs`):
/// the fleet reconnects as the real client does.
#[path = "../../salsa-client/src/backoff.rs"]
#[allow(dead_code)]
pub mod backoff;

/// The Salsa client's own check of a build its server offers (`crates/salsa-client/src/update.rs`):
/// the fleet takes a build as the real client does.
#[path = "../../salsa-client/src/update.rs"]
#[allow(dead_code)]
pub mod update;

/// The server's close codes, as the client reads them.
const CLOSE_REMOVED: u16 = 4001;
const CLOSE_REPLACED: u16 = 4002;
const CLOSE_MOVED: u16 = 4003;
/// How long a connection, TLS and the upgrade may take (the client's own).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The stub desktop's sides.
const WIDTH: u16 = 64;
const HEIGHT: u16 = 48;

/// `salsa-dev fleet`'s options.
#[derive(clap::Args, Debug, Clone)]
pub struct Args {
    /// The server, or a cluster's front: https://HOST:PORT. Its certificate isn't checked (a dev
    /// server's is self-signed).
    #[arg(long)]
    pub url: String,
    /// The enrolment key (sek_…, `salsa target key add FOLDER`), whose cap and rate allow
    /// --clients computers.
    #[arg(long)]
    pub key: String,
    /// How many computers.
    #[arg(long, default_value_t = 100)]
    pub clients: usize,
    /// Each computer's host name is PREFIX-N (N from 1), and so its target's name.
    #[arg(long, default_value = "fleet")]
    pub prefix: String,
    /// The sshd each computer's shell is relayed to, HOST:PORT; without it, the computers enrol
    /// their desktops alone ("shell": false) and refuse a shell's open.
    #[arg(long, value_name = "HOST:PORT")]
    pub ssh: Option<String>,
    /// The sshd's host key pin (SHA256:…), sent with each enrolment when --ssh is given.
    #[arg(long, requires = "ssh")]
    pub host_key: Option<String>,
    /// The sshd's AuthorizedPrincipalsFile: each shell target's principal is added to it.
    #[arg(long, requires = "ssh")]
    pub principals: Option<PathBuf>,
    /// Keep the enrolments in FILE, and use those it holds: a fleet started again enrols none.
    #[arg(long, value_name = "FILE")]
    pub state: Option<PathBuf>,
    /// How many enrolments go at once.
    #[arg(long, default_value_t = 8)]
    pub enrol_at_once: usize,
    /// How many computers dial their first link at once (default: each as soon as it is
    /// enrolled). Their links after a drop are dialed as the client's are, whatever this is.
    #[arg(long)]
    pub link_at_once: Option<usize>,
    /// Seconds between two report lines.
    #[arg(long, default_value_t = 5.0)]
    pub every: f64,
    /// Stop after this many seconds (default: at SIGTERM or SIGINT).
    #[arg(long = "for", value_name = "SECONDS")]
    pub for_secs: Option<f64>,
    /// The fleet's worker threads.
    #[arg(long, default_value_t = 2)]
    pub threads: usize,
    /// The build each computer says it runs, as its program's SHA-256 (64 hex digits): it is
    /// offered the server's builds, and takes them.
    #[arg(long, value_name = "SHA256")]
    pub build: Option<String>,
    /// The system and architecture each computer says, as its download's name says them.
    #[arg(long, default_value_t = update::platform())]
    pub platform: String,
}

/// A computer's enrolment.
#[derive(Debug, Clone, PartialEq)]
struct Enrolled {
    name: String,
    target: String,
    token: String,
}

/// What the fleet counts. Gauges are what holds now; the rest count from the start.
#[derive(Default)]
struct Counters {
    enrolled: AtomicUsize,
    linked: AtomicUsize,
    links_made: AtomicU64,
    moved: AtomicU64,
    dropped: AtomicU64,
    tries_failed: AtomicU64,
    opens: AtomicU64,
    answered: AtomicU64,
    open_failed: AtomicU64,
    removed: AtomicUsize,
    replaced: AtomicUsize,
    /// Builds taken, and refused.
    updated: AtomicU64,
    refused: AtomicU64,
    /// The most failed tries in a row of any one computer, and the longest it went unlinked.
    worst_tries: AtomicU64,
    worst_down_ms: AtomicU64,
}

/// The fleet's shared state.
struct Fleet {
    args: Args,
    host: String,
    port: u16,
    /// The TLS every connection of every computer makes (the server's certificate unchecked).
    tls: TlsConnector,
    counters: Counters,
    /// Each error's kind and how many times it came, and the newest of each.
    errors: Mutex<BTreeMap<String, (u64, String)>>,
    /// Why the newest link that was up dropped.
    last_drop: Mutex<String>,
    /// Since when each computer is down, if it is (by index).
    down_since: Mutex<Vec<Option<Instant>>>,
    started: Instant,
    /// How many computers say each build.
    builds: Mutex<BTreeMap<String, usize>>,
    /// The builds being fetched, at most 8 at once.
    fetching: tokio::sync::Semaphore,
}

impl Fleet {
    fn error(&self, kind: &str, message: String) {
        let mut errors = self.errors.lock().unwrap_or_else(|e| e.into_inner());
        let entry = errors.entry(kind.to_owned()).or_insert((0, String::new()));
        entry.0 += 1;
        entry.1 = message;
    }

    fn down(&self, i: usize) {
        let mut down = self.down_since.lock().unwrap_or_else(|e| e.into_inner());
        if down[i].is_none() {
            down[i] = Some(Instant::now());
        }
    }

    fn up(&self, i: usize) {
        let since = self.down_since.lock().unwrap_or_else(|e| e.into_inner())[i].take();
        if let Some(since) = since {
            let ms = since.elapsed().as_millis() as u64;
            self.counters.worst_down_ms.fetch_max(ms, Ordering::Relaxed);
        }
    }

    /// The report: one JSON object.
    fn report(&self, done: bool) -> Value {
        let c = &self.counters;
        let (down, longest_down_ms) = {
            let down = self.down_since.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            let open: Vec<u64> = down
                .iter()
                .flatten()
                .map(|s| now.duration_since(*s).as_millis() as u64)
                .collect();
            (open.len(), open.iter().copied().max().unwrap_or(0))
        };
        let errors: serde_json::Map<String, Value> = self
            .errors
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(k, (n, last))| (k.clone(), json!({ "count": n, "last": last })))
            .collect();
        let made = c.links_made.load(Ordering::Relaxed);
        let enrolled = c.enrolled.load(Ordering::Relaxed);
        json!({
            "t": (self.started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
            "done": done,
            "clients": self.args.clients,
            "enrolled": enrolled,
            "linked": c.linked.load(Ordering::Relaxed),
            "down": down,
            "longest_down_ms": longest_down_ms,
            "worst_down_ms": c.worst_down_ms.load(Ordering::Relaxed).max(longest_down_ms),
            "links_made": made,
            "reconnects": made.saturating_sub(enrolled as u64),
            "moved": c.moved.load(Ordering::Relaxed),
            "dropped": c.dropped.load(Ordering::Relaxed),
            "tries_failed": c.tries_failed.load(Ordering::Relaxed),
            "worst_tries": c.worst_tries.load(Ordering::Relaxed),
            "opens": c.opens.load(Ordering::Relaxed),
            "answered": c.answered.load(Ordering::Relaxed),
            "open_failed": c.open_failed.load(Ordering::Relaxed),
            "removed": c.removed.load(Ordering::Relaxed),
            "replaced": c.replaced.load(Ordering::Relaxed),
            "updated": c.updated.load(Ordering::Relaxed),
            "refused": c.refused.load(Ordering::Relaxed),
            "builds": self.builds.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            "errors": errors,
            "last_drop": self.last_drop.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        })
    }
}

/// Runs the fleet until SIGTERM, SIGINT or `--for`, printing its report lines; its own runtime,
/// of `--threads` workers.
pub fn main(args: Args) -> Result<()> {
    if args.clients == 0
        || args.enrol_at_once == 0
        || args.threads == 0
        || args.link_at_once == Some(0)
    {
        bail!("--clients, --enrol-at-once, --link-at-once and --threads are at least 1");
    }
    if args.every.is_nan() || args.every <= 0.0 {
        bail!("--every is a number of seconds over 0");
    }
    if let Some(build) = &args.build
        && !(build.len() == 64 && build.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        bail!("--build is a SHA-256: 64 hex digits");
    }
    if args.ssh.is_some() && args.host_key.is_none() {
        bail!(
            "--ssh offers a shell, which an enrolment sends with its sshd's host key: --host-key"
        );
    }
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(args.threads)
        .enable_all()
        .build()?
        .block_on(run(args))
}

async fn run(args: Args) -> Result<()> {
    let url = url::Url::parse(&args.url).with_context(|| format!("--url {}", args.url))?;
    if url.scheme() != "https" {
        bail!("--url is https://HOST:PORT, not {}", args.url);
    }
    let host = url
        .host_str()
        .context("--url has no host")?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    let port = url.port_or_known_default().unwrap_or(443);
    let base = format!("https://{}", url.authority());
    let fleet = Arc::new(Fleet {
        host,
        port,
        tls: TlsConnector::from(Arc::new(crate::client::tls_config(true)?)),
        counters: Counters::default(),
        errors: Mutex::default(),
        last_drop: Mutex::default(),
        down_since: Mutex::new(vec![None; args.clients]),
        started: Instant::now(),
        builds: Mutex::default(),
        fetching: tokio::sync::Semaphore::new(8),
        args,
    });
    let kept = match &fleet.args.state {
        Some(file) if file.exists() => read_state(file)?,
        _ => Vec::new(),
    };
    let stop = stop_signal();
    tokio::pin!(stop);
    let every = Duration::from_secs_f64(fleet.args.every);
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
    let until = fleet
        .args
        .for_secs
        .map(|s| tokio::time::Instant::now() + Duration::from_secs_f64(s));
    let end = async move {
        match until {
            Some(at) => tokio::time::sleep_until(at).await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(end);
    // Each computer: its enrolment (kept, or made now, a few at once), then its link.
    let (done_tx, mut done_rx) = tokio::sync::mpsc::unbounded_channel::<Enrolled>();
    let turns = Arc::new(tokio::sync::Semaphore::new(fleet.args.enrol_at_once));
    let first_links = fleet
        .args
        .link_at_once
        .map(|n| Arc::new(tokio::sync::Semaphore::new(n)));
    for i in 0..fleet.args.clients {
        let name = format!("{}-{}", fleet.args.prefix, i + 1);
        fleet.down(i);
        let have = kept.iter().find(|e| e.name == name).cloned();
        let (fleet, base, turns, done_tx, first_links) = (
            fleet.clone(),
            base.clone(),
            turns.clone(),
            done_tx.clone(),
            first_links.clone(),
        );
        tokio::spawn(async move {
            let enrolled = match have {
                Some(e) => e,
                None => {
                    let Ok(_turn) = turns.acquire().await else {
                        return;
                    };
                    match enrol(&fleet, &base, &name).await {
                        Ok(e) => {
                            let _ = done_tx.send(e.clone());
                            e
                        }
                        Err(e) => {
                            fleet.error("enrol", format!("{name}: {e:#}"));
                            return;
                        }
                    }
                }
            };
            fleet.counters.enrolled.fetch_add(1, Ordering::Relaxed);
            let first = match first_links {
                Some(turns) => match turns.acquire_owned().await {
                    Ok(turn) => Some(turn),
                    Err(_) => return,
                },
                None => None,
            };
            computer(fleet, i, enrolled, first).await;
        });
    }
    drop(done_tx);
    // The new enrolments, kept as they come.
    let mut all = kept;
    let mut writing = true;
    loop {
        tokio::select! {
            got = done_rx.recv(), if writing => match got {
                Some(e) => {
                    all.retain(|k| k.name != e.name);
                    all.push(e);
                    if let Some(file) = &fleet.args.state
                        && let Err(e) = write_state(file, &all) {
                            fleet.error("state", format!("{e:#}"));
                        }
                }
                None => writing = false,
            },
            _ = tick.tick() => println!("{}", fleet.report(false)),
            () = &mut stop => break,
            () = &mut end => break,
        }
    }
    println!("{}", fleet.report(true));
    Ok(())
}

/// Resolves at SIGTERM or SIGINT.
async fn stop_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let (Ok(mut term), Ok(mut int)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
    ) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = term.recv() => {}
        _ = int.recv() => {}
    }
}

fn read_state(file: &Path) -> Result<Vec<Enrolled>> {
    let text =
        std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    let list: Vec<Value> = serde_json::from_str(&text)
        .with_context(|| format!("{} isn't the fleet's state", file.display()))?;
    list.iter()
        .map(|v| {
            let field = |k: &str| {
                v[k].as_str()
                    .map(str::to_owned)
                    .with_context(|| format!("{}: an entry without {k}", file.display()))
            };
            Ok(Enrolled {
                name: field("name")?,
                target: field("target")?,
                token: field("token")?,
            })
        })
        .collect()
}

fn write_state(file: &Path, all: &[Enrolled]) -> Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let list: Vec<Value> = all
        .iter()
        .map(|e| json!({ "name": e.name, "target": e.target, "token": e.token }))
        .collect();
    let new = file.with_extension("new");
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&new)?;
    out.write_all(serde_json::to_string(&list)?.as_bytes())?;
    drop(out);
    std::fs::rename(&new, file)?;
    Ok(())
}

/// Enrols `name` with the key, waiting out the key's rate.
async fn enrol(fleet: &Fleet, base: &str, name: &str) -> Result<Enrolled> {
    let a = &fleet.args;
    let mut body = json!({ "key": a.key, "hostname": name });
    match &a.host_key {
        Some(pin) => body["host_key"] = json!(pin),
        None => body["shell"] = json!(false),
    }
    let body = body.to_string();
    let mut spread = backoff::Backoff::new(backoff::Random::seed());
    for _ in 0..100 {
        let (status, answer) = crate::client::http_request(
            base,
            "POST",
            "/client/enrol",
            &[("Content-Type", "application/json")],
            Some(body.as_bytes()),
            true,
        )
        .await?;
        let answer: Value = serde_json::from_slice(&answer).unwrap_or_default();
        match status {
            200 => {
                let field = |k: &str| answer[k].as_str().map(str::to_owned);
                let (Some(target), Some(token)) = (field("target"), field("token")) else {
                    bail!("the server's answer has no target and token: {answer}");
                };
                if let (Some(file), Some(shell), Some(user)) =
                    (&a.principals, field("shell"), field("shell_user"))
                {
                    add_principal(file, &format!("{shell}/{user}"))?;
                }
                return Ok(Enrolled {
                    name: name.to_owned(),
                    target,
                    token,
                });
            }
            // The key's rate, or a store that couldn't do it now (busy or away): waited out, as
            // the client does.
            _ if status == 429 || answer["reason"] == "store_away" => {
                if status != 429 {
                    fleet.error("enrol_store_away", format!("{name}: answered {status}"));
                }
                let after = answer["retry_after"].as_u64().unwrap_or(1).max(1);
                // Up to half again, spread as the client's waits are.
                let more = spread.moved().as_secs_f64() * after as f64 / 2.0;
                tokio::time::sleep(Duration::from_secs_f64(after as f64 + more)).await;
            }
            _ => bail!(
                "refused ({status}): {}",
                answer["error"].as_str().unwrap_or("no reason")
            ),
        }
    }
    bail!("still told to wait after 100 tries")
}

/// Adds `principal` to the AuthorizedPrincipalsFile `file`, as `salsa-client --principals` does
/// (each computer has an sshd of its own; the fleet's share one).
fn add_principal(file: &Path, principal: &str) -> Result<()> {
    use std::io::Write as _;
    static LOCK: Mutex<()> = Mutex::new(());
    let _held = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(file)
        .with_context(|| format!("opening {}", file.display()))?;
    writeln!(out, "{principal}")?;
    Ok(())
}

/// How a link ended.
enum Outcome {
    Removed,
    Replaced,
    Moved,
    /// A link that was up dropped, and why.
    Dropped(String),
    /// A try that didn't link (counted where it failed).
    Failed,
    /// An offered build was taken: link again at once, saying it.
    Took(String),
    /// An offered build was refused: link again at once, saying so.
    Refused(String, String),
}

/// A computer's link, dialed again as the real client does, until it is removed or replaced.
async fn computer(
    fleet: Arc<Fleet>,
    i: usize,
    me: Enrolled,
    mut first: Option<tokio::sync::OwnedSemaphorePermit>,
) {
    let mut backoff = backoff::Backoff::new(backoff::Random::seed() ^ (i as u64).rotate_left(17));
    let me = Arc::new(me);
    let mut failed_in_a_row = 0u64;
    let mut build = fleet.args.build.clone().map(|b| b.to_ascii_lowercase());
    if let Some(b) = &build {
        fleet.count_build(None, b);
    }
    let mut refused: Option<(String, String)> = None;
    loop {
        let said = build
            .as_ref()
            .map(|b| said(&fleet, b, refused.as_ref()))
            .unwrap_or_default();
        let dialed = websocket(&fleet, "/client/link", &me.token, &said).await;
        // The first link's turn (--link-at-once) is given back once its dial is answered.
        drop(first.take());
        let outcome = match dialed {
            Ok(ws) => {
                failed_in_a_row = 0;
                refused = None;
                backoff.reset();
                fleet.up(i);
                fleet.counters.linked.fetch_add(1, Ordering::Relaxed);
                fleet.counters.links_made.fetch_add(1, Ordering::Relaxed);
                let outcome = serve_link(&fleet, &me, ws, build.is_some()).await;
                fleet.counters.linked.fetch_sub(1, Ordering::Relaxed);
                fleet.down(i);
                outcome
            }
            Err(Refusal::Token) => Outcome::Removed,
            Err(Refusal::Other(kind, message)) => {
                failed_in_a_row += 1;
                fleet
                    .counters
                    .worst_tries
                    .fetch_max(failed_in_a_row, Ordering::Relaxed);
                fleet.counters.tries_failed.fetch_add(1, Ordering::Relaxed);
                fleet.error(&kind, format!("{}: {message}", me.name));
                Outcome::Failed
            }
        };
        let wait = match outcome {
            Outcome::Removed => {
                fleet.counters.removed.fetch_add(1, Ordering::Relaxed);
                fleet.up(i);
                return;
            }
            Outcome::Replaced => {
                fleet.counters.replaced.fetch_add(1, Ordering::Relaxed);
                fleet.up(i);
                return;
            }
            Outcome::Moved => {
                fleet.counters.moved.fetch_add(1, Ordering::Relaxed);
                backoff.moved()
            }
            Outcome::Dropped(why) => {
                fleet.counters.dropped.fetch_add(1, Ordering::Relaxed);
                *fleet.last_drop.lock().unwrap_or_else(|e| e.into_inner()) =
                    format!("{}: {why}", me.name);
                backoff.dropped()
            }
            Outcome::Failed => backoff.dropped(),
            Outcome::Took(new) => {
                fleet.counters.updated.fetch_add(1, Ordering::Relaxed);
                fleet.count_build(build.as_deref(), &new);
                build = Some(new);
                Duration::ZERO
            }
            Outcome::Refused(sha, why) => {
                fleet.counters.refused.fetch_add(1, Ordering::Relaxed);
                fleet.error("update_refused", format!("{}: {why}", me.name));
                refused = Some((sha, why));
                Duration::ZERO
            }
        };
        tokio::time::sleep(wait).await;
    }
}

/// Why a WebSocket didn't open: the token refused (401), or anything else, by kind.
enum Refusal {
    Token,
    Other(String, String),
}

type Ws = WebSocketStream<TlsStream<TcpStream>>;

/// What a computer's link says of its build `build`, and of one it refused (the client's headers).
fn said(
    fleet: &Fleet,
    build: &str,
    refused: Option<&(String, String)>,
) -> Vec<(&'static str, String)> {
    let mut said = vec![
        ("salsa-client-version", "fleet".to_owned()),
        ("salsa-client-build", build.to_owned()),
        ("salsa-client-platform", fleet.args.platform.clone()),
    ];
    if let Some((sha, why)) = refused {
        said.push((
            "salsa-client-failed",
            update::header_text(&format!("{sha} {why}")),
        ));
    }
    said
}

impl Fleet {
    /// A computer moved from the build `from` to `to`.
    fn count_build(&self, from: Option<&str>, to: &str) {
        let mut builds = self.builds.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(from) = from
            && let Some(n) = builds.get_mut(from)
        {
            *n -= 1;
            if *n == 0 {
                builds.remove(from);
            }
        }
        *builds.entry(to.to_owned()).or_default() += 1;
    }
}

/// Fetches and checks the build `offer` names, as the real client does: its SHA-256, or why it
/// is refused (`Err`), or why it couldn't be fetched (`Ok(None)`, counted as an error).
async fn take(fleet: &Fleet, name: &str, offer: update::Offer) -> Outcome {
    let bytes = {
        let Ok(_turn) = fleet.fetching.acquire().await else {
            return Outcome::Dropped("stopping".into());
        };
        match get(fleet, &format!("/download/{}", offer.file)).await {
            Ok(bytes) => bytes,
            Err(e) => {
                fleet.error("update_fetch", format!("{name}: {e:#}"));
                return Outcome::Dropped(format!("fetching {}: {e:#}", offer.file));
            }
        }
    };
    match update::check(&offer, None, &bytes) {
        Ok(_) => Outcome::Took(offer.build),
        Err(why) => Outcome::Refused(offer.build, why),
    }
}

/// `GET path`'s body, over a connection of its own.
async fn get(fleet: &Fleet, path: &str) -> Result<Vec<u8>> {
    let tcp = TcpStream::connect((fleet.host.as_str(), fleet.port)).await?;
    let name = ServerName::try_from(fleet.host.clone())?;
    let mut tls = fleet.tls.connect(name, tcp).await?;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\n\r\n",
        fleet.host, fleet.port
    );
    tls.write_all(request.as_bytes()).await?;
    let mut answer = Vec::new();
    match tokio::time::timeout(Duration::from_secs(300), tls.read_to_end(&mut answer)).await {
        Ok(Ok(_)) => {}
        // A TLS close without close_notify after the body ends it too.
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof && !answer.is_empty() => {}
        Ok(Err(e)) => return Err(e.into()),
        Err(_) => bail!("the download timed out"),
    }
    let end = answer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .context("the answer has no head")?;
    let head = String::from_utf8_lossy(&answer[..end]);
    let status = head.split(' ').nth(1).unwrap_or_default();
    if status != "200" {
        bail!("the server answered {status}");
    }
    Ok(answer.split_off(end + 4))
}

/// Opens the WebSocket at `path` with the token, as the client does, saying `said` in its headers.
async fn websocket(
    fleet: &Fleet,
    path: &str,
    token: &str,
    said: &[(&'static str, String)],
) -> Result<Ws, Refusal> {
    let other = |kind: &str, e: String| Refusal::Other(kind.to_owned(), e);
    let opened = tokio::time::timeout(CONNECT_TIMEOUT, async {
        let tcp = TcpStream::connect((fleet.host.as_str(), fleet.port))
            .await
            .map_err(|e| other("connect", e.to_string()))?;
        let _ = tcp.set_nodelay(true);
        let name =
            ServerName::try_from(fleet.host.clone()).map_err(|e| other("tls", e.to_string()))?;
        let stream = fleet
            .tls
            .connect(name, tcp)
            .await
            .map_err(|e| other("tls", e.to_string()))?;
        let mut request = format!("wss://{}:{}{path}", fleet.host, fleet.port)
            .into_client_request()
            .map_err(|e| other("request", e.to_string()))?;
        request.headers_mut().insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|e| other("request", e.to_string()))?,
        );
        for (name, value) in said {
            request.headers_mut().insert(
                *name,
                HeaderValue::from_str(value).map_err(|e| other("request", e.to_string()))?,
            );
        }
        // A small read buffer, as the edge's link has: thousands of computers in one process.
        let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
            .read_buffer_size(4 * 1024);
        match tokio_tungstenite::client_async_with_config(request, stream, Some(config)).await {
            Ok((ws, _)) => Ok(ws),
            Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
                let status = response.status().as_u16();
                if status == 401 {
                    Err(Refusal::Token)
                } else {
                    Err(other(
                        &format!("http_{status}"),
                        format!("answered {status}"),
                    ))
                }
            }
            Err(e) => Err(other("upgrade", e.to_string())),
        }
    })
    .await;
    opened.unwrap_or_else(|_| Err(other("timeout", "timed out".into())))
}

/// Serves the link until it ends: each open starts a stream.
async fn serve_link(fleet: &Arc<Fleet>, me: &Arc<Enrolled>, ws: Ws, updates: bool) -> Outcome {
    let (mut tx, mut rx) = ws.split();
    let (failed_tx, mut failed_rx) = tokio::sync::mpsc::channel::<(String, String)>(16);
    let (took_tx, mut took_rx) = tokio::sync::mpsc::channel::<Outcome>(1);
    let mut fetching = None;
    loop {
        tokio::select! {
            Some(outcome) = took_rx.recv() => match outcome {
                Outcome::Dropped(_) => fetching = None,
                outcome => return outcome,
            },
            Some((id, message)) = failed_rx.recv() => {
                let text = json!({ "failed": id, "message": message }).to_string();
                if let Err(e) = tx.send(Message::Text(text.into())).await {
                    return Outcome::Dropped(e.to_string());
                }
            }
            message = rx.next() => match message {
                None => return Outcome::Dropped("the server closed the link".into()),
                Some(Err(e)) => return Outcome::Dropped(e.to_string()),
                Some(Ok(Message::Close(frame))) => {
                    return match frame.map(|f| u16::from(f.code)) {
                        Some(CLOSE_REMOVED) => Outcome::Removed,
                        Some(CLOSE_REPLACED) => Outcome::Replaced,
                        Some(CLOSE_MOVED) => Outcome::Moved,
                        Some(code) => Outcome::Dropped(format!("closed ({code})")),
                        None => Outcome::Dropped("closed".into()),
                    };
                }
                Some(Ok(Message::Text(text))) => {
                    let open: Value = serde_json::from_str(&text).unwrap_or_default();
                    if let Some(offer) = update::Offer::of(&open).filter(|_| updates)
                        && fetching.as_ref() != Some(&offer.build)
                    {
                        fetching = Some(offer.build.clone());
                        let (fleet, me, took) = (fleet.clone(), me.clone(), took_tx.clone());
                        tokio::spawn(async move {
                            let _ = took.send(take(&fleet, &me.name, offer).await).await;
                        });
                    }
                    if let Some(id) = open["open"].as_str() {
                        fleet.counters.opens.fetch_add(1, Ordering::Relaxed);
                        let shell = open["stream"].as_str() == Some("ssh");
                        let (fleet, me, failed, id) =
                            (fleet.clone(), me.clone(), failed_tx.clone(), id.to_owned());
                        tokio::spawn(async move {
                            if let Err(message) = stream(&fleet, &me, &id, shell).await {
                                fleet.counters.open_failed.fetch_add(1, Ordering::Relaxed);
                                let _ = failed.send((id, message)).await;
                            }
                        });
                    }
                }
                // Pings are answered as they are read.
                Some(Ok(_)) => {}
            },
        }
    }
}

/// One stream: the stub desktop, or the shell relayed to `--ssh`. An `Err` is what the server
/// should say: the stream never opened.
async fn stream(fleet: &Fleet, me: &Enrolled, id: &str, shell: bool) -> Result<(), String> {
    let sshd = if shell {
        let Some(ssh) = &fleet.args.ssh else {
            return Err(
                "this simulated computer offers no shell (salsa-dev fleet without --ssh)".into(),
            );
        };
        Some(
            TcpStream::connect(ssh.as_str())
                .await
                .map_err(|e| format!("this computer's sshd at {ssh} isn't reachable: {e}"))?,
        )
    } else {
        None
    };
    let ws = match websocket(fleet, &format!("/client/stream/{id}"), &me.token, &[]).await {
        Ok(ws) => ws,
        Err(Refusal::Token) => return Ok(()),
        Err(Refusal::Other(kind, message)) => {
            fleet.error(&format!("stream_{kind}"), format!("{}: {message}", me.name));
            return Ok(());
        }
    };
    fleet.counters.answered.fetch_add(1, Ordering::Relaxed);
    match sshd {
        Some(sshd) => relay(ws, sshd).await,
        None => {
            let (near, far) = tokio::io::duplex(64 * 1024);
            let name = me.target.clone();
            let rfb = tokio::spawn(async move { serve_rfb(far, &name).await });
            relay(ws, near).await;
            rfb.abort();
        }
    }
    Ok(())
}

/// Copies between the server's stream and `local` until either ends.
async fn relay<L: AsyncRead + AsyncWrite>(ws: Ws, local: L) {
    let (mut tx, mut rx) = ws.split();
    let (mut r, mut w) = tokio::io::split(local);
    let up = async move {
        let mut buf = vec![0u8; 64 * 1024];
        while let Ok(n) = r.read(&mut buf).await {
            if n == 0
                || tx
                    .send(Message::Binary(Bytes::copy_from_slice(&buf[..n])))
                    .await
                    .is_err()
            {
                break;
            }
        }
        let _ = tx.send(Message::Close(None)).await;
    };
    let down = async move {
        while let Some(Ok(message)) = rx.next().await {
            match message {
                Message::Binary(bytes) => {
                    if w.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
        let _ = w.shutdown().await;
    };
    tokio::select! {
        () = up => {}
        () = down => {}
    }
}

/// The stub desktop: RFB 3.8 (3.7, 3.3) with no security, a [`WIDTH`] × [`HEIGHT`] grey screen in
/// whatever true-colour format the client sets, a whole update for each request that isn't
/// incremental (an incremental one waits for a change that never comes), input read and dropped.
pub async fn serve_rfb<S: AsyncRead + AsyncWrite + Unpin>(mut s: S, name: &str) -> Result<()> {
    s.write_all(b"RFB 003.008\n").await?;
    let mut version = [0u8; 12];
    s.read_exact(&mut version).await?;
    match &version {
        b"RFB 003.008\n" | b"RFB 003.007\n" => {
            s.write_all(&[1, 1]).await?;
            let mut chosen = [0u8; 1];
            s.read_exact(&mut chosen).await?;
            if chosen[0] != 1 {
                bail!("the client chose security type {}, not None", chosen[0]);
            }
            if &version == b"RFB 003.008\n" {
                s.write_all(&0u32.to_be_bytes()).await?;
            }
        }
        b"RFB 003.003\n" => s.write_all(&1u32.to_be_bytes()).await?,
        other => bail!("the client speaks {:?}", String::from_utf8_lossy(other)),
    }
    let mut shared = [0u8; 1];
    s.read_exact(&mut shared).await?;
    let mut init = Vec::new();
    init.extend_from_slice(&WIDTH.to_be_bytes());
    init.extend_from_slice(&HEIGHT.to_be_bytes());
    // 32 bpp, depth 24, little-endian, true colour, 255 each, shifts 16 8 0.
    init.extend_from_slice(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
    init.extend_from_slice(&(name.len() as u32).to_be_bytes());
    init.extend_from_slice(name.as_bytes());
    s.write_all(&init).await?;
    let mut bytes_per_pixel = 4usize;
    loop {
        let mut kind = [0u8; 1];
        if s.read_exact(&mut kind).await.is_err() {
            return Ok(());
        }
        match kind[0] {
            0 => {
                let mut b = [0u8; 19];
                s.read_exact(&mut b).await?;
                bytes_per_pixel = usize::from(b[3] / 8).max(1);
            }
            2 => {
                let mut b = [0u8; 3];
                s.read_exact(&mut b).await?;
                let n = u16::from_be_bytes([b[1], b[2]]) as usize;
                let mut skip = vec![0u8; 4 * n];
                s.read_exact(&mut skip).await?;
            }
            3 => {
                let mut b = [0u8; 9];
                s.read_exact(&mut b).await?;
                if b[0] == 0 {
                    // One raw rect: the whole screen, a mid grey in any format.
                    let mut update = vec![0u8, 0, 0, 1, 0, 0, 0, 0];
                    update.extend_from_slice(&WIDTH.to_be_bytes());
                    update.extend_from_slice(&HEIGHT.to_be_bytes());
                    update.extend_from_slice(&0i32.to_be_bytes());
                    update.resize(
                        update.len() + usize::from(WIDTH) * usize::from(HEIGHT) * bytes_per_pixel,
                        0x80,
                    );
                    s.write_all(&update).await?;
                }
            }
            4 => {
                let mut b = [0u8; 7];
                s.read_exact(&mut b).await?;
            }
            5 => {
                let mut b = [0u8; 5];
                s.read_exact(&mut b).await?;
            }
            6 => {
                let mut b = [0u8; 7];
                s.read_exact(&mut b).await?;
                let n = u32::from_be_bytes([b[3], b[4], b[5], b[6]]).min(16 << 20) as usize;
                let mut skip = vec![0u8; n];
                s.read_exact(&mut skip).await?;
            }
            other => bail!("an RFB message of type {other}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stub desktop speaks RFB 3.8 with no security, and answers a whole update request with
    /// the whole screen in the client's format, and an incremental one with nothing.
    #[tokio::test]
    async fn the_stub_desktop_answers_a_full_update_in_the_client_s_format() {
        let (mut c, s) = tokio::io::duplex(1 << 16);
        let server = tokio::spawn(async move { serve_rfb(s, "fleet-1").await });
        let mut v = [0u8; 12];
        c.read_exact(&mut v).await.unwrap();
        assert_eq!(&v, b"RFB 003.008\n");
        c.write_all(b"RFB 003.008\n").await.unwrap();
        let mut types = [0u8; 2];
        c.read_exact(&mut types).await.unwrap();
        assert_eq!(types, [1, 1]);
        c.write_all(&[1]).await.unwrap();
        let mut result = [0u8; 4];
        c.read_exact(&mut result).await.unwrap();
        assert_eq!(result, [0; 4]);
        c.write_all(&[1]).await.unwrap();
        let mut init = [0u8; 24];
        c.read_exact(&mut init).await.unwrap();
        assert_eq!(u16::from_be_bytes([init[0], init[1]]), WIDTH);
        assert_eq!(u16::from_be_bytes([init[2], init[3]]), HEIGHT);
        let mut name =
            vec![0u8; u32::from_be_bytes([init[20], init[21], init[22], init[23]]) as usize];
        c.read_exact(&mut name).await.unwrap();
        assert_eq!(name, b"fleet-1");
        // 16 bpp, then encodings, an incremental request (nothing), then a whole one.
        let mut format = vec![
            0u8, 0, 0, 0, 16, 16, 0, 1, 0, 31, 0, 63, 0, 31, 11, 5, 0, 0, 0, 0,
        ];
        format.extend_from_slice(&[2, 0, 0, 1, 0, 0, 0, 0]);
        format.extend_from_slice(&[3, 1, 0, 0, 0, 0, 0, 64, 0, 48]);
        format.extend_from_slice(&[4, 1, 0, 0, 0, 0, 0, 0x61]);
        format.extend_from_slice(&[3, 0, 0, 0, 0, 0, 0, 64, 0, 48]);
        c.write_all(&format).await.unwrap();
        let mut head = [0u8; 16];
        c.read_exact(&mut head).await.unwrap();
        assert_eq!(&head[..4], &[0, 0, 0, 1]);
        assert_eq!(&head[8..12], &[0, 64, 0, 48]);
        let mut pixels = vec![0u8; 64 * 48 * 2];
        c.read_exact(&mut pixels).await.unwrap();
        assert!(pixels.iter().all(|&b| b == 0x80));
        drop(c);
        server.await.unwrap().unwrap();
    }

    /// The fleet's state keeps each enrolment, and reads back the same.
    #[test]
    fn the_state_file_keeps_the_enrolments() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("fleet.json");
        let all = vec![
            Enrolled {
                name: "fleet-1".into(),
                target: "fleet-1".into(),
                token: "t1".into(),
            },
            Enrolled {
                name: "fleet-2".into(),
                target: "fleet-2-2".into(),
                token: "t2".into(),
            },
        ];
        write_state(&file, &all).unwrap();
        assert_eq!(read_state(&file).unwrap(), all);
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
