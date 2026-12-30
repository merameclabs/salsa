use std::path::PathBuf;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use salsa_control::audit::Event;
use tokio::io::AsyncReadExt;

use super::*;
use crate::testlog::Logs;

/// A syslog receiver over TLS on loopback (RFC 5425), with a test CA's certificate: each message
/// it reads, by its octet-counting frames. [`Receiver::stop`] closes it and every connection.
struct Receiver {
    port: u16,
    messages: Arc<Mutex<Vec<String>>>,
    stop: CancellationToken,
}

/// A TLS acceptor with a test CA's certificate, made in `dir/siem/`, and the CA's file.
fn acceptor(dir: &Path) -> (tokio_rustls::TlsAcceptor, PathBuf) {
    let info = salsa_devkit::cert::write_test_cert(
        &dir.join("siem"),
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
    (tls, path("ca_file"))
}

impl Receiver {
    /// On `port`, or any port for 0.
    async fn start(tls: &tokio_rustls::TlsAcceptor, port: u16) -> Self {
        let tls = tls.clone();
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let messages = Arc::new(Mutex::new(Vec::new()));
        let stop = CancellationToken::new();
        let (got, stopped) = (messages.clone(), stop.clone());
        tokio::spawn(async move {
            loop {
                let tcp = tokio::select! {
                    _ = stopped.cancelled() => return,
                    accepted = listener.accept() => match accepted {
                        Ok((tcp, _)) => tcp,
                        Err(_) => return,
                    },
                };
                let (tls, got, stopped) = (tls.clone(), got.clone(), stopped.clone());
                tokio::spawn(async move {
                    let Ok(mut stream) = tls.accept(tcp).await else {
                        return;
                    };
                    tokio::select! {
                        _ = stopped.cancelled() => {}
                        _ = read_frames(&mut stream, &got) => {}
                    }
                });
            }
        });
        Self {
            port,
            messages,
            stop,
        }
    }

    fn stop(&self) {
        self.stop.cancel();
    }

    fn messages(&self) -> Vec<String> {
        self.messages.lock().unwrap().clone()
    }

    /// Each message's OCSF event's `metadata.sequence`, in the order received.
    fn seqs(&self) -> Vec<u64> {
        self.messages()
            .iter()
            .map(|m| event_of(m)["metadata"]["sequence"].as_u64().unwrap())
            .collect()
    }
}

/// Reads `LEN SP MSG` frames until the stream ends.
async fn read_frames<S: tokio::io::AsyncRead + Unpin>(stream: &mut S, got: &Mutex<Vec<String>>) {
    loop {
        let mut len = 0usize;
        loop {
            let Ok(b) = stream.read_u8().await else {
                return;
            };
            match b {
                b'0'..=b'9' => len = len * 10 + usize::from(b - b'0'),
                b' ' => break,
                _ => panic!("a frame's length has {b:?}"),
            }
        }
        let mut msg = vec![0u8; len];
        if stream.read_exact(&mut msg).await.is_err() {
            return;
        }
        got.lock().unwrap().push(String::from_utf8(msg).unwrap());
    }
}

/// The OCSF event of a message: what follows its BOM.
fn event_of(message: &str) -> Value {
    let (_, json) = message.split_once('\u{feff}').expect("a BOM");
    serde_json::from_str(json).unwrap()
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

fn entry(seq: u64, action: &str, subject: &str) -> Entry {
    Entry {
        seq,
        at: "2026-12-05T10:20:30Z".into(),
        actor: "cli:1000".into(),
        action: action.into(),
        subject: subject.into(),
        detail: json!({"kind": "terminal"}),
    }
}

#[test]
fn siem_message_is_rfc5424_framed_by_octet_count_with_ocsf() {
    let e = entry(7, "session.opened", "s-1");
    let event = ocsf(&e, "1.2.3");
    let msg = message(&e, "gw1", &event);
    let text = String::from_utf8(msg.clone()).unwrap();
    assert!(
        text.starts_with("<110>1 2026-12-05T10:20:30Z gw1 salsa - session.opened - \u{feff}{"),
        "{text}"
    );
    let framed = frame(&msg);
    assert_eq!(
        framed,
        [format!("{} ", msg.len()).into_bytes(), msg.clone()].concat()
    );
    assert_eq!(event_of(&text), event);
    assert_eq!(
        event,
        json!({
            "activity_id": 1, "activity_name": "Create",
            "category_uid": 6, "category_name": "Application Activity",
            "class_uid": 6003, "class_name": "API Activity",
            "type_uid": 600301, "type_name": "API Activity: Create",
            "severity_id": 1, "severity": "Informational",
            "time": 1_796_466_030_000_i64,
            "message": "session.opened",
            "metadata": {
                "version": "1.3.0", "uid": "7", "sequence": 7, "log_name": "audit",
                "product": {"name": "Salsa", "vendor_name": "Salsa", "version": "1.2.3"},
            },
            "actor": {"user": {"uid": "cli:1000"}},
            "api": {"operation": "session.opened", "service": {"name": "Salsa"}},
            "resources": [{"uid": "s-1", "type": "session"}],
            "unmapped": {"detail": {"kind": "terminal"}},
        })
    );
    // No subject, no resources; each verb its activity.
    assert!(
        ocsf(&entry(1, "setup.completed", ""), "v")
            .get("resources")
            .is_none()
    );
    for (action, id) in [
        ("target.removed", 4),
        ("recording.played", 2),
        ("policy.set", 3),
        ("role.granted", 1),
        ("client.code", 99),
    ] {
        assert_eq!(
            ocsf(&entry(1, action, "x"), "v")["activity_id"],
            id,
            "{action}"
        );
    }
    // A sign-in's address is the event's source; an address that is
    // no IP isn't.
    let mut signed_in = entry(2, "login.signed_in", "ls-0123456789abcdef");
    signed_in.detail = json!({"method": "passkey", "address": "2001:db8::7"});
    let event = ocsf(&signed_in, "v");
    assert_eq!(event["src_endpoint"], json!({"ip": "2001:db8::7"}));
    assert_eq!(event["unmapped"]["detail"]["method"], "passkey");
    signed_in.detail["address"] = json!("*");
    assert!(ocsf(&signed_in, "v").get("src_endpoint").is_none());
    // HOSTNAME and MSGID keep to RFC 5424's characters and lengths.
    assert_eq!(hostname("gw1.example\n"), "gw1.example");
    assert_eq!(hostname(""), "-");
    assert_eq!(hostname("a b"), "-");
    assert_eq!(msgid(&"x".repeat(40)), "x".repeat(32));
    assert_eq!(msgid(""), "-");
}

/// An audit entry appended as a CLI would, from outside the edge.
async fn append(db: &Db, subject: &str) -> u64 {
    let subject = subject.to_owned();
    db.run(move |s| {
        s.audit_append(
            "cli:1000",
            &subject,
            &Event::TargetRemoved {
                reason: None,
                secrets: Default::default(),
            },
            1_796_466_030,
        )
    })
    .await
    .unwrap()
}

fn saved(state: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(state.join("anchors").join(STATE_FILE)).unwrap()).unwrap()
}

#[tokio::test]
async fn siem_gets_every_audit_entry_in_order_through_an_outage_and_a_restart() {
    let (logs, _guard) = Logs::capture();
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    std::fs::create_dir_all(state.join("anchors")).unwrap();
    let db = Db::open_in(state.clone()).unwrap();
    for n in 1..=3 {
        append(&db, &format!("t{n}")).await;
    }
    let (tls, ca_file) = acceptor(dir.path());
    let receiver = Receiver::start(&tls, 0).await;
    let config = salsa_config::config::Siem {
        to: SiemTo::Syslog {
            host: "127.0.0.1".into(),
            port: receiver.port,
        },
        ca_file: Some(ca_file),
    };
    // The whole log, from entry 1, in order.
    let siem = Siem::open(&config, &state, "9.9.9").unwrap();
    let stop = CancellationToken::new();
    let exporting = siem.start(db.clone(), stop.clone());
    until("entries 1-3 arrive", || receiver.seqs() == [1, 2, 3]).await;
    let first = &receiver.messages()[0];
    assert!(first.contains(" salsa - target.removed - "), "{first}");
    assert_eq!(event_of(first)["resources"][0]["uid"], "t1");
    until("the cursor is saved", || saved(&state)["delivered"] == 3).await;
    assert_eq!(saved(&state)["address"], config.address());

    // The SIEM goes away: entries wait in the log, and the failure is in siem.json.
    receiver.stop();
    append(&db, "t4").await;
    until("the failure is saved", || {
        saved(&state)["error"].is_string()
    })
    .await;
    assert!(saved(&state)["failing_since_ms"].is_u64());
    assert_eq!(logs.count("audit export failing"), 1);
    append(&db, "t5").await;

    // It comes back on the same port: what waited arrives, in order, each at least once.
    let back = Receiver::start(&tls, receiver.port).await;
    until("entries 4 and 5 arrive", || back.seqs().ends_with(&[4, 5])).await;
    let seqs = back.seqs();
    assert!(
        seqs.windows(2).all(|w| w[0] < w[1]) && seqs.iter().all(|s| (1..=5).contains(s)),
        "{seqs:?}"
    );
    until("the success is saved", || {
        saved(&state)["delivered"] == 5 && saved(&state)["error"].is_null()
    })
    .await;
    assert!(logs.count("audit export resumed") >= 1);

    // A restart resumes after the cursor: nothing sent twice.
    stop.cancel();
    exporting.await.unwrap();
    let before = back.messages().len();
    append(&db, "t6").await;
    let siem = Siem::open(&config, &state, "9.9.9").unwrap();
    let stop = CancellationToken::new();
    let exporting = siem.start(db.clone(), stop.clone());
    until("entry 6 arrives", || back.seqs().last() == Some(&6)).await;
    assert_eq!(back.seqs()[before..], [6]);

    // Another SIEM gets the whole log; a cursor past the head is set back to it.
    stop.cancel();
    exporting.await.unwrap();
    let other = salsa_config::config::Siem {
        to: SiemTo::Syslog {
            host: "127.0.0.1".into(),
            port: back.port.wrapping_add(1).max(1),
        },
        ..config.clone()
    };
    Siem::open(&other, &state, "9.9.9").unwrap();
    assert_eq!(saved(&state)["delivered"], 0);
    let past = Siem::open(&config, &state, "9.9.9").unwrap();
    past.update(|s| s.delivered = 99).await;
    let stop = CancellationToken::new();
    past.start(db.clone(), stop.clone());
    until("the cursor is set back", || saved(&state)["delivered"] == 6).await;
    assert_eq!(logs.count("SIEM holds audit entries the log lacks"), 1);
    stop.cancel();
}

/// Several nodes on one store: one exports, so the SIEM gets each entry once; the
/// exporting node dies (its task gone, its lease not given back) and the other carries on from the
/// store's cursor once the lease runs out, sending again at most the batch the dead one hadn't
/// set the cursor for; a clean stop gives the lease back at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_node_exports_and_another_carries_on_when_it_dies() {
    let dir = tempfile::tempdir().unwrap();
    let store = salsa_control::store::Location::File(dir.path().join("salsa.db"));
    let (tls, ca_file) = acceptor(dir.path());
    let receiver = Receiver::start(&tls, 0).await;
    let config = salsa_config::config::Siem {
        to: SiemTo::Syslog {
            host: "127.0.0.1".into(),
            port: receiver.port,
        },
        ca_file: Some(ca_file),
    };
    let lease = Duration::from_millis(1500);
    let node = |name: &str| {
        let state = dir.path().join(name);
        std::fs::create_dir_all(state.join("anchors")).unwrap();
        let db = Db::open(store.clone(), name.into(), 2).unwrap();
        let siem = Siem::open_as(&config, &state, "9.9.9", name, lease).unwrap();
        (db, siem, state)
    };
    let (db1, siem1, state1) = node("n1");
    let (db2, siem2, state2) = node("n2");
    for n in 1..=300 {
        append(&db1, &format!("t{n}")).await;
    }
    let (stop1, stop2) = (CancellationToken::new(), CancellationToken::new());
    let task1 = siem1.start(db1.clone(), stop1.clone());
    // The first to start takes the lease.
    until("n1 exports", || siem1.exporting()).await;
    let task2 = siem2.start(db2.clone(), stop2.clone());
    until("entries 1-300 arrive", || receiver.seqs().len() >= 300).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        receiver.seqs(),
        (1..=300).collect::<Vec<_>>(),
        "each once, in order"
    );
    assert!(siem1.exporting() && !siem2.exporting());
    assert_eq!(saved(&state1)["exporting"], true);
    assert_eq!(saved(&state2)["exporting"], false);
    until("the store's cursor is 300", || {
        db1.block(|s| s.siem_delivered(&config.address())).unwrap() == Some(300)
    })
    .await;

    // n1 dies: its task ends with its lease held. n2 takes over once the lease runs out.
    task1.abort();
    let _ = task1.await;
    let died = std::time::Instant::now();
    for n in 301..=400 {
        append(&db2, &format!("t{n}")).await;
    }
    until("n2 exports", || siem2.exporting()).await;
    // Within the item's 30 s (the lease is 1.5 s): a bound a stopped VM doesn't break.
    assert!(
        died.elapsed() < Duration::from_secs(30),
        "taken over in {:?}",
        died.elapsed()
    );
    until("entries 301-400 arrive", || {
        receiver.seqs().last() == Some(&400)
    })
    .await;
    let seqs = receiver.seqs();
    let mut each = seqs.clone();
    each.sort_unstable();
    each.dedup();
    assert_eq!(each, (1..=400).collect::<Vec<_>>(), "none lost");
    assert!(
        seqs.len() - each.len() <= BATCH as usize,
        "{} sent twice",
        seqs.len() - each.len()
    );

    // A clean stop gives it back: a node starting now takes it at once.
    stop2.cancel();
    task2.await.unwrap();
    assert!(!siem2.exporting());
    assert_eq!(
        db1.block(|s| s.lease_holder(SIEM)).unwrap(),
        None,
        "the lease given back"
    );
    let (db3, siem3, _state3) = node("n3");
    let stop3 = CancellationToken::new();
    let task3 = siem3.start(db3, stop3.clone());
    until("n3 exports", || siem3.exporting()).await;
    append(&db1, "t401").await;
    until("entry 401 arrives", || receiver.seqs().last() == Some(&401)).await;
    stop3.cancel();
    task3.await.unwrap();
}

/// An OTLP/HTTP collector over TLS on loopback: each export it took, by path,
/// and what it answers. While `down`, it answers 503 and takes nothing; otherwise 200 with
/// `answer`.
#[derive(Default)]
struct Collector {
    down: std::sync::atomic::AtomicBool,
    answer: Mutex<String>,
    took: Mutex<Vec<(String, Value)>>,
}

impl Collector {
    /// On any port: the collector and its base URL.
    async fn start(tls: &tokio_rustls::TlsAcceptor) -> (Arc<Self>, url::Url) {
        use hyper_util::rt::TokioIo;
        use hyper_util::service::TowerToHyperService;
        let me = Arc::new(Self::default());
        let seen = me.clone();
        let app = axum::Router::new().fallback(move |uri: axum::http::Uri, body: String| {
            let seen = seen.clone();
            async move {
                if seen.down.load(std::sync::atomic::Ordering::SeqCst) {
                    return (axum::http::StatusCode::SERVICE_UNAVAILABLE, String::new());
                }
                let json = serde_json::from_str(&body).unwrap_or(Value::Null);
                seen.took
                    .lock()
                    .unwrap()
                    .push((uri.path().to_owned(), json));
                (
                    axum::http::StatusCode::OK,
                    seen.answer.lock().unwrap().clone(),
                )
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let tls = tls.clone();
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
        let url = url::Url::parse(&format!("https://127.0.0.1:{port}/otlp/")).unwrap();
        (me, url)
    }

    /// Every log record it took, in order.
    fn records(&self) -> Vec<Value> {
        self.took
            .lock()
            .unwrap()
            .iter()
            .flat_map(|(_, body)| {
                body["resourceLogs"][0]["scopeLogs"][0]["logRecords"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            })
            .collect()
    }

    /// Each record's `salsa.audit.seq`, in the order taken.
    fn seqs(&self) -> Vec<u64> {
        self.records()
            .iter()
            .map(|r| {
                let seq = r["attributes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|a| a["key"] == "salsa.audit.seq")
                    .expect("a seq");
                seq["value"]["intValue"].as_str().unwrap().parse().unwrap()
            })
            .collect()
    }
}

/// An OTLP `AnyValue` back as JSON.
fn plain(any: &Value) -> Value {
    let o = any.as_object().unwrap();
    match o.iter().next() {
        None => Value::Null,
        Some((k, v)) => match k.as_str() {
            "stringValue" | "boolValue" | "doubleValue" => v.clone(),
            "intValue" => json!(v.as_str().unwrap().parse::<i64>().unwrap()),
            "arrayValue" => {
                Value::Array(v["values"].as_array().unwrap().iter().map(plain).collect())
            }
            "kvlistValue" => Value::Object(
                v["values"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|kv| (kv["key"].as_str().unwrap().to_owned(), plain(&kv["value"])))
                    .collect(),
            ),
            other => panic!("not an AnyValue: {other}"),
        },
    }
}

/// An entry's log record has its OCSF event as its body, intact, its time the
/// entry's, and its seq and action as attributes; an export's resource names the service and the
/// node.
#[test]
fn an_otlp_log_record_carries_the_entry_s_ocsf_event() {
    let mut e = entry(7, "session.opened", "s-1");
    e.detail = json!({"kind": "desktop", "ratio": 1.5, "none": null, "tags": ["a", 2, true]});
    let event = ocsf(&e, "1.2.3");
    let record = log_record(&e, &event, 42);
    assert_eq!(plain(&record["body"]), event);
    assert_eq!(record["timeUnixNano"], "1796466030000000000");
    assert_eq!(record["observedTimeUnixNano"], "42");
    assert_eq!(
        (&record["severityNumber"], &record["severityText"]),
        (&json!(9), &json!("INFO"))
    );
    assert_eq!(
        record["attributes"],
        json!([
            {"key": "salsa.audit.seq", "value": {"intValue": "7"}},
            {"key": "salsa.audit.action", "value": {"stringValue": "session.opened"}},
        ])
    );
}

/// With `[siem] otlp`, every audit entry reaches the collector's `/v1/logs`, in
/// order from 1, each once; while the collector refuses, entries wait in the log and the failure
/// is said once and kept in `siem.json`, then they follow in order, none twice; a restart resumes
/// from the cursor; records the collector says it rejected are logged and not sent again.
#[tokio::test]
async fn an_otlp_siem_gets_every_audit_entry_in_order_through_an_outage_and_a_restart() {
    let (logs, _guard) = Logs::capture();
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    std::fs::create_dir_all(state.join("anchors")).unwrap();
    let db = Db::open_in(state.clone()).unwrap();
    for n in 1..=3 {
        append(&db, &format!("t{n}")).await;
    }
    let (tls, ca_file) = acceptor(dir.path());
    let (collector, base) = Collector::start(&tls).await;
    let config = salsa_config::config::Siem {
        to: SiemTo::Otlp {
            logs_url: base.join("v1/logs").unwrap(),
        },
        ca_file: Some(ca_file),
    };
    let siem = Siem::open(&config, &state, "9.9.9").unwrap();
    let stop = CancellationToken::new();
    let exporting = siem.start(db.clone(), stop.clone());
    until("entries 1-3 arrive", || collector.seqs() == [1, 2, 3]).await;
    {
        let took = collector.took.lock().unwrap();
        let (path, body) = &took[0];
        assert_eq!(path, "/otlp/v1/logs");
        let resource = &body["resourceLogs"][0]["resource"]["attributes"];
        assert!(
            resource
                .as_array()
                .unwrap()
                .contains(&attr("service.instance.id", "n1")),
            "{resource}"
        );
        let record = &body["resourceLogs"][0]["scopeLogs"][0]["logRecords"][0];
        let event = plain(&record["body"]);
        assert_eq!(
            (&event["class_uid"], &event["metadata"]["sequence"]),
            (&json!(6003), &json!(1))
        );
        assert_eq!(event["resources"][0]["uid"], "t1");
        assert_eq!(event["api"]["operation"], "target.removed");
    }
    until("the cursor is saved", || saved(&state)["delivered"] == 3).await;
    assert_eq!(saved(&state)["address"], format!("{base}v1/logs").as_str());

    // The collector refuses: entries wait, and the failure is in siem.json and the log, once.
    collector
        .down
        .store(true, std::sync::atomic::Ordering::SeqCst);
    append(&db, "t4").await;
    until("the failure is saved", || {
        saved(&state)["error"]
            .as_str()
            .is_some_and(|e| e.contains("HTTP 503"))
    })
    .await;
    append(&db, "t5").await;
    assert_eq!(logs.count("audit export failing"), 1);
    collector
        .down
        .store(false, std::sync::atomic::Ordering::SeqCst);
    until("entries 4 and 5 arrive", || {
        collector.seqs().ends_with(&[4, 5])
    })
    .await;
    until("the success is saved", || {
        saved(&state)["delivered"] == 5 && saved(&state)["error"].is_null()
    })
    .await;
    assert_eq!(collector.seqs(), [1, 2, 3, 4, 5], "each once, in order");
    assert_eq!(logs.count("audit export resumed"), 1);

    // A restart resumes after the cursor.
    stop.cancel();
    exporting.await.unwrap();
    append(&db, "t6").await;
    let siem = Siem::open(&config, &state, "9.9.9").unwrap();
    let stop = CancellationToken::new();
    let exporting = siem.start(db.clone(), stop.clone());
    until("entry 6 arrives", || collector.seqs().last() == Some(&6)).await;
    assert_eq!(collector.seqs(), [1, 2, 3, 4, 5, 6]);

    // A partial success: the rejected records are logged, and not sent again.
    *collector.answer.lock().unwrap() =
        r#"{"partialSuccess":{"rejectedLogRecords":"1","errorMessage":"too big"}}"#.into();
    append(&db, "t7").await;
    until("the cursor passes 7", || saved(&state)["delivered"] == 7).await;
    assert_eq!(
        logs.count("audit export: the collector rejected entries"),
        1
    );
    assert!(logs.text().contains("too big"));
    tokio::time::sleep(POLL * 2).await;
    assert_eq!(collector.seqs(), [1, 2, 3, 4, 5, 6, 7]);
    stop.cancel();
    exporting.await.unwrap();
}
