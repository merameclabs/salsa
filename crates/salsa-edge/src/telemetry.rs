//! The server's metrics to an OpenTelemetry collector
//! (`design/reliability-and-scale.md` §6): every `[telemetry] interval_s`, one OTLP/HTTP export
//! (JSON, `POST …/v1/metrics`) of what the edge counts, with **no per-session label**: a label's
//! values are a few kinds and reasons, never a session, a person or a target. And agents' calls
//! as spans ([`spans`]), to the same collector's `…/v1/traces`.
//!
//! - **The metrics:** `salsa.sessions.open` (a gauge, by `kind`), `salsa.sessions.opened` (a
//!   cumulative sum since the edge started, by `kind`), `salsa.sessions.closed` (one, by `kind`
//!   and `reason`), and with `[siem]` `salsa.audit.export.lag`, the audit entries the SIEM hasn't
//!   been sent. And `salsa.relay.carried` (a cumulative sum, by `kind`: `connection` or `request`),
//!   what this node carried to the cluster's other nodes over the relay: a page
//!   that goes straight to its session's node adds nothing to it. And
//!   `salsa.pre_auth.refused` (a cumulative sum, by `transport`, `tcp` or `quic`, and `reason`,
//!   `per_address` or `deadline`), the connections refused before they authenticated, and
//!   `salsa.pre_auth.retried`, the QUIC connections asked to prove their address
//!   ([`crate::pre_auth`]). The resource is `service.name` `salsa`, `service.version`, `service.instance.id`
//!   (the node's name) and `host.name`.
//! - **The GPU encode broker's** (with `[gpu]`, while a broker is ready), as the supervisor knows
//!   it ([`crate::supervisor::Supervisor::gpu`]): `salsa.gpu.broker.sessions` (the desktops it
//!   encodes now) and `salsa.gpu.broker.capacity` (`[gpu] sessions`); and on NVENC, from NVML, the
//!   GPU's: OpenTelemetry's hardware metrics `hw.gpu.utilization` (`hw.gpu.task` `encoder`, a
//!   ratio), `hw.gpu.memory.usage` and `hw.gpu.memory.limit` (bytes), and
//!   `salsa.gpu.encoder.sessions`, `.fps` and `.latency` (µs), NVENC's sessions on the device,
//!   every process's. All are gauges labelled by the GPU alone: `hw.id` (`gpu` and the CUDA
//!   device), `hw.name` and `salsa.gpu.backend`.
//! - **Several nodes**: each node sends its own counts, of the sessions it holds,
//!   as a series of its own (`service.instance.id`), so that a collector's sum over the nodes is
//!   the instance's. The SIEM's lag is the exporting node's alone.
//! - **The connection** is the identity provider's client's (HTTPS, the web PKI's roots and
//!   `ca_file`), dialed directly as webhook witnesses are: the operator named the collector.
//! - **A failure** is logged once (`telemetry export failing`, naming the endpoint, metrics' or
//!   traces'), and once more when an export there goes through again (`telemetry export
//!   resumed`). Neither endpoint's export waits on the other's. No metric is queued: the sums are
//!   cumulative, so the next export carries what a lost one had.
//! - **The spans** that wait go after each interval's metrics, at most [`spans::BATCH`] in an
//!   export, and as soon as that many wait. One the collector didn't take stays queued for the
//!   next export (so it can arrive twice, with one span id); those dropped from a full queue are
//!   counted in the log once an export goes through (`telemetry spans dropped`). What waits when
//!   the server stops is sent once more, within its shutdown's grace.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow};
use salsa_control::oidc::http::HyperClient;
use salsa_control::store::now_ms;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::audit::Counts;
use crate::config::Telemetry;
use crate::pre_auth::{PreAuth, Reason, Transport};
use salsa_ipc::control::GpuState;

/// How long one export may take, connecting included.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(10);

/// The exporter, set up before the edge's sandbox.
pub(crate) struct Exporter {
    config: Telemetry,
    client: HyperClient,
    version: String,
    /// This node's name: `service.instance.id`.
    node: String,
    hostname: String,
    /// Unix nanoseconds when the edge started: the sums' start.
    start_ns: u64,
    /// The agents' calls' spans that wait for the collector.
    pub(crate) spans: Arc<spans::Spans>,
}

impl Exporter {
    /// Reads `ca_file` (a bad one refuses to start) and this host's name; `node` is this node's.
    pub(crate) fn open(config: &Telemetry, version: &str, node: &str) -> Result<Arc<Self>> {
        let roots = match &config.ca_file {
            None => Vec::new(),
            Some(path) => salsa_control::oidc::read_roots(path, "[telemetry] ca_file")
                .map_err(|e| anyhow!(e))?,
        };
        let client =
            HyperClient::new(&roots, version).map_err(|e| anyhow!("[telemetry] ca_file: {e:#}"))?;
        let hostname = std::fs::read_to_string("/proc/sys/kernel/hostname")
            .unwrap_or_default()
            .trim()
            .to_owned();
        Ok(Arc::new(Self {
            config: config.clone(),
            client,
            version: version.to_owned(),
            node: node.to_owned(),
            hostname,
            start_ns: now_ms() * 1_000_000,
            spans: Arc::default(),
        }))
    }

    /// Starts the export task, until `stop`.
    pub(crate) fn start(self: &Arc<Self>, state: AppState, stop: CancellationToken) {
        tokio::spawn(run(self.clone(), state, stop));
    }

    /// Every export's resource: the service, its version, this node and its host.
    fn resource(&self) -> Value {
        let mut resource = vec![
            attr("service.name", "salsa"),
            attr("service.version", &self.version),
            attr("service.instance.id", &self.node),
        ];
        if !self.hostname.is_empty() {
            resource.push(attr("host.name", &self.hostname));
        }
        json!({"attributes": resource})
    }

    /// One export's body, for `counts`, what the relay `carried` (connections, requests), what
    /// `pre_auth` refused and retried, the SIEM's lag and the GPU broker's state, at Unix
    /// nanoseconds `now_ns`.
    pub(crate) fn body(
        &self,
        counts: &Counts,
        (carried, pre_auth): ((u64, u64), &PreAuth),
        lag: Option<u64>,
        gpu: Option<&GpuState>,
        now_ns: u64,
    ) -> Value {
        let (start, now) = (self.start_ns.to_string(), now_ns.to_string());
        let point = |attributes: Vec<Value>, n: u64, sum: bool| {
            let mut p =
                json!({"attributes": attributes, "timeUnixNano": now, "asInt": n.to_string()});
            if sum {
                p["startTimeUnixNano"] = json!(start);
            }
            p
        };
        // Every kind that has opened is in the gauge, at 0 when none is open now.
        let open: Vec<Value> = counts
            .opened
            .iter()
            .map(|(kind, _)| {
                let n = counts
                    .open
                    .iter()
                    .find(|(k, _)| k == kind)
                    .map_or(0, |(_, n)| *n);
                point(vec![attr("kind", kind)], n, false)
            })
            .collect();
        let opened: Vec<Value> = counts
            .opened
            .iter()
            .map(|(kind, n)| point(vec![attr("kind", kind)], *n, true))
            .collect();
        let closed: Vec<Value> = counts
            .closed
            .iter()
            .map(|((kind, reason), n)| {
                point(vec![attr("kind", kind), attr("reason", reason)], *n, true)
            })
            .collect();
        let sum = |points: Vec<Value>| json!({"aggregationTemporality": 2, "isMonotonic": true, "dataPoints": points});
        let mut metrics = vec![
            json!({"name": "salsa.sessions.open", "unit": "{session}",
                   "description": "Sessions open now, by kind.",
                   "gauge": {"dataPoints": open}}),
            json!({"name": "salsa.sessions.opened", "unit": "{session}",
                   "description": "Sessions opened since the server started, by kind.",
                   "sum": sum(opened)}),
            json!({"name": "salsa.sessions.closed", "unit": "{session}",
                   "description": "Sessions closed since the server started, by kind and reason.",
                   "sum": sum(closed)}),
            json!({"name": "salsa.relay.carried", "unit": "{carried}",
            "description": "SWP connections and requests carried to the cluster's other nodes since the server started, by kind.",
            "sum": sum(vec![
                point(vec![attr("kind", "connection")], carried.0, true),
                point(vec![attr("kind", "request")], carried.1, true),
            ])}),
            json!({"name": "salsa.pre_auth.refused", "unit": "{connection}",
            "description": "Connections refused before they authenticated since the server started, by transport and reason.",
            "sum": sum(pre_auth_points(pre_auth.refused(), |labels, n| point(labels, n, true)))}),
            json!({"name": "salsa.pre_auth.retried", "unit": "{connection}",
            "description": "QUIC connections asked to prove their address (a Retry) since the server started.",
            "sum": sum(vec![point(Vec::new(), pre_auth.retried(), true)])}),
        ];
        if let Some(lag) = lag {
            metrics.push(json!({"name": "salsa.audit.export.lag", "unit": "{entry}",
                "description": "Audit entries the SIEM hasn't been sent.",
                "gauge": {"dataPoints": [point(Vec::new(), lag, false)]}}));
        }
        if let Some(gpu) = gpu {
            metrics.extend(gpu_metrics(gpu, &now));
        }
        json!({"resourceMetrics": [{
            "resource": self.resource(),
            "scopeMetrics": [{"scope": {"name": "salsa", "version": self.version}, "metrics": metrics}],
        }]})
    }

    /// One export's body of `spans`.
    fn traces_body(&self, spans: Vec<Value>) -> Value {
        json!({"resourceSpans": [{
            "resource": self.resource(),
            "scopeSpans": [{"scope": {"name": "salsa", "version": self.version}, "spans": spans}],
        }]})
    }

    /// Sends one export to `url`: the error says why it failed.
    async fn send(&self, url: &url::Url, body: &Value) -> Result<(), String> {
        let answer = self
            .client
            .post_json(url, body.to_string().as_bytes(), TIMEOUT)
            .await?;
        if (200..300).contains(&answer.status) {
            Ok(())
        } else {
            Err(format!("HTTP {}", answer.status))
        }
    }

    /// Sends the spans that wait, oldest first, until none does or an export fails. A span stays
    /// queued until the collector has it, so dropping this mid-export loses none.
    async fn send_spans(&self) -> Result<(), String> {
        while let Some((through, spans)) = self.spans.oldest() {
            self.send(&self.config.traces_url, &self.traces_body(spans))
                .await?;
            self.spans.sent(through);
        }
        let dropped = self.spans.take_dropped();
        if dropped > 0 {
            tracing::warn!(
                dropped,
                collector = %self.config.traces_url,
                "telemetry spans dropped: the collector didn't take them in time"
            );
        }
        Ok(())
    }

    /// The server is stopping: the spans that wait are sent once more, until `deadline`.
    pub(crate) async fn flush(&self, deadline: tokio::time::Instant) {
        let _ = tokio::time::timeout_at(deadline, self.send_spans()).await;
    }
}

/// A point for each transport and reason of `refused` ([`PreAuth::refused`]), by `point`.
fn pre_auth_points(refused: [[u64; 2]; 2], point: impl Fn(Vec<Value>, u64) -> Value) -> Vec<Value> {
    Transport::ALL
        .iter()
        .flat_map(|t| Reason::ALL.iter().map(move |r| (*t, *r)))
        .map(|(t, r)| {
            point(
                vec![attr("transport", t.as_str()), attr("reason", r.as_str())],
                refused[t as usize][r as usize],
            )
        })
        .collect()
}

/// The GPU broker's gauges, at `now` (Unix nanoseconds, as OTLP/JSON writes them).
fn gpu_metrics(gpu: &GpuState, now: &str) -> Vec<Value> {
    let labels = || {
        vec![
            attr("hw.id", &format!("gpu{}", gpu.device)),
            attr("hw.name", &gpu.name),
            attr("salsa.gpu.backend", &gpu.backend),
        ]
    };
    let gauge = |name: &str,
                 unit: &str,
                 description: &str,
                 attributes: Vec<Value>,
                 value: Value| {
        let mut p = json!({"attributes": attributes, "timeUnixNano": now});
        match value {
            Value::Number(n) if n.is_f64() => p["asDouble"] = Value::Number(n),
            n => p["asInt"] = json!(n.to_string()),
        }
        json!({"name": name, "unit": unit, "description": description, "gauge": {"dataPoints": [p]}})
    };
    let mut metrics = vec![
        gauge(
            "salsa.gpu.broker.sessions",
            "{session}",
            "Desktops the GPU encode broker encodes now.",
            labels(),
            json!(gpu.attached),
        ),
        gauge(
            "salsa.gpu.broker.capacity",
            "{session}",
            "Desktops the GPU encode broker may encode at once ([gpu] sessions).",
            labels(),
            json!(gpu.capacity),
        ),
    ];
    let Some(usage) = gpu.usage else {
        return metrics;
    };
    if let Some(percent) = usage.encoder_percent {
        let mut attributes = labels();
        attributes.push(attr("hw.gpu.task", "encoder"));
        metrics.push(gauge(
            "hw.gpu.utilization",
            "1",
            "The GPU's encoder's busy share of NVML's last sampling period.",
            attributes,
            json!(f64::from(percent) / 100.0),
        ));
    }
    let more = [
        (
            usage.memory_used,
            "hw.gpu.memory.usage",
            "By",
            "The GPU's memory in use.",
        ),
        (
            usage.memory_total,
            "hw.gpu.memory.limit",
            "By",
            "The GPU's memory.",
        ),
        (
            usage.encoder_sessions.map(u64::from),
            "salsa.gpu.encoder.sessions",
            "{session}",
            "NVENC sessions open on the GPU, every process's.",
        ),
        (
            usage.encoder_fps.map(u64::from),
            "salsa.gpu.encoder.fps",
            "{frame}/s",
            "NVENC's mean frames per second over its sessions.",
        ),
        (
            usage.encoder_latency_us.map(u64::from),
            "salsa.gpu.encoder.latency",
            "us",
            "NVENC's mean encode latency over its sessions.",
        ),
    ];
    for (value, name, unit, description) in more {
        if let Some(value) = value {
            metrics.push(gauge(name, unit, description, labels(), json!(value)));
        }
    }
    metrics
}

/// An OTLP string attribute.
pub(crate) fn attr(key: &str, value: &str) -> Value {
    json!({"key": key, "value": {"stringValue": value}})
}

/// The export task: the metrics every `interval_s`, the first after one interval, and the spans
/// with them and whenever [`spans::BATCH`] of them wait. Each goes to its own endpoint whatever
/// came of the other's export: a collector that takes only traces still gets the spans.
async fn run(exporter: Arc<Exporter>, state: AppState, stop: CancellationToken) {
    let config = &exporter.config;
    let mut tick = tokio::time::interval(Duration::from_secs(config.interval_s));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick.tick().await;
    let (mut metrics_failing, mut traces_failing) = (false, false);
    loop {
        let metrics = tokio::select! {
            _ = stop.cancelled() => return,
            _ = tick.tick() => true,
            _ = exporter.spans.batch.notified() => false,
        };
        let metrics = async {
            if !metrics {
                return None;
            }
            // The lag is the exporting node's to say, so that the nodes' sum is the instance's.
            let lag = match &state.siem {
                Some(siem) if siem.exporting() => {
                    let delivered = siem.delivered();
                    state
                        .db
                        .run(|s| s.audit_head())
                        .await
                        .ok()
                        .map(|(head, _)| head.saturating_sub(delivered))
                }
                _ => None,
            };
            let gpu = state.supervisor.gpu().await;
            let body = exporter.body(
                &state.audit.counts(),
                (state.relay.carried(), &state.pre_auth),
                lag,
                gpu.as_ref(),
                now_ms() * 1_000_000,
            );
            Some(exporter.send(&config.metrics_url, &body).await)
        };
        let (metrics, traces) = tokio::select! {
            _ = stop.cancelled() => return,
            sent = async { tokio::join!(metrics, exporter.send_spans()) } => sent,
        };
        if let Some(sent) = metrics {
            said(&config.metrics_url, &mut metrics_failing, sent);
        }
        said(&config.traces_url, &mut traces_failing, traces);
    }
}

/// Logs what came of an export to `url` when it differs from the last one's: its first failure,
/// and its first success after one.
fn said(url: &url::Url, failing: &mut bool, sent: Result<(), String>) {
    match sent {
        Ok(()) if *failing => {
            *failing = false;
            tracing::info!(collector = %url, "telemetry export resumed");
        }
        Ok(()) => {}
        Err(error) if !*failing => {
            *failing = true;
            tracing::error!(collector = %url, error = %error, "telemetry export failing");
        }
        Err(_) => {}
    }
}

pub(crate) mod spans;
#[cfg(test)]
mod tests;
