//! Witnesses: every anchor goes to every `[[witness]]`, in `seq`
//! order from 1, at least once, fed from the anchor log.
//!
//! - **A file witness** gets each anchor's line appended to its file, then an fdatasync. It resumes
//!   after the last whole line of its file, once a final line without `\n` (a write the edge didn't
//!   finish) is removed.
//! - **A webhook witness** gets each anchor POSTed as JSON, through the IdP client's transport,
//!   trusting the web PKI's roots and its `ca_file`; any 2xx is delivered. It resumes from
//!   `witnesses.json` when its name, kind and target there match the config's.
//! - **Delivery:** each witness has its own task; a failure is retried after 1 s, 2, 4, … up to
//!   [`WITNESS_RETRY_MAX`], and later anchors wait behind it. A witness that is down never touches
//!   sessions or anchoring: anchors stay in the log until it takes them.
//! - **A witness that holds anchors the log lacks** (the log was rolled back or remade) has its
//!   cursor set back to the log's end, so that the fork shows (`salsa anchor verify --witness`).
//! - **`<state>/anchors/witnesses.json`** holds each witness's state, rewritten whenever a cursor
//!   or an error changes; `salsa anchor status` reads it.

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use salsa_control::oidc::http::HyperClient;
use salsa_control::store::now_ms;
use salsa_rec::anchor::Anchor;
use serde_json::{Value, json};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::anchor::Anchors;
use crate::config::{Witness, WitnessKind};

/// How long one delivery to a webhook may take, connecting included.
pub(crate) const WITNESS_TIMEOUT: Duration = Duration::from_secs(10);
/// The first wait before a failed delivery is tried again, and the longest.
pub(crate) const WITNESS_RETRY_MIN: Duration = Duration::from_secs(1);
pub(crate) const WITNESS_RETRY_MAX: Duration = Duration::from_secs(30);
/// The lag at which a witness is reported behind.
pub(crate) const WITNESS_WARN_AFTER: Duration = Duration::from_secs(30);
/// The witnesses' state, in `anchors/`.
pub(crate) const STATE_FILE: &str = "witnesses.json";

/// A witness's state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Status {
    /// The highest `seq` it has.
    delivered: u64,
    /// The latest failure's message, until a success.
    error: Option<String>,
    /// Unix milliseconds of the first failure since the last success.
    failing_since_ms: Option<u64>,
}

struct One {
    config: Witness,
    /// A webhook's client.
    client: Option<HyperClient>,
    status: Mutex<Status>,
}

impl One {
    fn status(&self) -> Status {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

/// Every configured witness.
pub(crate) struct Witnesses {
    anchors: Arc<Anchors>,
    list: Vec<Arc<One>>,
    /// Serializes rewrites of `witnesses.json`.
    saving: Mutex<()>,
}

impl Witnesses {
    /// [`Self::new`], then [`Self::resume`], as an edge that starts alone does (`take_up`).
    #[cfg(test)]
    pub(crate) fn open(
        config: &[Witness],
        anchors: Arc<Anchors>,
        version: &str,
    ) -> Result<Arc<Self>> {
        let witnesses = Self::new(config, anchors, version)?;
        witnesses.resume()?;
        Ok(witnesses)
    }

    /// Sets up each witness (before the edge listens): a webhook's `ca_file` is read, and a bad
    /// one refuses to start. Each cursor is found at [`Self::resume`].
    pub(crate) fn new(
        config: &[Witness],
        anchors: Arc<Anchors>,
        version: &str,
    ) -> Result<Arc<Self>> {
        let mut list = Vec::with_capacity(config.len());
        for w in config {
            let client = match &w.kind {
                WitnessKind::File { .. } => None,
                WitnessKind::Webhook { ca_file, .. } => {
                    let roots = match ca_file {
                        None => Vec::new(),
                        Some(path) => salsa_control::oidc::read_roots(
                            path,
                            &format!("[[witness]] {}: ca_file", w.name),
                        )
                        .map_err(|e| anyhow!(e))?,
                    };
                    Some(
                        HyperClient::new(&roots, version)
                            .map_err(|e| anyhow!("[[witness]] {}: ca_file: {e:#}", w.name))?,
                    )
                }
            };
            list.push(Arc::new(One {
                config: w.clone(),
                client,
                status: Mutex::default(),
            }));
        }
        if list.is_empty() {
            tracing::warn!("no witness: anchors stay on this node");
        }
        Ok(Arc::new(Self {
            anchors,
            list,
            saving: Mutex::new(()),
        }))
    }

    /// Finds each witness's cursor, once the anchor log is read ([`Anchors::load`]): a file
    /// witness's from its file (whose torn final line is removed), a webhook's from
    /// `witnesses.json`; one past the log's end is set back to it. Then writes `witnesses.json`.
    pub(crate) fn resume(&self) -> Result<()> {
        let saved = read_state(&self.anchors.witnesses_path());
        let log_seq = self.anchors.last_seq();
        for one in &self.list {
            let w = &one.config;
            let delivered = match &w.kind {
                WitnessKind::File { path } => file_cursor(path),
                WitnessKind::Webhook { .. } => saved
                    .iter()
                    .find(|s| {
                        s["name"] == w.name.as_str()
                            && s["kind"] == w.kind_name()
                            && s["target"] == w.target().as_str()
                    })
                    .and_then(|s| s["delivered"].as_u64())
                    .unwrap_or(0),
            };
            let delivered = if delivered > log_seq {
                tracing::error!(
                    witness = %w.name,
                    witness_seq = delivered,
                    log_seq,
                    "witness holds anchors the anchor log lacks"
                );
                log_seq
            } else {
                delivered
            };
            *one.status.lock().unwrap_or_else(|e| e.into_inner()) = Status {
                delivered,
                ..Status::default()
            };
        }
        self.save()
    }

    /// How many witnesses there are.
    pub(crate) fn len(&self) -> usize {
        self.list.len()
    }

    /// Starts each witness's delivery task, until `stop`.
    pub(crate) fn start(self: &Arc<Self>, stop: &CancellationToken) {
        for one in &self.list {
            tokio::spawn(deliver_all(self.clone(), one.clone(), stop.clone()));
        }
    }

    /// Rewrites `witnesses.json` (blocking): a temporary file, then a rename.
    fn save(&self) -> Result<()> {
        let _saving = self.saving.lock().unwrap_or_else(|e| e.into_inner());
        let entries: Vec<Value> = self
            .list
            .iter()
            .map(|one| {
                let s = one.status();
                json!({
                    "name": one.config.name,
                    "kind": one.config.kind_name(),
                    "target": one.config.target(),
                    "delivered": s.delivered,
                    "error": s.error,
                    "failing_since_ms": s.failing_since_ms,
                })
            })
            .collect();
        let text = format!("{}\n", json!({ "witnesses": entries }));
        let path = self.anchors.witnesses_path();
        crate::tls::write_atomically(&path, text.as_bytes(), 0o600)
            .with_context(|| format!("writing {}", path.display()))
    }

    /// Changes a witness's state and rewrites `witnesses.json`, off the async workers. A failed
    /// write is logged: the state on disk only reports.
    async fn update(self: &Arc<Self>, one: &One, change: impl FnOnce(&mut Status)) {
        let changed = {
            let mut status = one.status.lock().unwrap_or_else(|e| e.into_inner());
            let before = status.clone();
            change(&mut status);
            *status != before
        };
        if changed {
            let me = self.clone();
            match tokio::task::spawn_blocking(move || me.save()).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => tracing::warn!(error = %format!("{e:#}"), "witness state unsaved"),
                Err(e) => tracing::warn!(error = %e, "witness state unsaved"),
            }
        }
    }
}

/// Makes a file witness's file (0600) when it is missing, before the edge's sandbox, which lets
/// the edge write it but not make it. If it can't, the witness fails when it
/// delivers, as a witness that is down does.
pub(crate) fn create_file(path: &Path) {
    use std::os::unix::fs::OpenOptionsExt;
    if let Err(e) = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)
    {
        tracing::warn!(witness_file = %path.display(), error = %e, "creating the witness's file failed");
    }
}

/// `witnesses.json`'s entries, or none when it can't be read.
fn read_state(path: &Path) -> Vec<Value> {
    std::fs::read(path)
        .ok()
        .and_then(|data| serde_json::from_slice::<Value>(&data).ok())
        .and_then(|v| v["witnesses"].as_array().cloned())
        .unwrap_or_default()
}

/// Where a file witness resumes: the `seq` of its last whole line, after removing a final line
/// without `\n`. 0 for a file that isn't there or holds no anchor.
fn file_cursor(path: &Path) -> u64 {
    let mut file = match OpenOptions::new().read(true).write(true).open(path) {
        Ok(f) => f,
        Err(_) => return 0,
    };
    let tail = (|| -> std::io::Result<(u64, Vec<u8>)> {
        let size = file.seek(SeekFrom::End(0))?;
        let start = size.saturating_sub(64 * 1024);
        file.seek(SeekFrom::Start(start))?;
        let mut tail = Vec::new();
        file.read_to_end(&mut tail)?;
        Ok((start, tail))
    })();
    let Ok((start, tail)) = tail else { return 0 };
    let whole = salsa_rec::anchor::Log::whole_len(&tail);
    if whole < tail.len() {
        let cut = start + whole as u64;
        if file.set_len(cut).and_then(|()| file.sync_data()).is_ok() {
            tracing::warn!(
                witness_file = %path.display(),
                bytes = tail.len() - whole,
                "witness torn line removed"
            );
        }
    }
    let lines = &tail[..whole];
    let last = lines
        .strip_suffix(b"\n")
        .and_then(|l| l.rsplit(|&b| b == b'\n').next());
    last.and_then(|l| serde_json::from_slice::<Value>(l).ok())
        .and_then(|v| v["seq"].as_u64())
        .unwrap_or(0)
}

/// Delivers one anchor to a witness. The error says why it failed: `HTTP 503`, or the transport's
/// or the file's error.
async fn deliver(one: &One, anchor: &Anchor) -> Result<(), String> {
    let json = anchor.to_json();
    match &one.config.kind {
        WitnessKind::File { path } => {
            let path = path.clone();
            let line = format!("{json}\n");
            tokio::task::spawn_blocking(move || crate::anchor::append(&path, line.as_bytes()))
                .await
                .map_err(|e| e.to_string())?
                .map(drop)
        }
        WitnessKind::Webhook { url, .. } => {
            let client = one.client.as_ref().expect("a webhook has a client");
            let answer = client
                .post_json(url, json.as_bytes(), WITNESS_TIMEOUT)
                .await?;
            if (200..300).contains(&answer.status) {
                Ok(())
            } else {
                Err(format!("HTTP {}", answer.status))
            }
        }
    }
}

/// One witness's task: each anchor it doesn't have, in order, read from the log; on a failure, a
/// wait that doubles up to [`WITNESS_RETRY_MAX`], reporting the witness behind once its lag
/// reaches [`WITNESS_WARN_AFTER`].
async fn deliver_all(all: Arc<Witnesses>, one: Arc<One>, stop: CancellationToken) {
    let name = one.config.name.clone();
    let mut last = all.anchors.watch();
    let mut backoff = WITNESS_RETRY_MIN;
    let mut behind = false;
    let mut logged: HashSet<String> = HashSet::new();
    loop {
        let log_seq = *last.borrow_and_update();
        let delivered = one.status().delivered;
        if delivered >= log_seq {
            if behind {
                behind = false;
                tracing::info!(witness = %name, delivered, "witness caught up");
            }
            tokio::select! {
                _ = stop.cancelled() => return,
                changed = last.changed() => if changed.is_err() { return },
            }
            continue;
        }
        let seq = delivered + 1;
        let anchors = all.anchors.clone();
        let read = tokio::task::spawn_blocking(move || anchors.read(seq)).await;
        let anchor = match read {
            Ok(Ok(Some(anchor))) => Ok(anchor),
            Ok(Ok(None)) => Err(format!("the anchor log has no anchor {seq}")),
            Ok(Err(e)) => Err(format!("reading anchor {seq}: {e}")),
            Err(e) => Err(e.to_string()),
        };
        let delivered = match &anchor {
            Ok(anchor) => tokio::select! {
                _ = stop.cancelled() => return,
                result = deliver(&one, anchor) => result,
            },
            Err(e) => Err(e.clone()),
        };
        match delivered {
            Ok(()) => {
                backoff = WITNESS_RETRY_MIN;
                logged.clear();
                all.update(&one, |s| {
                    s.delivered = seq;
                    s.error = None;
                    s.failing_since_ms = None;
                })
                .await;
            }
            Err(error) => {
                if logged.insert(error.clone()) {
                    tracing::warn!(witness = %name, %error, "witness delivery failed");
                } else {
                    tracing::debug!(witness = %name, %error, "witness delivery failed");
                }
                let failed = error.clone();
                all.update(&one, move |s| {
                    s.error = Some(failed);
                    s.failing_since_ms.get_or_insert_with(now_ms);
                })
                .await;
                let retry_at = Instant::now() + backoff;
                backoff = (backoff * 2).min(WITNESS_RETRY_MAX);
                let made_ms = anchor.as_ref().map_or_else(|_| now_ms(), |a| a.time_ms);
                loop {
                    let lag_ms = now_ms().saturating_sub(made_ms);
                    let warn_after = WITNESS_WARN_AFTER.as_millis() as u64;
                    if !behind && lag_ms >= warn_after {
                        behind = true;
                        tracing::warn!(witness = %name, lag_ms, %error, "witness behind");
                    }
                    let wake = if behind {
                        retry_at
                    } else {
                        retry_at.min(Instant::now() + Duration::from_millis(warn_after - lag_ms))
                    };
                    tokio::select! {
                        _ = stop.cancelled() => return,
                        _ = tokio::time::sleep_until(wake) => {}
                    }
                    if Instant::now() >= retry_at {
                        break;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU16, Ordering};

    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode};
    use hyper_util::rt::TokioIo;
    use hyper_util::service::TowerToHyperService;
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};

    use super::*;
    use crate::anchor::testrec::env;
    use crate::testlog::Logs;

    /// What the in-process webhook received: each request's Content-Type and body.
    #[derive(Clone, Default)]
    struct Hook {
        received: Arc<Mutex<Vec<(String, String)>>>,
        status: Arc<AtomicU16>,
    }

    impl Hook {
        fn bodies(&self) -> Vec<String> {
            self.received
                .lock()
                .unwrap()
                .iter()
                .map(|(_, b)| b.clone())
                .collect()
        }
    }

    async fn receive(State(hook): State<Hook>, headers: HeaderMap, body: String) -> StatusCode {
        let content_type = headers
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        hook.received.lock().unwrap().push((content_type, body));
        StatusCode::from_u16(hook.status.load(Ordering::SeqCst)).unwrap()
    }

    /// An HTTPS webhook on loopback, with a test CA's certificate: its URL, the CA file, and what
    /// it receives. Each request is answered with the hook's status.
    async fn webhook(dir: &Path) -> (url::Url, PathBuf, Hook) {
        let info = salsa_devkit::cert::write_test_cert(
            &dir.join("hook"),
            &["localhost".into()],
            &["127.0.0.1".parse().unwrap()],
        )
        .unwrap();
        let path = |k: &str| PathBuf::from(info[k].as_str().unwrap());
        let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(path("cert_file"))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let key = PrivateKeyDer::from_pem_file(path("key_file")).unwrap();
        let tls = tokio_rustls::TlsAcceptor::from(crate::tls::server_config(certs, key).unwrap());
        let hook = Hook::default();
        hook.status.store(204, Ordering::SeqCst);
        let app = axum::Router::new()
            .route("/anchors", axum::routing::post(receive))
            .with_state(hook.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    return;
                };
                let (tls, app) = (tls.clone(), app.clone());
                tokio::spawn(async move {
                    let Ok(stream) = tls.accept(tcp).await else {
                        return;
                    };
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), TowerToHyperService::new(app))
                        .await;
                });
            }
        });
        let url = url::Url::parse(&format!("https://127.0.0.1:{port}/anchors")).unwrap();
        (url, path("ca_file"), hook)
    }

    /// Waits up to 10 s for `done`.
    async fn until(what: &str, mut done: impl FnMut() -> bool) {
        for _ in 0..1000 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{what} didn't happen within 10 s");
    }

    fn lines(path: &Path) -> Vec<String> {
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn state_of(anchors: &Anchors) -> Value {
        serde_json::from_slice(&std::fs::read(anchors.witnesses_path()).unwrap()).unwrap()
    }

    #[tokio::test]
    async fn witnesses_deliver_every_anchor_in_order() {
        let (logs, _guard) = Logs::capture();
        let env = env().await;
        let dir = env.state.parent().unwrap().to_owned();
        let (url, ca_file, hook) = webhook(&dir).await;
        std::fs::create_dir(dir.join("wit")).unwrap();
        let file = dir.join("wit/anchors.jsonl");
        let config = vec![
            Witness {
                name: "usb".into(),
                kind: WitnessKind::File { path: file.clone() },
            },
            Witness {
                name: "siem".into(),
                kind: WitnessKind::Webhook {
                    url: url.clone(),
                    ca_file: Some(ca_file.clone()),
                },
            },
        ];
        let (anchors, mut anchorer) = env.anchorer();
        let stop = CancellationToken::new();
        let witnesses = Witnesses::open(&config, anchors.clone(), "0.0.0-test").unwrap();
        // witnesses.json at start, in config order, each at 0.
        assert_eq!(
            state_of(&anchors),
            json!({"witnesses": [
                {"name": "usb", "kind": "file", "target": file.display().to_string(),
                 "delivered": 0, "error": null, "failing_since_ms": null},
                {"name": "siem", "kind": "webhook", "target": url.to_string(),
                 "delivered": 0, "error": null, "failing_since_ms": null},
            ]})
        );
        witnesses.start(&stop);

        // Every anchor arrives, in order, as the anchor object's JSON.
        let mut made = Vec::new();
        for i in 0..3 {
            env.audit(&format!("a{i}")).await;
            made.push(anchorer.tick().await.unwrap().anchor.to_json());
        }
        until("both witnesses have 3 anchors", || {
            lines(&file).len() == 3 && hook.bodies().len() == 3
        })
        .await;
        assert_eq!(lines(&file), made);
        assert_eq!(hook.bodies(), made);
        assert!(
            hook.received
                .lock()
                .unwrap()
                .iter()
                .all(|(t, _)| t == "application/json")
        );
        let mode = |p: &Path| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(p).unwrap().permissions().mode() & 0o777
        };
        assert_eq!(mode(&file), 0o600);
        until("witnesses.json says 3", || {
            state_of(&anchors)["witnesses"][1]["delivered"] == 3
        })
        .await;
        assert_eq!(mode(&anchors.witnesses_path()), 0o600);

        // A webhook that fails is retried with a growing wait, its later anchors behind it; the
        // file witness carries on.
        hook.status.store(503, Ordering::SeqCst);
        let failing_from = hook.bodies().len();
        for i in 3..5 {
            env.audit(&format!("a{i}")).await;
            made.push(anchorer.tick().await.unwrap().anchor.to_json());
        }
        until("the file witness has 5", || lines(&file).len() == 5).await;
        tokio::time::sleep(Duration::from_millis(2500)).await;
        let tries = hook.bodies()[failing_from..].to_vec();
        // Tried at once, then after 1 s and 2 s more: two or three tries in 2.5 s, each anchor 4.
        assert!((2..=3).contains(&tries.len()), "{} tries", tries.len());
        assert!(
            tries.iter().all(|t| *t == made[3]),
            "a later anchor went first"
        );
        let state = state_of(&anchors);
        let siem = &state["witnesses"][1];
        assert_eq!(siem["delivered"], 3);
        assert_eq!(siem["error"], "HTTP 503");
        assert!(siem["failing_since_ms"].as_u64().unwrap() > 0);
        assert_eq!(state["witnesses"][0]["delivered"], 5);
        let failed = logs.lines("witness delivery failed");
        let warned: Vec<_> = failed.iter().filter(|l| l.contains("WARN")).collect();
        assert_eq!(warned.len(), 1, "{failed:?}");
        assert!(
            warned[0].contains("siem") && warned[0].contains("HTTP 503"),
            "{warned:?}"
        );

        // Back up: the rest, in order, and the error cleared.
        hook.status.store(200, Ordering::SeqCst);
        until("the webhook has 5", || hook.bodies().last() == made.last()).await;
        // Anchor 4, tried until it was taken, and only then anchor 5.
        let bodies = hook.bodies();
        let (last, retried) = bodies[failing_from..].split_last().unwrap();
        assert_eq!(*last, made[4]);
        assert!(retried.len() >= 3 && retried.iter().all(|b| *b == made[3]));
        assert_eq!(bodies[..failing_from], made[..3]);
        until("witnesses.json clears the error", || {
            let s = state_of(&anchors);
            s["witnesses"][1]["delivered"] == 5 && s["witnesses"][1]["error"].is_null()
        })
        .await;
        assert!(state_of(&anchors)["witnesses"][1]["failing_since_ms"].is_null());

        // A restart: each resumes where it was (a file from its last whole line, once a torn one
        // is removed; a webhook from witnesses.json), and a witness new to the config gets every
        // anchor from 1.
        stop.cancel();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let mut f = OpenOptions::new().append(true).open(&file).unwrap();
        f.write_all(b"{\"v\":1,\"seq\":6").unwrap();
        drop(f);
        let late = dir.join("wit/late.jsonl");
        let mut config2 = config.clone();
        config2.push(Witness {
            name: "late".into(),
            kind: WitnessKind::File { path: late.clone() },
        });
        let stop = CancellationToken::new();
        let witnesses = Witnesses::open(&config2, anchors.clone(), "0.0.0-test").unwrap();
        assert_eq!(lines(&file), made, "the torn line is removed");
        witnesses.start(&stop);
        let before = hook.bodies().len();
        env.audit("a5").await;
        made.push(anchorer.tick().await.unwrap().anchor.to_json());
        until("every witness has 6", || {
            lines(&file).len() == 6 && lines(&late).len() == 6 && hook.bodies().len() == before + 1
        })
        .await;
        assert_eq!(lines(&file), made);
        assert_eq!(lines(&late), made);
        assert_eq!(hook.bodies()[before..], made[5..]);
        stop.cancel();

        // A witness that holds anchors the log lacks (the log was remade): its cursor is set back
        // to the log's end, and the next anchor reaches it with a number it already has.
        let env2 = crate::anchor::testrec::env().await;
        let (anchors2, mut anchorer2) = env2.anchorer();
        let stop = CancellationToken::new();
        let witnesses = Witnesses::open(&config[..1], anchors2.clone(), "0.0.0-test").unwrap();
        let ahead = logs.lines("witness holds anchors the anchor log lacks");
        assert_eq!(ahead.len(), 1, "{ahead:?}");
        assert!(
            ahead[0].contains("witness=usb")
                && ahead[0].contains("witness_seq=6")
                && ahead[0].contains("log_seq=0"),
            "{ahead:?}"
        );
        assert!(ahead[0].contains("ERROR"));
        assert_eq!(state_of(&anchors2)["witnesses"][0]["delivered"], 0);
        witnesses.start(&stop);
        env2.audit("b").await;
        let fork = anchorer2.tick().await.unwrap().anchor;
        until("the remade log's anchor 1 reaches the witness", || {
            lines(&file).len() == 7
        })
        .await;
        assert_eq!(lines(&file)[6], fork.to_json());
        stop.cancel();

        // A ca_file that isn't there refuses to start, naming the witness and the key.
        let mut bad = config.clone();
        bad[1].kind = WitnessKind::Webhook {
            url,
            ca_file: Some(dir.join("no-such-ca.pem")),
        };
        let err = format!(
            "{:#}",
            Witnesses::open(&bad, anchors, "0.0.0-test").err().unwrap()
        );
        assert!(err.starts_with("[[witness]] siem: ca_file "), "{err}");

        // No witness: a warning.
        Witnesses::open(&[], anchors2, "0.0.0-test").unwrap();
        assert_eq!(logs.count("no witness: anchors stay on this node"), 1);
    }
}
