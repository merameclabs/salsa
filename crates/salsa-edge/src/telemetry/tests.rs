use std::path::{Path, PathBuf};
use std::sync::Mutex;

use axum::http::HeaderMap;
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

use super::*;
use crate::config::Config;
use crate::first_run::tests::state_with;
use crate::testlog::Logs;

/// An HTTPS collector on loopback with a test CA's certificate: its base URL, the CA's file, and
/// each request's path, Content-Type and body. While `dir` has a file `down`, it answers 503 to
/// each request whose path holds the file's words: to all, while it is empty.
async fn collector(dir: &Path) -> (url::Url, PathBuf, Arc<Mutex<Vec<(String, String, Value)>>>) {
    let info = salsa_devkit::cert::write_test_cert(
        &dir.join("otel"),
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
    let got: Arc<Mutex<Vec<(String, String, Value)>>> = Arc::default();
    let seen = got.clone();
    let down = dir.join("down");
    let app = axum::Router::new().fallback(
        move |uri: axum::http::Uri, headers: HeaderMap, body: String| {
            let seen = seen.clone();
            let down =
                std::fs::read_to_string(&down).is_ok_and(|only| uri.path().contains(only.trim()));
            async move {
                let ctype = headers
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .to_owned();
                let json = serde_json::from_str(&body).unwrap_or(Value::Null);
                seen.lock()
                    .unwrap()
                    .push((uri.path().to_owned(), ctype, json));
                if down {
                    axum::http::StatusCode::SERVICE_UNAVAILABLE
                } else {
                    axum::http::StatusCode::OK
                }
            }
        },
    );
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
    let url = url::Url::parse(&format!("https://127.0.0.1:{port}/")).unwrap();
    (url, path("ca_file"), got)
}

/// A metric of an export, by name.
fn metric<'a>(body: &'a Value, name: &str) -> &'a Value {
    body["resourceMetrics"][0]["scopeMetrics"][0]["metrics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == name)
        .unwrap_or_else(|| panic!("no {name} in {body}"))
}

#[tokio::test]
async fn the_metrics_go_to_the_collector_with_no_sessions_label() {
    let (logs, _guard) = Logs::capture();
    let root = tempfile::tempdir().unwrap();
    let (url, ca_file, got) = collector(root.path()).await;
    let config = Config {
        telemetry: Some(Telemetry {
            metrics_url: url.join("otlp/v1/metrics").unwrap(),
            traces_url: url.join("otlp/v1/traces").unwrap(),
            ca_file: Some(ca_file),
            interval_s: 1,
        }),
        ..Config::login_without_file()
    };
    let (state, _dir) = state_with(config).await;
    state
        .audit
        .opened("s-1", "dev", "terminal", "dev-ssh", "u", None, None);
    state
        .audit
        .opened("s-2", "dev", "terminal", "dev-ssh", "u", None, None);
    state
        .audit
        .opened("s-3", "dev", "agent", "dev-ssh", "u", Some("h"), None);
    state.audit.closed("s-2", "client_closed");
    let stop = CancellationToken::new();
    state
        .telemetry
        .as_ref()
        .unwrap()
        .start(state.clone(), stop.clone());
    let mut body = Value::Null;
    for _ in 0..1000 {
        if let Some((path, ctype, b)) = got.lock().unwrap().first().cloned() {
            assert_eq!(path, "/otlp/v1/metrics");
            assert_eq!(ctype, "application/json");
            body = b;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    stop.cancel();
    assert!(!body.is_null(), "no export within 10 s");
    let resource = &body["resourceMetrics"][0]["resource"]["attributes"];
    assert_eq!(
        resource[0],
        json!({"key": "service.name", "value": {"stringValue": "salsa"}})
    );
    // Each node's series is its own: the node's name is the service's instance.
    let instance = resource
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["key"] == "service.instance.id")
        .unwrap_or_else(|| panic!("no service.instance.id in {resource}"));
    assert_eq!(
        instance["value"]["stringValue"],
        state.db.node(),
        "{resource}"
    );
    let points = |name: &str, kind: &str| -> Vec<Value> {
        let m = metric(&body, name);
        let data = if m["gauge"].is_object() {
            &m["gauge"]
        } else {
            &m["sum"]
        };
        data["dataPoints"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["attributes"][0]["value"]["stringValue"] == kind)
            .cloned()
            .collect()
    };
    assert_eq!(points("salsa.sessions.open", "terminal")[0]["asInt"], "1");
    assert_eq!(points("salsa.sessions.open", "agent")[0]["asInt"], "1");
    assert_eq!(points("salsa.sessions.opened", "terminal")[0]["asInt"], "2");
    let closed = points("salsa.sessions.closed", "terminal");
    assert_eq!(
        closed[0]["attributes"][1],
        json!({"key": "reason", "value": {"stringValue": "client_closed"}})
    );
    assert_eq!(closed[0]["asInt"], "1");
    assert_eq!(
        metric(&body, "salsa.sessions.opened")["sum"]["aggregationTemporality"],
        2
    );
    // One node alone carries nothing.
    assert_eq!(points("salsa.relay.carried", "connection")[0]["asInt"], "0");
    assert_eq!(points("salsa.relay.carried", "request")[0]["asInt"], "0");
    // Pre-auth hardening: each transport's refusals by reason, and the QUIC Retries, none here.
    let refused = metric(&body, "salsa.pre_auth.refused")["sum"]["dataPoints"].clone();
    let labels: Vec<(Value, Value, Value)> = refused
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let value = |i: usize| p["attributes"][i]["value"]["stringValue"].clone();
            (value(0), value(1), p["asInt"].clone())
        })
        .collect();
    assert_eq!(
        labels,
        [
            ("tcp", "per_address"),
            ("tcp", "deadline"),
            ("quic", "per_address"),
            ("quic", "deadline"),
        ]
        .map(|(t, r)| (json!(t), json!(r), json!("0")))
    );
    assert_eq!(
        metric(&body, "salsa.pre_auth.retried")["sum"]["dataPoints"][0]["asInt"],
        "0"
    );
    // No label names a session, a person or a target.
    let text = body.to_string();
    for private in ["s-1", "s-3", "dev-ssh", "\"h\""] {
        assert!(!text.contains(private), "{private} in {text}");
    }
    assert_eq!(logs.count("telemetry export failing"), 0);
}

#[tokio::test]
async fn a_collector_that_is_down_is_said_once() {
    let (logs, _guard) = Logs::capture();
    let config = Config {
        telemetry: Some(Telemetry {
            // Nothing listens on port 9.
            metrics_url: url::Url::parse("https://127.0.0.1:9/v1/metrics").unwrap(),
            traces_url: url::Url::parse("https://127.0.0.1:9/v1/traces").unwrap(),
            ca_file: None,
            interval_s: 1,
        }),
        ..Config::login_without_file()
    };
    let (state, _dir) = state_with(config).await;
    let stop = CancellationToken::new();
    state
        .telemetry
        .as_ref()
        .unwrap()
        .start(state.clone(), stop.clone());
    for _ in 0..1000 {
        if logs.count("telemetry export failing") > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;
    stop.cancel();
    assert_eq!(logs.count("telemetry export failing"), 1);
}

/// A state whose `[telemetry]` names the collector at `url`, every `interval_s`.
async fn state_at(
    url: &url::Url,
    ca_file: PathBuf,
    interval_s: u64,
) -> (AppState, tempfile::TempDir) {
    let config = Config {
        telemetry: Some(Telemetry {
            metrics_url: url.join("otlp/v1/metrics").unwrap(),
            traces_url: url.join("otlp/v1/traces").unwrap(),
            ca_file: Some(ca_file),
            interval_s,
        }),
        ..Config::login_without_file()
    };
    state_with(config).await
}

/// The `n` of each span the collector got at `/otlp/v1/traces`, an export a list.
fn exported(got: &Mutex<Vec<(String, String, Value)>>) -> Vec<Vec<u64>> {
    got.lock()
        .unwrap()
        .iter()
        .filter(|(path, _, _)| path == "/otlp/v1/traces")
        .map(|(_, _, body)| {
            body["resourceSpans"][0]["scopeSpans"][0]["spans"]
                .as_array()
                .unwrap_or_else(|| panic!("no spans in {body}"))
                .iter()
                .map(|s| s["n"].as_u64().unwrap())
                .collect()
        })
        .collect()
}

/// Spans go to the collector's `v1/traces` as soon as a batch of them waits, however long the
/// interval, at most a batch in an export, in order, under the metrics' resource; and what waits
/// when the server stops goes then.
#[tokio::test]
async fn spans_go_to_the_collector_a_batch_at_a_time() {
    let root = tempfile::tempdir().unwrap();
    let (url, ca_file, got) = collector(root.path()).await;
    let (state, _dir) = state_at(&url, ca_file, 3600).await;
    let exporter = state.telemetry.clone().unwrap();
    let stop = CancellationToken::new();
    exporter.start(state.clone(), stop.clone());
    let total = spans::BATCH as u64 + 3;
    for n in 0..total {
        exporter.spans.push(json!({"n": n}));
    }
    // A span waits until the collector has answered for it.
    for _ in 0..1000 {
        if exporter.spans.oldest().is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(exporter.spans.oldest().is_none(), "spans still wait");
    let exports = exported(&got);
    assert_eq!(exports.concat(), (0..total).collect::<Vec<_>>());
    assert!(
        exports.iter().all(|e| e.len() <= spans::BATCH),
        "{exports:?}"
    );
    {
        let got = got.lock().unwrap();
        // No metrics yet: the interval is an hour.
        assert!(got.iter().all(|(path, _, _)| path == "/otlp/v1/traces"));
        let (_, ctype, body) = &got[0];
        assert_eq!(ctype, "application/json");
        let resource = &body["resourceSpans"][0]["resource"]["attributes"];
        assert_eq!(
            resource[0],
            json!({"key": "service.name", "value": {"stringValue": "salsa"}})
        );
        assert_eq!(resource[2]["key"], "service.instance.id");
        assert_eq!(resource[2]["value"]["stringValue"], state.db.node());
        assert_eq!(
            body["resourceSpans"][0]["scopeSpans"][0]["scope"]["name"],
            "salsa"
        );
    }
    // Fewer than a batch wait for the interval, or for the server's stop.
    exporter.spans.push(json!({"n": total}));
    stop.cancel();
    exporter
        .flush(tokio::time::Instant::now() + Duration::from_secs(10))
        .await;
    assert_eq!(exported(&got).concat().len() as u64, total + 1);
}

/// While the collector refuses them the spans wait, the newest [`spans::QUEUE`] of them; once it
/// takes them they go, and the log says how many were dropped.
#[tokio::test]
async fn spans_wait_for_a_collector_that_is_down() {
    let (logs, _guard) = Logs::capture();
    let root = tempfile::tempdir().unwrap();
    let (url, ca_file, got) = collector(root.path()).await;
    let (state, _dir) = state_at(&url, ca_file, 3600).await;
    let exporter = state.telemetry.clone().unwrap();
    std::fs::write(root.path().join("down"), "").unwrap();
    let total = spans::QUEUE as u64 + 5;
    for n in 0..total {
        exporter.spans.push(json!({"n": n}));
    }
    assert_eq!(exporter.send_spans().await, Err("HTTP 503".to_owned()));
    assert_eq!(exporter.send_spans().await, Err("HTTP 503".to_owned()));
    // The same batch was offered twice, and still waits: the oldest five are gone.
    let offered = exported(&got);
    assert_eq!(offered.len(), 2);
    assert_eq!(offered[0], offered[1]);
    assert_eq!(offered[0][0], 5);
    assert_eq!(logs.count("telemetry spans dropped"), 0);
    std::fs::remove_file(root.path().join("down")).unwrap();
    assert_eq!(exporter.send_spans().await, Ok(()));
    let taken = exported(&got)[2..].concat();
    assert_eq!(taken, (5..total).collect::<Vec<_>>());
    assert!(exporter.spans.oldest().is_none());
    assert_eq!(logs.count("telemetry spans dropped"), 1);
    assert_eq!(logs.count("dropped=5"), 1);
    // Nothing more to say at the next export.
    assert_eq!(exporter.send_spans().await, Ok(()));
    assert_eq!(logs.count("telemetry spans dropped"), 1);
}

/// The metrics and the spans go each to its endpoint whatever came of the other's export: a
/// collector that takes only traces gets the spans at each interval, and one that refuses only
/// them still gets the metrics. The log names the endpoint that failed, and that it resumed.
#[tokio::test]
async fn each_endpoint_s_export_goes_whatever_came_of_the_other_s() {
    let (logs, _guard) = Logs::capture();
    let root = tempfile::tempdir().unwrap();
    let (url, ca_file, got) = collector(root.path()).await;
    let (state, _dir) = state_at(&url, ca_file, 1).await;
    let exporter = state.telemetry.clone().unwrap();
    let stop = CancellationToken::new();
    let down = root.path().join("down");
    // A backend that takes traces alone: the metrics are refused, the spans still go.
    std::fs::write(&down, "metrics").unwrap();
    exporter.start(state.clone(), stop.clone());
    for n in 0..3 {
        exporter.spans.push(json!({"n": n}));
    }
    within_10_s(|| {
        exporter.spans.oldest().is_none() && logs.count("telemetry export failing") == 1
    })
    .await;
    assert!(exporter.spans.oldest().is_none(), "{}", logs.text());
    assert_eq!(exported(&got).concat(), [0, 1, 2]);
    assert!(
        got.lock()
            .unwrap()
            .iter()
            .any(|(path, _, _)| path == "/otlp/v1/metrics")
    );
    let failing = logs.lines("telemetry export failing");
    assert_eq!(failing.len(), 1, "{failing:?}");
    assert!(failing[0].contains("/otlp/v1/metrics"), "{failing:?}");

    // Now the traces are refused: the metrics resume, the spans wait, and the log says which.
    std::fs::write(&down, "traces").unwrap();
    exporter.spans.push(json!({"n": 3}));
    within_10_s(|| logs.count("telemetry export failing") == 2 && logs.count("resumed") == 1).await;
    let failing = logs.lines("telemetry export failing");
    assert_eq!(failing.len(), 2, "{}", logs.text());
    assert!(failing[1].contains("/otlp/v1/traces"), "{failing:?}");
    let resumed = logs.lines("telemetry export resumed");
    assert_eq!(resumed.len(), 1, "{}", logs.text());
    assert!(resumed[0].contains("/otlp/v1/metrics"), "{resumed:?}");
    assert!(exporter.spans.oldest().is_some());

    // And back: the span that waited goes, and the traces' endpoint is said to have resumed.
    std::fs::remove_file(&down).unwrap();
    within_10_s(|| exporter.spans.oldest().is_none() && logs.count("resumed") == 2).await;
    stop.cancel();
    let resumed = logs.lines("telemetry export resumed");
    assert_eq!(resumed.len(), 2, "{}", logs.text());
    assert!(resumed[1].contains("/otlp/v1/traces"), "{resumed:?}");
    assert!(exporter.spans.oldest().is_none());
}

/// Waits until `done`, 10 s at most.
async fn within_10_s(done: impl Fn() -> bool) {
    for _ in 0..1000 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The GPU broker's telemetry: with a broker, its sessions against its capacity; on NVENC, the
/// GPU's encoder use, memory and NVENC sessions from NVML, as gauges whose only labels name the
/// GPU; none of it without a broker, and no NVML metric without a reading.
#[test]
fn the_gpu_broker_s_state_is_gauges_labelled_by_the_gpu_alone() {
    let config = Telemetry {
        metrics_url: url::Url::parse("https://otel.example/v1/metrics").unwrap(),
        traces_url: url::Url::parse("https://otel.example/v1/traces").unwrap(),
        ca_file: None,
        interval_s: 60,
    };
    let exporter = Exporter::open(&config, "9.9.9", "n1").unwrap();
    let counts = Counts::default();
    let names = |body: &Value| -> Vec<String> {
        body["resourceMetrics"][0]["scopeMetrics"][0]["metrics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let none = exporter.body(
        &counts,
        ((0, 0), &PreAuth::new(Default::default())),
        None,
        None,
        7,
    );
    assert!(!names(&none).iter().any(|n| n.contains("gpu")), "{none}");

    let mut gpu = GpuState {
        backend: "nvenc".into(),
        device: 1,
        name: "NVIDIA L4".into(),
        attached: 3,
        capacity: 8,
        usage: None,
    };
    let body = exporter.body(
        &counts,
        ((0, 0), &PreAuth::new(Default::default())),
        None,
        Some(&gpu),
        7,
    );
    assert_eq!(
        names(&body)[6..],
        ["salsa.gpu.broker.sessions", "salsa.gpu.broker.capacity"]
    );
    let labels = json!([
        {"key": "hw.id", "value": {"stringValue": "gpu1"}},
        {"key": "hw.name", "value": {"stringValue": "NVIDIA L4"}},
        {"key": "salsa.gpu.backend", "value": {"stringValue": "nvenc"}},
    ]);
    let point = |body: &Value, name: &str| metric(body, name)["gauge"]["dataPoints"][0].clone();
    let sessions = point(&body, "salsa.gpu.broker.sessions");
    assert_eq!(
        (
            &sessions["asInt"],
            &sessions["attributes"],
            &sessions["timeUnixNano"]
        ),
        (&json!("3"), &labels, &json!("7"))
    );
    assert_eq!(point(&body, "salsa.gpu.broker.capacity")["asInt"], "8");

    gpu.usage = Some(salsa_ipc::broker::GpuUsage {
        encoder_percent: Some(37),
        memory_used: Some(3 << 30),
        memory_total: Some(24 << 30),
        encoder_sessions: Some(4),
        encoder_fps: Some(59),
        encoder_latency_us: Some(1250),
    });
    let body = exporter.body(
        &counts,
        ((0, 0), &PreAuth::new(Default::default())),
        None,
        Some(&gpu),
        7,
    );
    let util = point(&body, "hw.gpu.utilization");
    assert_eq!(util["asDouble"], 0.37);
    assert_eq!(
        util["attributes"][3],
        json!({"key": "hw.gpu.task", "value": {"stringValue": "encoder"}})
    );
    assert_eq!(metric(&body, "hw.gpu.utilization")["unit"], "1");
    for (name, unit, value) in [
        ("hw.gpu.memory.usage", "By", "3221225472"),
        ("hw.gpu.memory.limit", "By", "25769803776"),
        ("salsa.gpu.encoder.sessions", "{session}", "4"),
        ("salsa.gpu.encoder.fps", "{frame}/s", "59"),
        ("salsa.gpu.encoder.latency", "us", "1250"),
    ] {
        assert_eq!(metric(&body, name)["unit"], unit, "{name}");
        let p = point(&body, name);
        assert_eq!(
            (&p["asInt"], &p["attributes"]),
            (&json!(value), &labels),
            "{name}"
        );
    }
    // A reading NVML couldn't make is no metric, not a zero.
    gpu.usage = Some(salsa_ipc::broker::GpuUsage {
        memory_used: Some(1),
        ..Default::default()
    });
    let body = exporter.body(
        &counts,
        ((0, 0), &PreAuth::new(Default::default())),
        None,
        Some(&gpu),
        7,
    );
    assert_eq!(
        names(&body)[6..],
        [
            "salsa.gpu.broker.sessions",
            "salsa.gpu.broker.capacity",
            "hw.gpu.memory.usage"
        ]
    );
}
