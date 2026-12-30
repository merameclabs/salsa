//! The audit log's export to a SIEM (`design/security.md` §12): every audit entry
//! goes to `[siem]`, in `seq` order from 1, at least once, in OCSF: as RFC 5425 syslog over TLS,
//! or as OTLP log records.
//!
//! - **The disk queue is the audit log itself:** the store keeps every entry, whoever appended it
//!   (the edge, or a CLI from another process), and the exporter reads the entries after its
//!   cursor, [`BATCH`] at a time, polling every [`POLL`]. Nothing an entry's writer does waits
//!   for the SIEM, and a SIEM that is down loses nothing: the entries wait in the log.
//! - **The cursor** (the last `seq` the SIEM was sent) is kept in `<state>/anchors/siem.json`, with
//!   the SIEM's address, the latest failure and since when it fails, rewritten whenever one of them
//!   changes. A start resumes from it when its address is `[siem]`'s (a syslog receiver's
//!   `HOST:PORT`, or an OTLP endpoint's `…/v1/logs`); a SIEM of another address gets the whole
//!   log from entry 1. A cursor past the log's head (the store was restored from a
//!   backup) is set back to the head, with `SIEM holds audit entries the log lacks`.
//! - **A message** is RFC 5424's: `<110>1 TIME HOST salsa - ACTION - BOM OCSF`, facility 13 (log
//!   audit), severity 6 (informational), the entry's time, this host's name, the action as its
//!   MSGID, and no structured data; framed by octet counting (RFC 5425 §4.3). The OCSF event is
//!   [`ocsf`]'s.
//! - **Over OTLP** (`[siem] otlp`), a batch is one OTLP/HTTP (JSON) export to `…/v1/logs` of a
//!   log record per entry ([`log_record`]): its body the OCSF event, as a structured value; its
//!   time the entry's; `salsa.audit.seq` and `salsa.audit.action` its attributes. The resource is
//!   the telemetry's: `service.name` `salsa`, `service.version`, `service.instance.id` (the
//!   node) and `host.name`. The connection is the identity provider's client's (HTTPS, the web
//!   PKI's roots and `ca_file`). A 2xx is the collector's acknowledgement: nothing is sent
//!   twice but a batch whose answer was lost. Records the collector says it rejected (OTLP's
//!   partial success) are not sent again (the protocol says not to), and are logged.
//! - **The connection** (syslog) is TCP then TLS, trusting the web PKI's roots and `ca_file`, dialed
//!   directly as the identity provider and webhook witnesses are: the operator named the SIEM. One
//!   connection is kept and reused. A connection the SIEM closed while idle is seen before the
//!   next write (a syslog receiver never sends), and dialed again.
//! - **One node exports**: whichever holds the store's [`SIEM`] lease, renewed
//!   every third of its length (the time after which a silent node is given up: 15 s). The
//!   cursor is the store's too, set as each batch is sent, so that when the exporting node dies
//!   another takes the lease once it runs out and carries on from it. What that can send twice is
//!   the batch the dead node was sending and hadn't set the cursor for: at most [`BATCH`] entries.
//!   A node that finds it has lost the lease (it stood still past its end) stops before its next
//!   batch. A clean stop gives the lease back. `siem.json` says whether this node is the one
//!   (`exporting`).
//! - **Delivery:** a batch is delivered once its bytes are flushed to the connection. Syslog has
//!   no acknowledgement, so when a write fails the batch before it on that connection is sent again
//!   with the failed one: a SIEM may see an entry twice (its `metadata.uid` is the entry's `seq`),
//!   and loses none but those of a connection that broke silently after its last batch. A failure
//!   is retried after 1 s, 2, 4, … up to [`RETRY_MAX`], logged once as `audit export failing`
//!   and once as `audit export resumed`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use rustls::pki_types::ServerName;
use salsa_control::audit::{AuditFilter, Entry};
use salsa_control::oidc::http::HyperClient;
use salsa_control::store::now_ms;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_util::sync::CancellationToken;

use salsa_control::leases::SIEM;

use crate::db::Db;
use salsa_config::config::SiemTo;

/// The exporter's state, in `anchors/`.
pub const STATE_FILE: &str = "siem.json";
/// The most entries read and sent at once.
pub const BATCH: u64 = 256;
/// How often the exporter looks for new entries when it has sent every one.
pub const POLL: Duration = Duration::from_secs(1);
/// How long a dial, TLS included, or one batch's writes may take.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// The first wait before a failure is tried again, and the longest.
pub const RETRY_MIN: Duration = Duration::from_secs(1);
pub const RETRY_MAX: Duration = Duration::from_secs(30);

/// Facility 13 (log audit) × 8 + severity 6 (informational).
const PRI: u8 = 110;
/// The OCSF schema version the events follow.
pub const OCSF_VERSION: &str = "1.3.0";
/// The longest RFC 5424 HOSTNAME and MSGID.
const MAX_HOSTNAME: usize = 255;
const MAX_MSGID: usize = 32;

/// The exporter's state: what `siem.json` holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Status {
    /// The last `seq` sent.
    delivered: u64,
    /// The latest failure's message, until a success.
    error: Option<String>,
    /// Unix milliseconds of the first failure since the last success.
    failing_since_ms: Option<u64>,
}

/// How the batches go, and where: syslog over TLS to `host`:`port`, or OTLP/HTTP to `url`.
enum Transport {
    Syslog {
        tls: TlsConnector,
        host: String,
        port: u16,
    },
    Otlp {
        client: HyperClient,
        url: url::Url,
    },
}

/// The exporter, set up before the edge's sandbox.
pub struct Siem {
    config: salsa_config::config::Siem,
    transport: Transport,
    /// RFC 5424's HOSTNAME: this host's name, read as the edge starts.
    hostname: String,
    /// This node's name: the OTLP resource's `service.instance.id`.
    node: String,
    /// The server's version, in each event's `metadata.product`.
    version: String,
    /// `<state>/anchors/siem.json`.
    path: PathBuf,
    status: Mutex<Status>,
    /// How long the store's [`SIEM`] lease lasts unrenewed.
    lease: Duration,
    /// Whether this node holds it: the one that exports.
    exporting: std::sync::atomic::AtomicBool,
}

impl Siem {
    /// [`Self::open_as`] with a lease of the time after which a silent node is given up.
    #[cfg(any(test, feature = "test-support"))]
    pub fn open(
        config: &salsa_config::config::Siem,
        state_dir: &Path,
        version: &str,
    ) -> Result<Arc<Self>> {
        Self::open_as(
            config,
            state_dir,
            version,
            "n1",
            salsa_control::nodes::GONE_AFTER,
        )
    }

    /// [`Self::new`], then [`Self::resume`], as an edge that starts alone does (`take_up`).
    #[cfg(any(test, feature = "test-support"))]
    pub fn open_as(
        config: &salsa_config::config::Siem,
        state_dir: &Path,
        version: &str,
        node: &str,
        lease: Duration,
    ) -> Result<Arc<Self>> {
        let siem = Self::new(config, state_dir, version, node, lease)?;
        siem.resume()?;
        Ok(siem)
    }

    /// Reads `ca_file` (a bad one refuses to start) and this host's name. The cursor is read at
    /// [`Self::resume`]. `node` is this node's name. The store's [`SIEM`] lease, once this node
    /// takes it, lasts `lease` unrenewed.
    pub fn new(
        config: &salsa_config::config::Siem,
        state_dir: &Path,
        version: &str,
        node: &str,
        lease: Duration,
    ) -> Result<Arc<Self>> {
        let roots = match &config.ca_file {
            None => Vec::new(),
            Some(path) => {
                salsa_control::oidc::read_roots(path, "[siem] ca_file").map_err(|e| anyhow!(e))?
            }
        };
        let transport = match &config.to {
            SiemTo::Syslog { host, port } => Transport::Syslog {
                tls: salsa_control::oidc::http::tls_connector(&roots)
                    .map_err(|e| anyhow!("[siem] ca_file: {e:#}"))?,
                host: host.clone(),
                port: *port,
            },
            SiemTo::Otlp { logs_url } => Transport::Otlp {
                client: HyperClient::new(&roots, version)
                    .map_err(|e| anyhow!("[siem] ca_file: {e:#}"))?,
                url: logs_url.clone(),
            },
        };
        let hostname =
            hostname(&std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default());
        Ok(Arc::new(Self {
            config: config.clone(),
            transport,
            hostname,
            node: node.to_owned(),
            version: version.to_owned(),
            path: crate::anchor::anchors_dir(state_dir).join(STATE_FILE),
            status: Mutex::default(),
            lease,
            exporting: Default::default(),
        }))
    }

    /// Reads the cursor `siem.json` holds for this address, and writes `siem.json`; `anchors/`
    /// must exist.
    pub fn resume(&self) -> Result<()> {
        let saved: Value = std::fs::read(&self.path)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or(Value::Null);
        let delivered = if saved["address"] == self.config.address().as_str() {
            saved["delivered"].as_u64().unwrap_or(0)
        } else {
            0
        };
        *self.status.lock().unwrap_or_else(|e| e.into_inner()) = Status {
            delivered,
            ..Status::default()
        };
        self.save()
    }

    /// The last `seq` sent (the telemetry's lag).
    pub fn delivered(&self) -> u64 {
        self.status().delivered
    }

    /// Whether this node is the one exporting: it holds the store's [`SIEM`] lease.
    pub fn exporting(&self) -> bool {
        self.exporting.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Says whether this node exports, rewriting `siem.json` when that changed.
    async fn set_exporting(self: &Arc<Self>, now: bool) {
        let was = self
            .exporting
            .swap(now, std::sync::atomic::Ordering::SeqCst);
        if was != now {
            let me = self.clone();
            if let Ok(Err(e)) = tokio::task::spawn_blocking(move || me.save()).await {
                tracing::warn!(error = %format!("{e:#}"), "audit export state unsaved");
            }
        }
    }

    fn status(&self) -> Status {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Rewrites `siem.json` (blocking): a temporary file, then a rename.
    fn save(&self) -> Result<()> {
        let s = self.status();
        let text = format!(
            "{}\n",
            json!({
                "address": self.config.address(),
                "exporting": self.exporting(),
                "delivered": s.delivered,
                "error": s.error,
                "failing_since_ms": s.failing_since_ms,
            })
        );
        crate::tls::write_atomically(&self.path, text.as_bytes(), 0o600)
            .with_context(|| format!("writing {}", self.path.display()))
    }

    /// Changes the state and rewrites `siem.json` off the async workers, when it changed. A
    /// failed write is logged: the file only reports, and a start resends from the old cursor.
    async fn update(self: &Arc<Self>, change: impl FnOnce(&mut Status)) {
        let changed = {
            let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
            let before = status.clone();
            change(&mut status);
            *status != before
        };
        if changed {
            let me = self.clone();
            match tokio::task::spawn_blocking(move || me.save()).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    tracing::warn!(error = %format!("{e:#}"), "audit export state unsaved")
                }
                Err(e) => tracing::warn!(error = %e, "audit export state unsaved"),
            }
        }
    }

    /// Starts the exporter's task, until `stop`: the handle ends once it has stopped.
    pub fn start(self: &Arc<Self>, db: Db, stop: CancellationToken) -> tokio::task::JoinHandle<()> {
        tokio::spawn(run(self.clone(), db, stop))
    }

    /// A TLS connection to the syslog receiver `host`:`port`, within [`TIMEOUT`].
    async fn dial(
        &self,
        tls: &TlsConnector,
        host: &str,
        port: u16,
    ) -> Result<TlsStream<TcpStream>, String> {
        let address = self.config.address();
        let name =
            ServerName::try_from(host.to_owned()).map_err(|e| format!("the SIEM's host: {e}"))?;
        let dialed = tokio::time::timeout(TIMEOUT, async {
            let tcp = TcpStream::connect((host, port))
                .await
                .map_err(|e| format!("connecting to {address}: {e}"))?;
            tcp.set_nodelay(true).ok();
            tls.connect(name, tcp)
                .await
                .map_err(|e| format!("TLS with {address}: {e}"))
        })
        .await;
        dialed.unwrap_or_else(|_| Err(format!("connecting to {address}: timed out")))
    }

    /// `entry` framed as RFC 5425 sends it.
    pub fn frame(&self, entry: &Entry) -> Vec<u8> {
        frame(&message(entry, &self.hostname, &ocsf(entry, &self.version)))
    }

    /// Sends `entries` over syslog to `host`:`port` on `stream`, dialing it first when there is
    /// none.
    async fn send_syslog(
        &self,
        (tls, host, port): (&TlsConnector, &str, u16),
        stream: &mut Option<TlsStream<TcpStream>>,
        entries: &[Entry],
    ) -> Result<(), String> {
        let address = self.config.address();
        if stream.is_none() {
            *stream = Some(self.dial(tls, host, port).await?);
        }
        let s = stream.as_mut().expect("dialed");
        let mut bytes = Vec::new();
        for entry in entries {
            bytes.extend_from_slice(&self.frame(entry));
        }
        tokio::time::timeout(TIMEOUT, async {
            s.write_all(&bytes).await?;
            s.flush().await
        })
        .await
        .map_err(|_| format!("sending to {address}: timed out"))?
        .map_err(|e| format!("sending to {address}: {e}"))
    }

    /// `entries` as one OTLP/HTTP logs export's body.
    pub fn logs_body(&self, entries: &[Entry]) -> Value {
        let mut resource = vec![
            attr("service.name", "salsa"),
            attr("service.version", &self.version),
            attr("service.instance.id", &self.node),
        ];
        if self.hostname != "-" {
            resource.push(attr("host.name", &self.hostname));
        }
        let observed = now_ms() * 1_000_000;
        let records: Vec<Value> = entries
            .iter()
            .map(|e| log_record(e, &ocsf(e, &self.version), observed))
            .collect();
        json!({"resourceLogs": [{
            "resource": {"attributes": resource},
            "scopeLogs": [{"scope": {"name": "salsa", "version": self.version}, "logRecords": records}],
        }]})
    }

    /// Sends `entries` to the OTLP endpoint `url` in one export: delivered once it answers 2xx.
    async fn send_otlp(
        &self,
        client: &HyperClient,
        url: &url::Url,
        entries: &[Entry],
    ) -> Result<(), String> {
        let body = self.logs_body(entries).to_string();
        let answer = client
            .post_json(url, body.as_bytes(), TIMEOUT)
            .await
            .map_err(|e| format!("sending to {url}: {e}"))?;
        let said: Value = serde_json::from_slice(&answer.body).unwrap_or(Value::Null);
        if !(200..300).contains(&answer.status) {
            // OTLP's failures carry a google.rpc.Status, whose message says why.
            return Err(match said["message"].as_str() {
                Some(m) => format!("sending to {url}: HTTP {}: {}", answer.status, clip(m)),
                None => format!("sending to {url}: HTTP {}", answer.status),
            });
        }
        let partial = &said["partialSuccess"];
        let rejected = match &partial["rejectedLogRecords"] {
            Value::String(n) => n.parse().unwrap_or(0),
            n => n.as_u64().unwrap_or(0),
        };
        if rejected > 0 {
            tracing::warn!(
                siem = %url,
                rejected,
                first = entries.first().map_or(0, |e| e.seq),
                last = entries.last().map_or(0, |e| e.seq),
                error = clip(partial["errorMessage"].as_str().unwrap_or_default()),
                "audit export: the collector rejected entries"
            );
        }
        Ok(())
    }
}

/// At most 200 characters of a collector's message, for the log and `siem.json`.
fn clip(message: &str) -> &str {
    message
        .char_indices()
        .nth(200)
        .map_or(message, |(i, _)| &message[..i])
}

/// Whether the SIEM closed `stream` (or broke it) while it was idle: a syslog receiver sends
/// nothing, so anything readable is its end.
async fn closed(stream: &mut TlsStream<TcpStream>) -> bool {
    let mut byte = [0u8; 1];
    tokio::time::timeout(Duration::ZERO, stream.read(&mut byte))
        .await
        .is_ok()
}

/// The exporter's task: while this node holds the store's [`SIEM`] lease, each entry after the
/// cursor, in order; on a failure, a wait that doubles up to [`RETRY_MAX`]. While another node
/// holds it, a look every [`POLL`] whether it has run out.
async fn run(siem: Arc<Siem>, db: Db, stop: CancellationToken) {
    let address = siem.config.address();
    let lease_ms = i64::try_from(siem.lease.as_millis()).unwrap_or(i64::MAX);
    let renew = siem.lease / 3;
    let mut stream: Option<TlsStream<TcpStream>> = None;
    // Where the last batch written on `stream` began: sent again if a later write fails.
    let mut last_batch_from: Option<u64> = None;
    let mut backoff = RETRY_MIN;
    // When this node last took or renewed the lease: `None` while another node exports.
    let mut held: Option<tokio::time::Instant> = None;
    loop {
        if held.is_none_or(|at| at.elapsed() >= renew) {
            let a = address.clone();
            let turn = db
                .run(move |s| {
                    if !s.lease_hold(SIEM, lease_ms)? {
                        return Ok(None);
                    }
                    Ok(Some((s.siem_delivered(&a)?, s.audit_head()?.0)))
                })
                .await;
            match turn {
                Ok(Some((cursor, head))) => {
                    if held.is_none() {
                        take_over(&siem, &db, cursor, head, lease_ms).await;
                        stream = None;
                        last_batch_from = None;
                    }
                    held = Some(tokio::time::Instant::now());
                }
                Ok(None) => {
                    if held.take().is_some() {
                        tracing::warn!(siem = %address, "audit export handed over: another node exports");
                    }
                    stream = None;
                    last_batch_from = None;
                    siem.set_exporting(false).await;
                    if sleep_or_stop(&stop, POLL).await {
                        break;
                    }
                    continue;
                }
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), "audit export: reading its lease failed");
                    if sleep_or_stop(&stop, POLL).await {
                        break;
                    }
                    continue;
                }
            }
        }
        let after = siem.status().delivered;
        let read = db
            .run(move |s| s.audit_find(&AuditFilter::default(), Some(after), true, BATCH))
            .await;
        let entries = match read {
            Ok(entries) => entries,
            Err(e) => {
                // The store busy past its timeout: the entries wait.
                tracing::warn!(error = %format!("{e:#}"), "audit export: reading the audit log failed");
                if sleep_or_stop(&stop, POLL).await {
                    break;
                }
                continue;
            }
        };
        if entries.is_empty() {
            if sleep_or_stop(&stop, POLL).await {
                break;
            }
            continue;
        }
        if let Some(s) = stream.as_mut()
            && closed(s).await
        {
            stream = None;
            last_batch_from = None;
        }
        let sent = async {
            match &siem.transport {
                Transport::Syslog { tls, host, port } => {
                    siem.send_syslog((tls, host, *port), &mut stream, &entries)
                        .await
                }
                Transport::Otlp { client, url } => siem.send_otlp(client, url, &entries).await,
            }
        };
        let sent = tokio::select! {
            _ = stop.cancelled() => break,
            sent = sent => sent,
        };
        match sent {
            Ok(()) => {
                let last = entries.last().map_or(after, |e| e.seq);
                // Syslog has no acknowledgement: the batch is sent again should the next write
                // fail. OTLP's 2xx was the collector's.
                last_batch_from =
                    matches!(siem.transport, Transport::Syslog { .. }).then_some(after);
                backoff = RETRY_MIN;
                // The instance's cursor, through the lease, which it renews.
                let a = address.clone();
                match db.run(move |s| s.siem_deliver(&a, last, lease_ms)).await {
                    Ok(true) => held = Some(tokio::time::Instant::now()),
                    Ok(false) => {
                        // It ran out while this node stood still, and another took it: what this
                        // batch sent, that one sends again.
                        tracing::warn!(siem = %address, "audit export handed over: another node exports");
                        held = None;
                        stream = None;
                        last_batch_from = None;
                        siem.set_exporting(false).await;
                        continue;
                    }
                    Err(e) => {
                        // Kept here, and set in the store with the next batch.
                        tracing::warn!(error = %format!("{e:#}"), "audit export: saving its cursor failed");
                    }
                }
                if siem.status().error.is_some() {
                    tracing::info!(siem = %address, delivered = last, "audit export resumed");
                }
                siem.update(|s| {
                    s.delivered = last;
                    s.error = None;
                    s.failing_since_ms = None;
                })
                .await;
            }
            Err(error) => {
                stream = None;
                let resend = last_batch_from.take();
                if siem.status().error.is_none() {
                    tracing::error!(siem = %address, error = %error, "audit export failing");
                }
                siem.update(|s| {
                    if let Some(from) = resend {
                        s.delivered = s.delivered.min(from);
                    }
                    s.failing_since_ms.get_or_insert(now_ms());
                    s.error = Some(error);
                })
                .await;
                if resend.is_some() {
                    // The batch sent again is the store's to know of too, should another node
                    // carry on.
                    let (a, delivered) = (address.clone(), siem.status().delivered);
                    if let Err(e) = db
                        .run(move |s| s.siem_deliver(&a, delivered, lease_ms))
                        .await
                    {
                        tracing::warn!(error = %format!("{e:#}"), "audit export: saving its cursor failed");
                    }
                }
                if sleep_or_stop(&stop, backoff).await {
                    break;
                }
                backoff = (backoff * 2).min(RETRY_MAX);
            }
        }
    }
    if let Some(mut s) = stream {
        let _ = tokio::time::timeout(Duration::from_secs(1), s.shutdown()).await;
    }
    // A clean stop gives the lease back, so that another node carries on at once.
    if held.is_some() {
        match db.run(|s| s.lease_release(SIEM)).await {
            Ok(_) => siem.set_exporting(false).await,
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "audit export: giving its lease back failed")
            }
        }
    }
}

/// This node takes the export over, with the store's cursor `cursor` and the audit log's head
/// `head`: it carries on after the store's cursor, or after this node's own (`siem.json`'s, for a
/// store that has none yet: an older server) when that is further. A cursor
/// past the head (the log was restored or remade) is set back to it. The lease is renewed for
/// `lease_ms`.
async fn take_over(siem: &Arc<Siem>, db: &Db, cursor: Option<u64>, head: u64, lease_ms: i64) {
    let address = siem.config.address();
    let mut delivered = siem.status().delivered.max(cursor.unwrap_or(0));
    if delivered > head {
        tracing::error!(siem = %address, siem_seq = delivered, log_seq = head, "SIEM holds audit entries the log lacks");
        delivered = head;
    }
    siem.update(|s| s.delivered = delivered).await;
    siem.set_exporting(true).await;
    let a = address.clone();
    if let Err(e) = db
        .run(move |s| s.siem_deliver(&a, delivered, lease_ms))
        .await
    {
        tracing::warn!(error = %format!("{e:#}"), "audit export: saving its cursor failed");
    }
    tracing::info!(siem = %address, delivered, "audit export: this node exports");
}

/// Sleeps for `wait`; true when `stop` came first.
async fn sleep_or_stop(stop: &CancellationToken, wait: Duration) -> bool {
    tokio::select! {
        _ = stop.cancelled() => true,
        _ = tokio::time::sleep(wait) => false,
    }
}

/// RFC 5424's HOSTNAME from the kernel's: printable US-ASCII, at most 255; `-` for none.
fn hostname(raw: &str) -> String {
    let name = raw.trim();
    if name.is_empty()
        || name.len() > MAX_HOSTNAME
        || !name.bytes().all(|b| (33..=126).contains(&b))
    {
        "-".to_owned()
    } else {
        name.to_owned()
    }
}

/// `text` as an RFC 5424 MSGID: its printable US-ASCII, at most 32; `-` for none.
fn msgid(text: &str) -> String {
    let id: String = text
        .chars()
        .filter(|c| (33..=126).contains(&(*c as u32)))
        .take(MAX_MSGID)
        .collect();
    if id.is_empty() { "-".to_owned() } else { id }
}

/// The RFC 5424 message of `entry`, whose OCSF event is `event`.
pub fn message(entry: &Entry, hostname: &str, event: &Value) -> Vec<u8> {
    let mut out = format!(
        "<{PRI}>1 {} {hostname} salsa - {} - ",
        entry.at,
        msgid(&entry.action)
    )
    .into_bytes();
    // A BOM says the MSG is UTF-8 (RFC 5424 §6.4).
    out.extend_from_slice(b"\xEF\xBB\xBF");
    out.extend_from_slice(event.to_string().as_bytes());
    out
}

/// RFC 5425's octet-counting frame: `LEN SP MSG`.
pub fn frame(message: &[u8]) -> Vec<u8> {
    let mut out = format!("{} ", message.len()).into_bytes();
    out.extend_from_slice(message);
    out
}

/// OCSF API Activity's activity of an action, by its verb: `(activity_id, activity_name)`.
fn activity(action: &str) -> (u32, &'static str) {
    let verb = action.rsplit('.').next().unwrap_or(action);
    match verb {
        "opened" | "added" | "granted" | "created" | "enrolled" | "accepted" | "started"
        | "linked" => (1, "Create"),
        "played" | "exported" | "probed" | "fetched" | "watched" => (2, "Read"),
        "set" | "changed" | "enabled" | "disabled" | "lifted" => (3, "Update"),
        "closed" | "removed" | "revoked" | "withdrawn" | "ended" | "unlinked" => (4, "Delete"),
        _ => (99, "Other"),
    }
}

/// `entry`, whose OCSF event is `event`, as an OTLP log record, observed at Unix nanoseconds
/// `observed_ns`.
pub fn log_record(entry: &Entry, event: &Value, observed_ns: u64) -> Value {
    let time_ns = salsa_ipc::time::parse_rfc3339(&entry.at).unwrap_or(0) * 1_000_000_000;
    json!({
        "timeUnixNano": time_ns.to_string(),
        "observedTimeUnixNano": observed_ns.to_string(),
        "severityNumber": 9,
        "severityText": "INFO",
        "body": any_value(event),
        "attributes": [
            {"key": "salsa.audit.seq", "value": {"intValue": entry.seq.to_string()}},
            attr("salsa.audit.action", &entry.action),
        ],
    })
}

/// A JSON value as OTLP's `AnyValue`, in OTLP/JSON's encoding (its 64-bit integers as strings).
fn any_value(value: &Value) -> Value {
    match value {
        Value::Null => json!({}),
        Value::Bool(b) => json!({"boolValue": b}),
        Value::Number(n) => match n.as_i64() {
            Some(i) => json!({"intValue": i.to_string()}),
            None => json!({"doubleValue": n.as_f64()}),
        },
        Value::String(s) => json!({"stringValue": s}),
        Value::Array(items) => {
            json!({"arrayValue": {"values": items.iter().map(any_value).collect::<Vec<_>>()}})
        }
        Value::Object(map) => json!({"kvlistValue": {"values": map
            .iter()
            .map(|(k, v)| json!({"key": k, "value": any_value(v)}))
            .collect::<Vec<_>>()}}),
    }
}

/// `entry` as an OCSF 1.3 API Activity event (class 6003): the action is the API operation and
/// its verb the activity, the actor the user's `uid`, the subject the resource (its type the
/// action's noun), the entry's `seq` the event's `metadata.uid` and `sequence`, and its detail
/// `unmapped`. An entry whose detail has the caller's `address` (a sign-in's, a refused try's)
/// has it as `src_endpoint.ip` too, when it is an IP address.
pub fn ocsf(entry: &Entry, version: &str) -> Value {
    let (activity_id, activity_name) = activity(&entry.action);
    let time = salsa_ipc::time::parse_rfc3339(&entry.at).unwrap_or(0) * 1000;
    let noun = entry.action.split('.').next().unwrap_or_default();
    let mut event = json!({
        "activity_id": activity_id,
        "activity_name": activity_name,
        "category_uid": 6,
        "category_name": "Application Activity",
        "class_uid": 6003,
        "class_name": "API Activity",
        "type_uid": 6003 * 100 + activity_id,
        "type_name": format!("API Activity: {activity_name}"),
        "severity_id": 1,
        "severity": "Informational",
        "time": time,
        "message": entry.action,
        "metadata": {
            "version": OCSF_VERSION,
            "uid": entry.seq.to_string(),
            "sequence": entry.seq,
            "log_name": "audit",
            "product": {"name": "Salsa", "vendor_name": "Salsa", "version": version},
        },
        "actor": {"user": {"uid": entry.actor}},
        "api": {"operation": entry.action, "service": {"name": "Salsa"}},
        "unmapped": {"detail": entry.detail},
    });
    if !entry.subject.is_empty() {
        event["resources"] = json!([{"uid": entry.subject, "type": noun}]);
    }
    if let Some(ip) = entry
        .detail
        .get("address")
        .and_then(Value::as_str)
        .filter(|a| a.parse::<std::net::IpAddr>().is_ok())
    {
        event["src_endpoint"] = json!({"ip": ip});
    }
    event
}

/// An OTLP string attribute.
pub fn attr(key: &str, value: &str) -> Value {
    json!({"key": key, "value": {"stringValue": value}})
}

#[cfg(test)]
mod tests;
