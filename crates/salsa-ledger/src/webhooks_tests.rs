use std::sync::Mutex;
use std::sync::atomic::{AtomicU16, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use super::*;
use crate::events::Events;

const KEY: &[u8] = b"0123456789abcdef0123456789abcdef";

/// The signature is what another HMAC (Python's) makes of Standard Webhooks' example message.
#[test]
fn the_signature_is_standard_webhooks() {
    let key = STANDARD.decode("MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw").unwrap();
    let body = br#"{"test": 2432232314}"#;
    assert_eq!(
        signature(&key, "msg_p5jXN8AQM9LWM0D4loKWxJek", "1614265330", body),
        "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE="
    );
}

/// A receiver on loopback, which answers each request with `status`: its address, and each
/// request's headers and body.
async fn receiver(status: Arc<AtomicU16>) -> (String, mpsc::UnboundedReceiver<(String, String)>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/hook?token=q", listener.local_addr().unwrap());
    let (got, requests) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            let (head, body) = loop {
                let n = tcp.read(&mut buf).await.unwrap_or(0);
                request.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&request).into_owned();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let length = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length: "))
                        .map_or(0, |n| n.parse().unwrap());
                    if body.len() >= length {
                        break (head.to_owned(), body.to_owned());
                    }
                }
                assert_ne!(n, 0, "the request ended early");
            };
            let _ = got.send((head, body));
            let answer = format!(
                "HTTP/1.1 {} X\r\ncontent-length: 0\r\n\r\n",
                status.load(Ordering::SeqCst)
            );
            let _ = tcp.write_all(answer.as_bytes()).await;
        }
    });
    (url, requests)
}

fn header<'a>(head: &'a str, name: &str) -> &'a str {
    head.lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(": "))
        .unwrap_or_else(|| panic!("no {name} in {head}"))
}

async fn store(dir: &std::path::Path) -> (Db, Events) {
    let db = Db::open(
        salsa_control::store::Location::File(dir.join(salsa_control::store::DB_FILE)),
        "n1".into(),
        salsa_config::config::STORE_CONNECTIONS,
    )
    .unwrap();
    assert!(db.sealer().set_key(&[7; 32]));
    let events = Events::on(db.clone());
    events.start(CancellationToken::new()).await.unwrap();
    (db, events)
}

fn webhook(url: &str) -> Arc<Webhook> {
    webhook_of("dev", url)
}

fn webhook_of(principal: &str, url: &str) -> Arc<Webhook> {
    webhook_with(principal, url, false)
}

fn webhook_with(principal: &str, url: &str, server: bool) -> Arc<Webhook> {
    let config = salsa_config::config::Webhook {
        principal: principal.into(),
        url: url.parse().unwrap(),
        key: Arc::new(KEY.to_vec().into()),
        ca_file: None,
        server,
    };
    Webhook::open(&config, "0", Duration::from_secs(15)).unwrap()
}

/// The next request, its signature checked over its own id, time and body.
async fn next(got: &mut mpsc::UnboundedReceiver<(String, String)>) -> (String, Value) {
    let (head, body) = tokio::time::timeout(Duration::from_secs(20), got.recv())
        .await
        .expect("a message")
        .unwrap();
    assert!(head.starts_with("POST /hook?token=q HTTP/1.1"), "{head}");
    let (id, at) = (
        header(&head, "webhook-id"),
        header(&head, "webhook-timestamp"),
    );
    assert!((now() - at.parse::<i64>().unwrap()).abs() < 60, "{at}");
    assert_eq!(
        header(&head, "webhook-signature"),
        signature(KEY, id, at, body.as_bytes())
    );
    (id.to_owned(), serde_json::from_str(&body).unwrap())
}

/// A webhook is sent what needs a person and what ended, in order, and nothing of before its first
/// start, nor another principal's, nor a held command. A refusal is tried again with the same id;
/// what happens while Salsa is down for a restart, or the receiver is, comes after.
#[tokio::test]
async fn a_principals_program_is_told_in_order_and_once_it_took_it_never_again() {
    let dir = tempfile::tempdir().unwrap();
    let (db, events) = store(dir.path()).await;
    let status = Arc::new(AtomicU16::new(204));
    let (url, mut got) = receiver(status.clone()).await;
    let state = |run: &str, state: &str| json!({"run": run, "state": state, "target": "desk-1"});
    let far = || Instant::now() + Duration::from_secs(5);

    events.publish("dev", "run.state", state("ru-old", "done"));
    events.flush(far()).await;
    let hook = webhook(&url);
    let stop = CancellationToken::new();
    let task = hook.start(db.clone(), "https://salsa.example.com/", stop.clone());
    // Its first start is at the newest: wait for its cursor.
    let begun = async |db: &Db| {
        let id = hook.id.clone();
        db.run(move |s| s.webhook_cursor(&id)).await.unwrap()
    };
    while begun(&db).await.is_none() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    events.publish("dev", "run.state", state("ru-1", "running"));
    events.publish(
        "dev",
        "confirmation.pending",
        json!({"approval": "ap-1", "run": "ru-1", "command": "rm -r /srv"}),
    );
    let need = |need: &str, approval: Option<&str>| json!({"run": "ru-1", "target": "desk-1", "need": need, "approval": approval, "handle": null});
    events.publish("dev", "run.needs_person", need("confirm", Some("ap-1")));
    events.publish(
        "sp-00000000000000000000000b",
        "run.state",
        state("ru-theirs", "failed"),
    );
    let (_, first) = next(&mut got).await;
    assert_eq!(first["type"], "run.needs_person");
    assert_eq!(
        first["data"],
        json!({"run": "ru-1", "target": "desk-1", "need": "confirm", "approval": "ap-1",
            "handle": null, "url": "https://salsa.example.com/api/v1/runs/ru-1/events"})
    );

    // Refused, it is sent again, itself.
    status.store(500, Ordering::SeqCst);
    events.publish("dev", "run.needs_person", need("approver", Some("ap-2")));
    let refused = next(&mut got).await;
    assert_eq!(
        refused.1["data"]["url"],
        "https://salsa.example.com/app/confirmations/ap-2"
    );
    status.store(200, Ordering::SeqCst);
    assert_eq!(next(&mut got).await, refused);

    // Stopped, and something ended meanwhile, over a restart of the events' node too.
    events.publish("dev", "run.state", state("ru-1", "done"));
    let (_, done) = next(&mut got).await;
    assert_eq!(
        (&done["type"], &done["data"]["state"]),
        (&json!("run.state"), &json!("done"))
    );
    assert_eq!(done["data"]["unfinished"], false);
    // Its receipt is kept: a stop before that sends it again.
    let last = db.run(|s| s.embed_events_last()).await.unwrap();
    while begun(&db).await < last {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    stop.cancel();
    task.await.unwrap();
    events.publish("dev", "run.state", state("ru-2", "killed"));
    events.flush(far()).await;
    drop((events, db));
    let (db, events) = store(dir.path()).await;
    events.publish("dev", "run.state", state("ru-3", "failed"));
    let stop = CancellationToken::new();
    let task = hook.start(db, "https://salsa.example.com", stop.clone());
    for run in ["ru-2", "ru-3"] {
        assert_eq!(next(&mut got).await.1["data"]["run"], run);
    }
    // One that is done, its agent says, though its last change failed: `state` is as ever.
    let mut unfinished = state("ru-4", "done");
    unfinished["unfinished"] = json!(true);
    events.publish("dev", "run.state", unfinished);
    assert_eq!(
        next(&mut got).await.1["data"],
        json!({"run": "ru-4", "target": "desk-1", "state": "done", "unfinished": true,
            "url": "https://salsa.example.com/api/v1/runs/ru-4/events"})
    );
    stop.cancel();
    task.await.unwrap();
    assert!(got.try_recv().is_err(), "nothing twice");
}

/// More than are kept wait for a receiver that is away: it is told that some are gone, then
/// the rest.
#[tokio::test]
async fn a_receiver_away_too_long_is_told_it_missed_some() {
    let dir = tempfile::tempdir().unwrap();
    let (db, events) = store(dir.path()).await;
    let (url, mut got) = receiver(Arc::new(AtomicU16::new(200))).await;
    let hook = webhook(&url);
    let id = hook.id.clone();
    db.run(move |s| {
        let last = s.embed_events_last()?.unwrap();
        s.webhook_sent(&id, last)
    })
    .await
    .unwrap();
    let runs: Mutex<Vec<String>> = Mutex::default();
    for i in 0..KEEP + 1 {
        let run = format!("ru-{i}");
        events.publish(
            "dev",
            "run.state",
            json!({"run": run, "state": "done", "target": "t"}),
        );
        runs.lock().unwrap().push(run);
    }
    events.flush(Instant::now() + Duration::from_secs(20)).await;
    let stop = CancellationToken::new();
    let task = hook.start(db, "https://salsa.example.com", stop.clone());
    let (_, missed) = next(&mut got).await;
    assert_eq!(missed["type"], "events.missed");
    assert_eq!(
        missed["data"]["url"],
        "https://salsa.example.com/api/v1/runs"
    );
    assert_eq!(next(&mut got).await.1["data"]["run"], "ru-1");
    stop.cancel();
    task.await.unwrap();
}

/// A receiver away until what waited is given up hears of the gap once it answers, over a restart
/// of Salsa's in between, and then what is new.
#[tokio::test]
async fn a_receiver_back_after_the_last_try_is_told_of_the_gap() {
    let dir = tempfile::tempdir().unwrap();
    let (db, events) = store(dir.path()).await;
    let status = Arc::new(AtomicU16::new(500));
    let (url, mut got) = receiver(status.clone()).await;
    let hook = webhook(&url);
    let id = hook.id.clone();
    db.run(move |s| {
        let last = s.embed_events_last()?.unwrap();
        s.webhook_sent(&id, last)
    })
    .await
    .unwrap();
    let at = |ago: i64| rfc3339(now() - ago);
    let ended =
        |run: &str, at: String| json!({"run": run, "state": "done", "target": "t", "at": at});
    events.publish("dev", "run.state", ended("ru-1", at(GIVE_UP + 60)));
    events.publish("dev", "run.state", ended("ru-2", at(GIVE_UP + 30)));
    events.publish("dev", "run.state", ended("ru-3", at(60)));
    events.flush(Instant::now() + Duration::from_secs(5)).await;

    // The word of the gap is refused too, and Salsa stops.
    let stop = CancellationToken::new();
    let task = hook.start(db.clone(), "https://salsa.example.com", stop.clone());
    let (refused, missed) = next(&mut got).await;
    assert_eq!(missed["type"], "events.missed");
    assert!(refused.ends_with("-missed"), "{refused}");
    stop.cancel();
    task.await.unwrap();
    status.store(200, Ordering::SeqCst);
    while got.try_recv().is_ok() {}

    let stop = CancellationToken::new();
    let task = webhook(&url).start(db, "https://salsa.example.com", stop.clone());
    assert_eq!(next(&mut got).await.0, refused);
    assert_eq!(next(&mut got).await.1["data"]["run"], "ru-3");
    stop.cancel();
    task.await.unwrap();
}

/// A webhook whose principal is removed sends nothing, not even what waited; one added under the
/// name again is told of its own runs, and not of the last one's.
#[tokio::test]
async fn a_removed_principals_webhook_sends_nothing() {
    use salsa_control::oauth::client::ClientKey;
    let dir = tempfile::tempdir().unwrap();
    let (db, events) = store(dir.path()).await;
    let (url, mut got) = receiver(Arc::new(AtomicU16::new(200))).await;
    let add = async |at: i64| {
        let key = ClientKey::from_pkcs8(&ClientKey::generate_pkcs8()).unwrap();
        db.run(move |s| Ok(s.add_principal("portal", key.jwk(), &[], at).unwrap()))
            .await
            .unwrap()
    };
    let hook = webhook_of("portal", &url);
    let id = hook.id.clone();
    let old = add(1).await;
    db.run(move |s| {
        let last = s.embed_events_last()?.unwrap();
        s.webhook_sent(&id, last)
    })
    .await
    .unwrap();
    let ended = |run: &str| json!({"run": run, "state": "done", "target": "t"});
    events.publish(&old, "run.state", ended("ru-old"));
    events.flush(Instant::now() + Duration::from_secs(5)).await;
    assert!(db.run(|s| s.remove_principal("portal")).await.unwrap());

    let stop = CancellationToken::new();
    let task = hook.start(db.clone(), "https://salsa.example.com", stop.clone());
    while !hook.unnamed.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let new = add(2).await;
    events.publish(&new, "run.state", ended("ru-new"));
    assert_eq!(next(&mut got).await.1["data"]["run"], "ru-new");
    stop.cancel();
    task.await.unwrap();
}

/// The server's disk is told to a webhook with `server`, with where an admin reads the rest, and
/// to no other: that one gets the next event of its own.
#[tokio::test]
async fn the_server_s_disk_is_told_to_the_webhook_that_asks() {
    for server in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (db, events) = store(dir.path()).await;
        let (url, mut got) = receiver(Arc::new(AtomicU16::new(204))).await;
        let hook = webhook_with("dev", &url, server);
        let stop = CancellationToken::new();
        let task = hook.start(db.clone(), "https://salsa.example.com/", stop.clone());
        while {
            let id = hook.id.clone();
            db.run(move |s| s.webhook_cursor(&id))
                .await
                .unwrap()
                .is_none()
        } {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        events.publish(
            "dev",
            "server.disk",
            json!({"node": "n1", "free_bytes": 60, "total_bytes": 500, "full_in_hours": 9}),
        );
        events.publish(
            "dev",
            "run.state",
            json!({"run": "ru-1", "state": "done", "target": "desk-1"}),
        );
        let (_, first) = next(&mut got).await;
        if server {
            assert_eq!(first["type"], "server.disk");
            assert_eq!(
                first["data"],
                json!({"node": "n1", "free_bytes": 60, "total_bytes": 500, "full_in_hours": 9,
                    "url": "https://salsa.example.com/app/admin/operations"})
            );
        } else {
            assert_eq!(first["type"], "run.state");
        }
        stop.cancel();
        task.await.unwrap();
    }
}
