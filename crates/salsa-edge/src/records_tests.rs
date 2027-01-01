// The required tests of a recording's records, included in the router tests
// (`http.rs`), whose states and helpers they share. The records are the contract's
// `recording_records` (`GET /api/v1/recordings/{id}/records`), which the old page's
// `/api/recordings/{id}/records` was.

use std::time::Duration;

use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use salsa_rec::{Record, kind};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::*;
use crate::records::{self, Index, Loc, Plan, Start};

type Rec = (u64, u8, Vec<u8>);

/// The answer to a GET: its status, its content type, and its body, or the error it ended with.
async fn fetch(
    app: &Router,
    uri: &str,
    headers: &[(String, String)],
) -> (StatusCode, String, Result<Vec<u8>, String>) {
    let mut request = Request::builder().method("GET").uri(uri);
    for (k, v) in headers {
        request = request.header(k, v);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .map(|v| v.to_str().unwrap().to_owned())
        .unwrap_or_default();
    let body = match response.into_body().collect().await {
        Ok(b) => Ok(b.to_bytes().to_vec()),
        Err(e) => Err(e.to_string()),
    };
    (status, content_type, body)
}

/// A records body: its summary, its records, and whether the end marker ended it (with nothing
/// after).
fn parse(body: &[u8]) -> (Value, Vec<Rec>, bool) {
    let n = u32::from_be_bytes(body[..4].try_into().unwrap()) as usize;
    assert!((2..=records::MAX_SUMMARY).contains(&n));
    let summary: Value = serde_json::from_slice(&body[4..4 + n]).unwrap();
    let (mut pos, mut out) = (4 + n, Vec::new());
    while pos < body.len() {
        let t = u64::from_be_bytes(body[pos..pos + 8].try_into().unwrap());
        let k = body[pos + 8];
        let len = u32::from_be_bytes(body[pos + 9..pos + 13].try_into().unwrap()) as usize;
        pos += 13;
        if (t, k, len) == (0, 0, 0) {
            assert_eq!(pos, body.len(), "bytes after the end marker");
            return (summary, out, true);
        }
        out.push((t, k, body[pos..pos + len].to_vec()));
        pos += len;
    }
    (summary, out, false)
}

fn summary_keys(summary: &Value) -> Vec<String> {
    summary.as_object().unwrap().keys().cloned().collect()
}

/// A recording's header and data key.
struct Made {
    header: salsa_rec::Header,
    key: salsa_ipc::Secret,
}

/// A desktop recording of `id` owned by `principal`, sealed under a data key from the state's
/// keys service: one segment for each list, the last flagged `last` when `complete`.
async fn desktop(
    state: &AppState,
    id: &str,
    principal: &str,
    segments: &[Vec<Rec>],
    complete: bool,
) -> Made {
    let (key, kek, wrapped) = state.keys.new_recording_key(id).await.unwrap();
    let header = salsa_rec::Header {
        recording: id.into(),
        kind: salsa_rec::DESKTOP_KIND.into(),
        target: "dev-vnc".into(),
        ssh_user: String::new(),
        principal: principal.into(),
        user: None,
        started_at: "2026-11-15T12:00:00Z".into(),
        cols: 0,
        rows: 0,
        mode: "best_effort".into(),
        input: false,
        freeze_after_s: 30,
        key: salsa_rec::HeaderKey {
            alg: "A256GCM".into(),
            kek,
            wrapped: salsa_rec::encode_wrapped(&wrapped),
        },
    };
    let made = Made { header, key };
    let spool = crate::recording::spool_dir(&state.config.state_dir);
    std::fs::write(
        spool.join(format!("{id}.rec")),
        seal(&made, segments, complete),
    )
    .unwrap();
    made
}

/// The recording's bytes: the header, then the segments sealed under its key.
fn seal(made: &Made, segments: &[Vec<Rec>], complete: bool) -> Vec<u8> {
    let mut file = made.header.to_bytes();
    let key = salsa_rec::DataKey::from_bytes(made.key.expose()).unwrap();
    let mut sealer = salsa_rec::Sealer::new(&key, salsa_rec::sha256(&file));
    for (i, recs) in segments.iter().enumerate() {
        let mut plain = Vec::new();
        for (t, k, p) in recs {
            salsa_rec::encode_record(&mut plain, *t, *k, p);
        }
        let meta = salsa_rec::SegmentMeta {
            t_first_us: recs.iter().map(|r| r.0).min().unwrap(),
            t_last_us: recs.iter().map(|r| r.0).max().unwrap(),
            records: recs.len() as u32,
            last: complete && i == segments.len() - 1,
        };
        sealer.seal(&plain, meta, &mut file);
    }
    file
}

fn event(t: u64, v: Value) -> Rec {
    (t, kind::EVENT, serde_json::to_vec(&v).unwrap())
}

/// Display messages by their first byte: an `Epoch`, a `FrameBegin`, a rect, a `FrameEnd`.
fn epoch(t: u64) -> Rec {
    (t, kind::DISPLAY, vec![1, 1, 1, 1])
}
fn begin(t: u64) -> Rec {
    (t, kind::DISPLAY, vec![5, 1, 1, 7])
}
fn rect(t: u64) -> Rec {
    (t, kind::DISPLAY, vec![8, 0xAB, 0xCD])
}
fn end(t: u64) -> Rec {
    (t, kind::DISPLAY, vec![6, 1, 1, 7])
}
fn cursor(t: u64, n: u8) -> Rec {
    (t, kind::CURSOR, vec![1, 1, 1, n])
}
fn pointer(t: u64, x: u8) -> Rec {
    (t, kind::POINTER, vec![2, 1, 1, x, 2, 1, 9])
}

/// A short desktop session: opened, an Epoch and two frames, the cursor, the pointer, a sound
/// frame, and its end.
fn short_session() -> Vec<Vec<Rec>> {
    vec![
        vec![
            event(0, json!({"event": "opened"})),
            epoch(157_000),
            cursor(157_100, 1),
            begin(157_200),
            rect(157_300),
            end(157_400),
        ],
        vec![
            pointer(900_000, 100),
            (950_000, kind::AUDIO, vec![1, 1, 1, 1, 2, 2, 0xFC, 0xFF]),
            begin(1_000_000),
            rect(1_000_100),
            end(1_000_200),
            event(2_345_678, json!({"event": "end", "reason": "closed"})),
        ],
    ]
}

/// The `recording.played` entries for `id`, as (actor, detail), once `n` of them are written.
async fn played(state: &AppState, id: &str, n: usize) -> Vec<(String, Value)> {
    let mut got = Vec::new();
    for _ in 0..100 {
        state.audit.written().await;
        let id = id.to_owned();
        got = state
            .db
            .run(|s| s.audit_entries(0))
            .await
            .unwrap()
            .into_iter()
            .filter(|e| e.action == "recording.played" && e.subject == id)
            .map(|e| (e.actor, e.detail))
            .collect();
        if got.len() >= n {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    got
}

/// A recording whose file is there and can't be read isn't "no such recording": one who may play
/// every recording is told it can't be read (and the log says why), and anyone else is refused
/// as for one that isn't theirs.
#[tokio::test]
async fn a_recording_that_cant_be_read_is_not_said_to_be_missing() {
    let (state, _root) = login_state().await;
    let oidc = salsa_control::sessions::Method::Oidc;
    let (alice, _) = session_for(&state, "alice", oidc, 0).await;
    let (carol, _) = session_for(&state, "carol", oidc, 0).await;
    state
        .db
        .run(|s| s.grant("carol@example.test", "auditor", salsa_control::store::now()))
        .await
        .unwrap();
    // A directory where the file would be: it opens, and no read of it succeeds.
    let id = rec_id(0xd1);
    let spool = crate::recording::spool_dir(&state.config.state_dir);
    std::fs::create_dir_all(spool.join(format!("{id}.rec"))).unwrap();
    let app = router(state.clone());
    let as_user = |token: &str| {
        vec![
            ("host".to_owned(), "localhost:8444".to_owned()),
            ("cookie".to_owned(), format!("__Host-salsa_session={token}")),
            ("sec-fetch-site".to_owned(), "same-origin".to_owned()),
        ]
    };
    let uri = format!("/api/v1/recordings/{id}/records");
    let (status, _, body) = fetch(&app, &uri, &as_user(&carol)).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let body = String::from_utf8(body.unwrap()).unwrap();
    assert!(problem(&body, "internal"), "{body}");
    assert!(body.contains("the recording can't be read"), "{body}");
    let (status, _, body) = fetch(&app, &uri, &as_user(&alice)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(problem(&String::from_utf8(body.unwrap()).unwrap(), "forbidden"));
}

#[tokio::test]
async fn records_follow_the_casts_access_rules() {
    let (state, _root) = login_state().await;
    let oidc = salsa_control::sessions::Method::Oidc;
    let (alice, alice_id) = session_for(&state, "alice", oidc, 0).await;
    let (bob, bob_id) = session_for(&state, "bob", oidc, 0).await;
    let (carol, _) = session_for(&state, "carol", oidc, 0).await;
    state
        .db
        .run(|s| s.grant("carol@example.test", "auditor", salsa_control::store::now()))
        .await
        .unwrap();
    let (a, b, unknown) = (rec_id(0xa), rec_id(0xb), rec_id(0));
    desktop(&state, &a, &alice_id, &short_session(), true).await;
    // A terminal recording plays here too.
    recording(&state, &b, &bob_id, "2026-11-06T12:00:01Z").await;
    let app = router(state.clone());
    let as_user = |token: &str| {
        vec![
            ("host".to_owned(), "localhost:8444".to_owned()),
            ("cookie".to_owned(), format!("__Host-salsa_session={token}")),
            ("sec-fetch-site".to_owned(), "same-origin".to_owned()),
        ]
    };
    let uri = |id: &str| format!("/api/v1/recordings/{id}/records");

    // An owner: their own only; 403 for another's, an unknown id and a bad one.
    let (status, ct, body) = fetch(&app, &uri(&a), &as_user(&alice)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ct, records::CONTENT);
    assert!(parse(&body.unwrap()).2);
    for id in [b.as_str(), unknown.as_str(), "abc"] {
        let (status, _, body) = fetch(&app, &uri(id), &as_user(&alice)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{id}");
        assert!(problem(&String::from_utf8(body.unwrap()).unwrap(), "forbidden"));
    }
    let (status, _, _) = fetch(&app, &uri(&a), &as_user(&bob)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, body) = fetch(&app, &uri(&b), &as_user(&bob)).await;
    assert_eq!(status, StatusCode::OK);
    let (summary, recs, ended) = parse(&body.unwrap());
    assert_eq!(summary["kind"], "terminal");
    assert!(ended);
    assert_eq!(recs.len(), 2);
    // The query's check comes before access; a good query, then access.
    let (status, _, _) = fetch(&app, &format!("{}?from_ms=x", uri(&a)), &as_user(&bob)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, _) = fetch(&app, &format!("{}?from_ms=0", uri(&a)), &as_user(&bob)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // An auditor: every one, and 404 for what isn't there.
    for id in [&a, &b] {
        let (status, _, _) = fetch(&app, &uri(id), &as_user(&carol)).await;
        assert_eq!(status, StatusCode::OK, "{id}");
    }
    for id in [unknown.as_str(), "abc"] {
        let (status, _, body) = fetch(&app, &uri(id), &as_user(&carol)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{id}");
        assert!(problem(&String::from_utf8(body.unwrap()).unwrap(), "not_found"));
    }
    // No session: 401. Another site: refused.
    let no_session = vec![
        ("host".to_owned(), "localhost:8444".to_owned()),
        ("sec-fetch-site".to_owned(), "same-origin".to_owned()),
    ];
    let (status, _, _) = fetch(&app, &uri(&a), &no_session).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let mut cross = as_user(&alice);
    cross[2].1 = "cross-site".into();
    let (status, _, _) = fetch(&app, &uri(&a), &cross).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // --dev: every recording, and 404 for an unknown one.
    let root = web_root();
    let dev = dev_state(root.path()).await;
    desktop(&dev, &a, "dev", &short_session(), true).await;
    desktop(&dev, &b, &bob_id, &short_session(), true).await;
    let app = router(dev);
    for id in [&a, &b] {
        let (status, _, _) = fetch(&app, &uri(id), &[]).await;
        assert_eq!(status, StatusCode::OK, "{id}");
    }
    let (status, _, _) = fetch(&app, &uri(&unknown), &[]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn records_send_the_summary_every_record_and_the_end() {
    let root = web_root();
    let dev = dev_state(root.path()).await;
    let a = rec_id(0xa);
    let session = short_session();
    desktop(&dev, &a, "dev", &session, true).await;
    let app = router(dev.clone());
    let (status, ct, body) = fetch(&app, &format!("/api/v1/recordings/{a}/records"), &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ct, "application/vnd.salsa.records");
    let body = body.unwrap();
    let (summary, recs, ended) = parse(&body);
    assert_eq!(
        summary_keys(&summary),
        [
            "format", "recording", "kind", "target", "principal", "started_at", "duration_ms",
            "state", "from_ms", "start_ms", "epochs_ms", "timeline", "truncated"
        ]
    );
    assert_eq!(
        summary,
        json!({
            "format": 1, "recording": a, "kind": "desktop", "target": "dev-vnc",
            "principal": "dev", "started_at": "2026-11-15T12:00:00Z", "duration_ms": 2345,
            "state": "complete", "from_ms": 0, "start_ms": 0, "epochs_ms": [157],
            "timeline": [], "truncated": false,
        })
    );
    // Every record, as stored, then the end marker and nothing after it.
    assert_eq!(recs, session.concat());
    assert!(ended);
    assert!(body.ends_with(&[0; 13]));
    // One recording.played entry, with format records.
    assert_eq!(
        played(&dev, &a, 1).await,
        [("dev".to_owned(), json!({"format": "records"}))]
    );

    // A live session's recording: `live`, and only its whole segments.
    let live = rec_id(0x1e);
    desktop(&dev, &live, "dev", &session[..1], false).await;
    let path = crate::recording::spool_dir(&dev.config.state_dir).join(format!("{live}.rec"));
    let mut torn = std::fs::read(&path).unwrap();
    torn.extend_from_slice(&[0, 0, 1, 0, 9, 9]);
    std::fs::write(&path, &torn).unwrap();
    dev.sessions
        .lock()
        .unwrap()
        .insert(live.clone(), crate::hub::Hub::stand_in("dev"));
    let (status, _, body) = fetch(&app, &format!("/api/v1/recordings/{live}/records"), &[]).await;
    assert_eq!(status, StatusCode::OK);
    let (summary, recs, ended) = parse(&body.unwrap());
    assert_eq!(summary["state"], "live");
    assert_eq!(summary["duration_ms"], 157);
    assert_eq!(recs, session[0]);
    assert!(ended);
}

/// The index's start for a stream from `from_ms`, over `records`.
fn start_of(records: &[Rec], from_ms: Option<u64>) -> (Option<Start>, u64) {
    let mut index = Index::default();
    for (t, k, p) in records {
        index.push(&Record {
            t_us: *t,
            kind: *k,
            payload: p,
        });
    }
    (index.start(from_ms), index.start_ms(from_ms))
}

/// Record `rec` of a single segment.
fn at(rec: u32) -> Loc {
    Loc { seg: 0, rec }
}

#[tokio::test]
async fn records_from_a_time_start_at_the_epoch_of_its_last_frame() {
    // Two epochs: frames at 1.0 s and 2.0 s in the first, at 5.0 s in the second (its Epoch at
    // 4.0 s, a gap before its first FrameEnd); then a lost stretch from 7.0 s, whose FrameEnd at
    // 7.5 s doesn't count, until the Epoch at 9.0 s and its frame at 9.5 s.
    let recs: Vec<Rec> = vec![
        event(0, json!({"event": "opened"})),          // 0
        cursor(100_000, 1),                            // 1
        epoch(500_000),                                // 2
        pointer(600_000, 10),                          // 3
        begin(1_000_000),                              // 4
        end(1_000_100),                                // 5
        cursor(1_500_000, 2),                          // 6
        begin(2_000_000),                              // 7
        end(2_000_100),                                // 8
        pointer(3_000_000, 20),                        // 9
        pointer(3_500_000, 30),                        // 10
        epoch(4_000_000),                              // 11
        begin(5_000_000),                              // 12
        end(5_000_100),                                // 13
        (7_000_000, kind::LOST, br#"{"records":3,"bytes":99}"#.to_vec()), // 14
        begin(7_400_000),                              // 15
        end(7_500_000),                                // 16
        epoch(9_000_000),                              // 17
        begin(9_500_000),                              // 18
        end(9_500_100),                                // 19
    ];
    let first = Start {
        at: at(2),
        t_us: 500_000,
        cursor: Some(at(1)),
        pointer: None,
        blanked: Vec::new(),
        marked: Vec::new(),
    };
    let second = Start {
        at: at(11),
        t_us: 4_000_000,
        cursor: Some(at(6)),
        pointer: Some(at(10)),
        blanked: Vec::new(),
        marked: Vec::new(),
    };
    // No from_ms, 0, or before the first frame: every record, from the first.
    for from in [None, Some(0), Some(999)] {
        assert_eq!(start_of(&recs, from), (None, 0), "{from:?}");
    }
    // `t_us` ≤ T × 1000: the FrameEnd at 1,000,100 µs counts from T = 1001.
    assert_eq!(start_of(&recs, Some(1000)), (None, 0));
    assert_eq!(start_of(&recs, Some(1001)), (Some(first.clone()), 500));
    assert_eq!(start_of(&recs, Some(3000)), (Some(first.clone()), 500));
    // In the gap between the second Epoch and its first FrameEnd, the first epoch's frame holds.
    assert_eq!(start_of(&recs, Some(4500)), (Some(first.clone()), 500));
    assert_eq!(start_of(&recs, Some(5001)), (Some(second.clone()), 4000));
    // The lost stretch's FrameEnd doesn't count.
    assert_eq!(start_of(&recs, Some(8000)), (Some(second.clone()), 4000));
    let third = Start {
        at: at(17),
        t_us: 9_000_000,
        cursor: Some(at(6)),
        pointer: Some(at(10)),
        blanked: Vec::new(),
        marked: Vec::new(),
    };
    assert_eq!(start_of(&recs, Some(9501)), (Some(third.clone()), 9000));
    assert_eq!(start_of(&recs, Some(1 << 40)), (Some(third.clone()), 9000));

    // Over HTTP: the context records (the cursor, then the pointer, with their own times), then
    // every record from S.
    let root = web_root();
    let dev = dev_state(root.path()).await;
    let a = rec_id(0xa);
    let mut segments: Vec<Vec<Rec>> = recs.chunks(4).map(<[Rec]>::to_vec).collect();
    segments.push(vec![event(9_600_000, json!({"event": "end", "reason": "closed"}))]);
    desktop(&dev, &a, "dev", &segments, true).await;
    let app = router(dev.clone());
    let every: Vec<Rec> = segments.concat();
    for (from, s, context) in [
        (5001, 11, vec![6, 10]),
        (1500, 2, vec![1]),
        (9600, 17, vec![6, 10]),
    ] {
        let uri = format!("/api/v1/recordings/{a}/records?from_ms={from}");
        let (status, _, body) = fetch(&app, &uri, &[]).await;
        assert_eq!(status, StatusCode::OK);
        let (summary, got, ended) = parse(&body.unwrap());
        assert!(ended);
        assert_eq!(summary["from_ms"], from);
        assert_eq!(summary["start_ms"], every[s].0 / 1000);
        let mut want: Vec<Rec> = context.iter().map(|&i| every[i].clone()).collect();
        want.extend_from_slice(&every[s..]);
        assert_eq!(got, want, "from {from}");
    }
    // Before the first frame: every record.
    let (_, _, body) = fetch(&app, &format!("/api/v1/recordings/{a}/records?from_ms=999"), &[]).await;
    let (summary, got, _) = parse(&body.unwrap());
    assert_eq!((summary["start_ms"].as_u64(), got), (Some(0), every.clone()));
    // A recording without a frame: every record.
    let b = rec_id(0xb);
    let frameless = vec![vec![
        event(0, json!({"event": "opened"})),
        epoch(10_000),
        event(20_000, json!({"event": "end", "reason": "closed"})),
    ]];
    desktop(&dev, &b, "dev", &frameless, true).await;
    let (_, _, body) = fetch(&app, &format!("/api/v1/recordings/{b}/records?from_ms=50"), &[]).await;
    let (_, got, _) = parse(&body.unwrap());
    assert_eq!(got, frameless.concat());
}

fn secret(t: u64, name: &str, x: u16) -> Rec {
    event(
        t,
        json!({"event": name, "call": 3, "secret_ref": "otp",
            "region": {"x": x, "y": 300, "width": 240, "height": 32}}),
    )
}

/// A stream from a time also takes, as context records
/// in their order, the `secret_typed` event of each field still blanked at its Epoch: not one
/// whose `secret_field_gone` came before it, nor one typed after it (the stream has that one).
#[tokio::test]
async fn records_from_a_time_carry_the_fields_still_blanked() {
    let recs: Vec<Rec> = vec![
        epoch(100_000),                                       // 0
        begin(200_000),                                       // 1
        end(200_100),                                         // 2
        secret(300_000, "secret_typed", 400),                 // 3
        cursor(350_000, 1),                                   // 4
        secret(400_000, "secret_typed", 10),                  // 5
        secret(500_000, "secret_field_gone", 10),             // 6
        epoch(1_000_000),                                     // 7
        begin(1_100_000),                                     // 8
        end(1_100_100),                                       // 9
        secret(1_200_000, "secret_typed", 900),               // 10
        secret(1_300_000, "secret_field_gone", 400),          // 11
        epoch(2_000_000),                                     // 12
        begin(2_100_000),                                     // 13
        end(2_100_100),                                       // 14
    ];
    let root = web_root();
    let dev = dev_state(root.path()).await;
    let a = rec_id(0xa);
    let segments: Vec<Vec<Rec>> = recs.chunks(4).map(<[Rec]>::to_vec).collect();
    desktop(&dev, &a, "dev", &segments, true).await;
    let app = router(dev.clone());
    for (from, s, context) in [
        // At the second Epoch: the cursor, and the field typed at 400 (the one at 10 ended).
        (1500, 7, vec![3, 4]),
        // At the third: the field at 900 only.
        (2500, 12, vec![4, 10]),
    ] {
        let uri = format!("/api/v1/recordings/{a}/records?from_ms={from}");
        let (status, _, body) = fetch(&app, &uri, &[]).await;
        assert_eq!(status, StatusCode::OK);
        let (_, got, ended) = parse(&body.unwrap());
        assert!(ended);
        let mut want: Vec<Rec> = context.iter().map(|&i| recs[i].clone()).collect();
        want.extend_from_slice(&recs[s..]);
        assert_eq!(got, want, "from {from}");
    }
}

/// A stream from a time carries what the last screen
/// before it greyed (its `secret_blanks`), with the fields typed since; not one that greyed
/// nothing, nor the fields typed before a screen.
#[tokio::test]
async fn records_from_a_time_carry_what_the_last_screen_greyed() {
    let screen = |t: u64, fields: Value| {
        event(
            t,
            json!({"event": "secret_blanks", "fields": fields, "inks": []}),
        )
    };
    let region = json!({"x": 400, "y": 287, "width": 240, "height": 32});
    let recs: Vec<Rec> = vec![
        epoch(100_000),                          // 0
        end(200_100),                            // 1
        secret(300_000, "secret_typed", 400),    // 2
        screen(400_000, json!([region])),        // 3
        secret(500_000, "secret_typed", 10),     // 4
        epoch(1_000_000),                        // 5
        end(1_100_100),                          // 6
        screen(1_200_000, json!([])),            // 7
        epoch(2_000_000),                        // 8
        end(2_100_100),                          // 9
    ];
    let root = web_root();
    let dev = dev_state(root.path()).await;
    let a = rec_id(0xa);
    let segments: Vec<Vec<Rec>> = recs.chunks(4).map(<[Rec]>::to_vec).collect();
    desktop(&dev, &a, "dev", &segments, true).await;
    let app = router(dev.clone());
    for (from, s, context) in [(1500, 5, vec![3, 4]), (2500, 8, vec![])] {
        let uri = format!("/api/v1/recordings/{a}/records?from_ms={from}");
        let (status, _, body) = fetch(&app, &uri, &[]).await;
        assert_eq!(status, StatusCode::OK);
        let (_, got, ended) = parse(&body.unwrap());
        assert!(ended);
        let mut want: Vec<Rec> = context.iter().map(|&i| recs[i].clone()).collect();
        want.extend_from_slice(&recs[s..]);
        assert_eq!(got, want, "from {from}");
    }
}

fn call(t: u64, n: u64, tool: &str) -> Rec {
    let v = json!({"call": n, "api": "mcp", "method": "POST", "path": "/mcp", "tool": tool,
        "rpc_id": n, "run_id": null, "traceparent": null, "bytes": 10});
    (t, kind::CALL, serde_json::to_vec(&v).unwrap())
}

fn reply(t: u64, n: u64, status: u16) -> Rec {
    let v = json!({"call": n, "status": status, "content_type": "application/json", "bytes": 5,
        "complete": true});
    (t, kind::REPLY, serde_json::to_vec(&v).unwrap())
}

#[tokio::test]
async fn records_summary_lists_epochs_calls_and_marks() {
    let recs: Vec<Rec> = vec![
        event(0, json!({"event": "opened"})),
        call(1_000, 1, "session_open"),
        reply(2_500, 1, 200),
        epoch(3_000),
        end(3_100),
        call(40_000, 2, "observe"),
        reply(41_000, 2, 200),
        event(50_999, json!({"event": "input_frozen", "lag_ms": 10_500})),
        call(51_000, 3, "act"),
        reply(51_500, 3, 503),
        (60_000, kind::LOST, br#"{"records":2,"bytes":40}"#.to_vec()),
        event(61_000, json!({"event": "input_resumed", "lag_ms": 0})),
        epoch(62_000),
        event(63_000, json!({"event": "lease", "op": "take", "by": "alice", "state": "human"})),
        // A call whose reply never came.
        call(70_000, 4, "act"),
        event(80_000, json!({"event": "end", "reason": "closed"})),
    ];
    let root = web_root();
    let dev = dev_state(root.path()).await;
    let a = rec_id(0xa);
    desktop(&dev, &a, "dev", &[recs], true).await;
    let app = router(dev.clone());
    let (status, _, body) = fetch(&app, &format!("/api/v1/recordings/{a}/records"), &[]).await;
    assert_eq!(status, StatusCode::OK);
    let (summary, _, _) = parse(&body.unwrap());
    assert_eq!(summary["epochs_ms"], json!([3, 62]));
    assert_eq!(
        summary["timeline"],
        json!([
            {"t_ms": 1, "kind": "call", "call": 1, "tool": "session_open", "status": 200},
            {"t_ms": 40, "kind": "call", "call": 2, "tool": "observe", "status": 200},
            {"t_ms": 50, "kind": "mark", "text": "input paused: the recording was 10 s behind"},
            {"t_ms": 51, "kind": "call", "call": 3, "tool": "act", "status": 503},
            {"t_ms": 60, "kind": "mark", "text": "recording lost 2 records (40 bytes)"},
            {"t_ms": 61, "kind": "mark", "text": "input resumed"},
            {"t_ms": 63, "kind": "mark", "text": "lease: take by alice, now human"},
            {"t_ms": 70, "kind": "call", "call": 4, "tool": "act", "status": null},
        ])
    );
    assert_eq!(summary["truncated"], false);

    // A call record without what the timeline needs (an older build's) is skipped.
    let mut index = Index::default();
    for (t, k, p) in [
        (1, kind::CALL, br#"{"call":5}"#.to_vec()),
        reply(2, 5, 200),
        (3, kind::EVENT, br#"{"event":"input_resumed"}"#.to_vec()),
    ] {
        index.push(&Record {
            t_us: t,
            kind: k,
            payload: &p,
        });
    }
    assert_eq!(
        index.timeline,
        [json!({"t_ms": 0, "kind": "mark", "text": "input resumed"})]
    );

    // Truncated at 10,000 epochs, and at 10,000 rows.
    let mut index = Index::default();
    let e = epoch(0);
    for t in 0..10_001u64 {
        index.push(&Record {
            t_us: t * 1000,
            kind: kind::DISPLAY,
            payload: &e.2,
        });
    }
    assert_eq!(index.epochs_ms.len(), 10_000);
    assert!(index.truncated);
    let mut index = Index::default();
    for n in 1..=10_001u64 {
        let c = call(n * 1000, n, "observe");
        index.push(&Record {
            t_us: c.0,
            kind: c.1,
            payload: &c.2,
        });
    }
    assert!(!index.epochs_ms.is_empty() || index.timeline.len() == 10_000);
    assert_eq!(index.timeline.len(), 10_000);
    assert!(index.truncated);
    // The listed calls still take their replies.
    let r = reply(20_000_000, 3, 201);
    index.push(&Record {
        t_us: r.0,
        kind: r.1,
        payload: &r.2,
    });
    assert_eq!(index.timeline[2]["status"], 201);
}

#[tokio::test]
async fn records_of_an_invalid_recording_send_nothing() {
    let root = web_root();
    let dev = dev_state(root.path()).await;
    let a = rec_id(0xa);
    desktop(&dev, &a, "dev", &short_session(), true).await;
    let path = crate::recording::spool_dir(&dev.config.state_dir).join(format!("{a}.rec"));
    let mut data = std::fs::read(&path).unwrap();
    let header_len = 14 + u32::from_be_bytes(data[10..14].try_into().unwrap()) as usize;
    data[header_len + 4 + 61 + 2] ^= 1;
    std::fs::write(&path, &data).unwrap();
    let app = router(dev.clone());
    let (status, ct, body) = fetch(&app, &format!("/api/v1/recordings/{a}/records"), &[]).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(ct.starts_with("application/problem+json"), "{ct}");
    let body = String::from_utf8(body.unwrap()).unwrap();
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["code"], "recording_invalid");
    assert_eq!(v["detail"], "segment 0: the seal doesn't open");
    // No audit entry for it, while a good recording's 200 has one.
    let b = rec_id(0xb);
    desktop(&dev, &b, "dev", &short_session(), true).await;
    let (status, _, _) = fetch(&app, &format!("/api/v1/recordings/{b}/records"), &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(played(&dev, &b, 1).await.len(), 1);
    assert!(played(&dev, &a, 0).await.is_empty());

    // A recording its anchor contradicts: 409, nothing sent.
    let c = rec_id(0xc);
    desktop(&dev, &c, "dev", &short_session(), true).await;
    let mut anchorer = crate::anchor::Anchorer::new(
        dev.anchors.clone(),
        &dev.config.state_dir,
        dev.keys.clone(),
        dev.db.clone(),
    )
    .unwrap();
    anchorer.tick().await.expect("an anchor");
    desktop(&dev, &c, "dev", &short_session(), true).await;
    let (status, _, body) = fetch(&app, &format!("/api/v1/recordings/{c}/records"), &[]).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let v: Value = serde_json::from_slice(&body.unwrap()).unwrap();
    assert_eq!(v["code"], "recording_invalid");
    assert!(
        v["detail"].as_str().unwrap().contains("anchor"),
        "{v}"
    );
}

/// Pass 1 over `data`, written to a file of its own in `dir` as `name`.
fn indexed(dir: &std::path::Path, name: &str, data: &[u8], a: &str, made: &Made) -> std::sync::Arc<records::Indexed> {
    let path = dir.join(name);
    std::fs::write(&path, data).unwrap();
    let mut file = std::fs::File::open(&path).unwrap();
    let never = std::sync::atomic::AtomicBool::new(false);
    match records::pass1(&path, &mut file, a, Some(&made.key), &never) {
        Ok((indexed, _)) => indexed,
        Err(_) => panic!("pass 1 fails"),
    }
}

#[tokio::test]
async fn records_stop_when_a_segment_changes_after_it_was_verified() {
    let root = web_root();
    let dev = dev_state(root.path()).await;
    let a = rec_id(0xa);
    let session = short_session();
    let made = desktop(&dev, &a, "dev", &session, true).await;
    let good = seal(&made, &session, true);
    let scratch = tempfile::tempdir().unwrap();
    let plan = Plan {
        indexed: indexed(scratch.path(), "good", &good, &a, &made),
        start: None,
    };
    let key = salsa_rec::DataKey::from_bytes(made.key.expose()).unwrap();
    // Pass 2 blocks: it runs on a thread of its own, as the edge's blocking pool runs it.
    let run = |data: Vec<u8>, plan: &Plan| {
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        std::thread::scope(|s| {
            s.spawn(|| records::pass2(std::io::Cursor::new(data), &a, &key, plan, &tx));
        });
        drop(tx);
        let mut out = Vec::new();
        while let Ok(piece) = rx.try_recv() {
            out.push(piece.map(|b| b.to_vec()).map_err(|e| e.to_string()));
        }
        out
    };
    // Unchanged: both segments' records, then the end marker.
    let pieces = run(good.clone(), &plan);
    assert_eq!(pieces.len(), 3);
    assert_eq!(pieces[2], Ok(vec![0; 13]));

    // Rewritten under the same key after pass 1, segment 1 now different: segment 0's records
    // go, then the body ends with an error, and no end marker.
    let mut changed = session.clone();
    changed[1][0] = pointer(900_000, 101);
    let pieces = run(seal(&made, &changed, true), &plan);
    assert_eq!(pieces.len(), 2, "{pieces:?}");
    assert!(pieces[0].is_ok());
    assert_eq!(
        pieces[1].as_ref().unwrap_err(),
        "segment 1 isn't the one verified"
    );
    // Cut short: an error, and no end marker.
    let pieces = run(good[..good.len() - 30].to_vec(), &plan);
    assert_eq!(pieces.len(), 2, "{pieces:?}");
    assert_eq!(
        pieces[1].as_ref().unwrap_err(),
        "segment 1 isn't the one verified"
    );

    // A stream from segment 1's Epoch reads segment 0 only for its context record, and then
    // segment 1: a segment 0 that changed since stops it before anything goes.
    let late = Plan {
        indexed: plan.indexed.clone(),
        start: Some(Start {
            at: Loc { seg: 1, rec: 0 },
            t_us: 0,
            cursor: Some(Loc { seg: 0, rec: 0 }),
            pointer: None,
            blanked: Vec::new(),
            marked: Vec::new(),
        }),
    };
    let pieces = run(good.clone(), &late);
    assert_eq!(pieces.len(), 2, "{pieces:?}");
    let (_, got, _) = parse(&[&[0, 0, 0, 2][..], b"{}", &pieces[0].clone().unwrap(), &[0; 13]].concat());
    assert_eq!(got[0], session[0][0]);
    assert_eq!(&got[1..], &session[1][..]);
    let mut other = session.clone();
    other[0][0] = event(1, json!({"event": "opened", "x": 1}));
    let pieces = run(seal(&made, &other, true), &late);
    assert_eq!(pieces.len(), 1, "{pieces:?}");
    assert_eq!(
        pieces[0].as_ref().unwrap_err(),
        "segment 0 isn't the one verified"
    );
    // Without a context record there, segment 0 isn't read at all: a byte of it changed (segment
    // 1, which names its hash, as it was) stops nothing.
    let bare = Plan {
        indexed: plan.indexed.clone(),
        start: Some(Start {
            cursor: None,
            ..late.start.clone().unwrap()
        }),
    };
    let mut torn = good.clone();
    let offsets = &plan.indexed.index.offsets;
    torn[(offsets[0] + offsets[1]) as usize / 2] ^= 1;
    let pieces = run(torn, &bare);
    assert_eq!(pieces.len(), 2, "{pieces:?}");
    let (_, got, ended) = parse(&[&[0, 0, 0, 2][..], b"{}", &pieces[0].clone().unwrap(), &pieces[1].clone().unwrap()].concat());
    assert!(ended);
    assert_eq!(got, session[1]);

    // A client that goes away stops the read before its next segment: nothing is read.
    struct Counted(std::io::Cursor<Vec<u8>>, usize);
    impl std::io::Read for Counted {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(buf)?;
            self.1 += n;
            Ok(n)
        }
    }
    impl std::io::Seek for Counted {
        fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
            self.0.seek(to)
        }
    }
    for plan in [&plan, &late] {
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        drop(rx);
        let mut reader = Counted(std::io::Cursor::new(good.clone()), 0);
        std::thread::scope(|s| {
            s.spawn(|| records::pass2(&mut reader, &a, &key, plan, &tx));
        });
        assert_eq!(reader.1, 0, "nothing is read");
    }

    // Over HTTP, the body of a good recording ends with the marker.
    let app = router(dev.clone());
    let (status, _, body) = fetch(&app, &format!("/api/v1/recordings/{a}/records"), &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(parse(&body.unwrap()).2);
}

#[tokio::test]
async fn records_refuse_a_bad_from_ms() {
    let root = web_root();
    let dev = dev_state(root.path()).await;
    let a = rec_id(0xa);
    desktop(&dev, &a, "dev", &short_session(), true).await;
    let app = router(dev.clone());
    // A parameter the operation doesn't take is refused too (the old route ignored it).
    for bad in ["x", "-1", "9007199254740992", "", "1.5", "%201", "1e3", "1000&other=x"] {
        let (status, _, body) =
            fetch(&app, &format!("/api/v1/recordings/{a}/records?from_ms={bad}"), &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad:?}");
        assert!(
            problem(&String::from_utf8(body.unwrap()).unwrap(), "invalid_request"),
            "{bad:?}"
        );
    }
    for good in ["0", "9007199254740991", "1000"] {
        let (status, _, _) =
            fetch(&app, &format!("/api/v1/recordings/{a}/records?from_ms={good}"), &[]).await;
        assert_eq!(status, StatusCode::OK, "{good:?}");
    }
    // The bad ones weren't audited.
    assert_eq!(played(&dev, &a, 3).await.len(), 3);
}

/// A desktop recording's video (`recording_video`) follows the records' access rules,
/// is a desktop's only, is served by ranges, and each playback is audited: one from the first
/// byte, and a range that skips it too; a player's seeks within a playback aren't. The video is
/// laid in `video/` beforehand, as a first request leaves it, so no replay runs here.
#[tokio::test]
async fn video_follows_the_records_access_rules_and_each_playback_is_audited() {
    let (state, _root) = login_state().await;
    let oidc = salsa_control::sessions::Method::Oidc;
    let (alice, alice_id) = session_for(&state, "alice", oidc, 0).await;
    let (bob, bob_id) = session_for(&state, "bob", oidc, 0).await;
    let (carol, _) = session_for(&state, "carol", oidc, 0).await;
    state
        .db
        .run(|s| s.grant("carol@example.test", "auditor", salsa_control::store::now()))
        .await
        .unwrap();
    let (a, b, unknown) = (rec_id(0x73a), rec_id(0x73b), rec_id(0x730));
    desktop(&state, &a, &alice_id, &short_session(), true).await;
    recording(&state, &b, &bob_id, "2026-11-06T12:00:01Z").await;
    let video: Vec<u8> = (0..4096u32).map(|i| i as u8).collect();
    let dir = crate::video::prepare(&state.config.state_dir).unwrap();
    std::fs::write(dir.join(format!("{a}.mp4")), &video).unwrap();
    let app = router(state.clone());
    let as_user = |token: &str, range: Option<&str>| {
        let mut h = vec![
            ("host".to_owned(), "localhost:8444".to_owned()),
            ("cookie".to_owned(), format!("__Host-salsa_session={token}")),
            ("sec-fetch-site".to_owned(), "same-origin".to_owned()),
        ];
        if let Some(r) = range {
            h.push(("range".to_owned(), r.to_owned()));
        }
        h
    };
    let uri = |id: &str| format!("/api/v1/recordings/{id}/video");

    // Access is the records': another's, an unknown id and a bad one are 403 to an owner; an
    // auditor's unknown is 404. A terminal recording has no video.
    for id in [b.as_str(), unknown.as_str(), "abc"] {
        let (status, _, _) = fetch(&app, &uri(id), &as_user(&alice, None)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{id}");
    }
    let (status, _, _) = fetch(&app, &uri(&a), &as_user(&bob, None)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = fetch(&app, &uri(&unknown), &as_user(&carol, None)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, body) = fetch(&app, &uri(&b), &as_user(&bob, None)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(problem(&String::from_utf8(body.unwrap()).unwrap(), "invalid_request"));
    assert!(played(&state, &a, 0).await.is_empty());

    // The owner's playback from the first byte: the whole video, audited.
    let (status, ct, body) = fetch(&app, &uri(&a), &as_user(&alice, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ct, "video/mp4");
    assert_eq!(body.unwrap(), video);
    assert_eq!(played(&state, &a, 1).await.len(), 1);
    // Its seeks: ranges, 206, not audited again.
    let (status, _, body) = fetch(&app, &uri(&a), &as_user(&alice, Some("bytes=100-199"))).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(body.unwrap(), &video[100..200]);
    // A range past the end: 400, a problem.
    let (status, _, body) = fetch(&app, &uri(&a), &as_user(&alice, Some("bytes=5000-"))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(problem(&String::from_utf8(body.unwrap()).unwrap(), "invalid_request"));
    assert_eq!(played(&state, &a, 2).await.len(), 1);

    // An auditor who skips the first byte is audited all the same; then their seeks aren't.
    let (status, _, body) = fetch(&app, &uri(&a), &as_user(&carol, Some("bytes=1-"))).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(body.unwrap(), &video[1..]);
    assert_eq!(played(&state, &a, 2).await.len(), 2);
    let (status, _, _) = fetch(&app, &uri(&a), &as_user(&carol, Some("bytes=2000-"))).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    let got = played(&state, &a, 3).await;
    assert_eq!(got.len(), 2);
    assert!(got.iter().all(|(_, d)| d["format"] == "mp4"), "{got:?}");

    // A range long after the last is a playback of its own; one from the first byte always is.
    let now = std::time::Instant::now();
    let gap = crate::video::PLAYBACK_GAP;
    assert!(crate::video::playback("p", &a, false, now));
    assert!(!crate::video::playback("p", &a, false, now + gap / 2));
    assert!(crate::video::playback("p", &a, true, now + gap / 2));
    assert!(!crate::video::playback("p", &a, false, now + gap));
    assert!(crate::video::playback("p", &a, false, now + gap * 2));
}

/// A replay that fails is the server's failure, not the recording's: 500
/// `internal` with how it ended, never `recording_invalid` for a recording that verifies. It
/// leaves no video, and the next request tries again.
#[tokio::test]
async fn a_replay_that_fails_is_the_servers_failure_and_is_tried_again() {
    use std::os::unix::fs::PermissionsExt as _;
    let bin = tempfile::tempdir().unwrap();
    let program = bin.path().join("replay");
    let runs = bin.path().join("runs.log");
    std::fs::write(
        &program,
        format!("#!/bin/sh\necho \"$1\" >> {}\nexit 3\n", runs.display()),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (state, _root) = login_state_with(program).await;
    let (alice, alice_id) =
        session_for(&state, "alice", salsa_control::sessions::Method::Oidc, 0).await;
    let a = rec_id(0x73c);
    desktop(&state, &a, &alice_id, &short_session(), true).await;
    let app = router(state.clone());
    let headers = vec![
        ("host".to_owned(), "localhost:8444".to_owned()),
        ("cookie".to_owned(), format!("__Host-salsa_session={alice}")),
        ("sec-fetch-site".to_owned(), "same-origin".to_owned()),
    ];
    let uri = format!("/api/v1/recordings/{a}/video");
    for n in 1..=2 {
        let (status, _, body) = fetch(&app, &uri, &headers).await;
        let body = String::from_utf8(body.unwrap()).unwrap();
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
        assert!(
            body.contains("its video couldn't be made: salsa replay ended with code 3"),
            "{body}"
        );
        // The next request tries again, and the problem says so.
        let problem: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(problem["code"], "internal", "{body}");
        assert_eq!(problem["retryable"], true, "{body}");
        assert_eq!(
            std::fs::read_to_string(&runs).unwrap(),
            "replay\n".repeat(n),
            "the replay ran once per request"
        );
    }
    let left: Vec<_> = std::fs::read_dir(crate::video::video_dir(&state.config.state_dir))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "{left:?}");
    assert!(played(&state, &a, 0).await.is_empty());
}

/// The audit track recorded at the source: a recording with a whole one gets its video from it
/// at once, muxed as it is read, with no replay (the stand-in replay fails, and never runs);
/// served whole and by ranges.
#[tokio::test]
async fn a_recording_with_an_audit_track_is_its_video_with_no_replay() {
    use std::os::unix::fs::PermissionsExt as _;
    let bin = tempfile::tempdir().unwrap();
    let program = bin.path().join("replay");
    let runs = bin.path().join("runs.log");
    std::fs::write(
        &program,
        format!("#!/bin/sh\necho \"$1\" >> {}\nexit 3\n", runs.display()),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (state, _root) = login_state_with(program).await;
    let (alice, alice_id) =
        session_for(&state, "alice", salsa_control::sessions::Method::Oidc, 0).await;
    let a = rec_id(0x73d);
    let mut idr = vec![2, 1];
    for nal in [&[0x67, 0x42, 0x00, 0x0a, 0xf8][..], &[0x68, 0xce, 0x38, 0x80], &[0x65, 0x88, 0x84, 0x00]] {
        idr.extend_from_slice(&[0, 0, 0, 1]);
        idr.extend_from_slice(nal);
    }
    let mut segments = short_session();
    segments[0].extend([
        (600_000, kind::AUDIT, vec![1, 0, 16, 0, 16]),
        (600_000, kind::AUDIT, idr),
    ]);
    segments[1].insert(5, (1_100_000, kind::AUDIT, vec![2, 0, 0, 0, 1, 0x41, 0x9a, 0x20]));
    desktop(&state, &a, &alice_id, &segments, true).await;
    let app = router(state.clone());
    let headers = vec![
        ("host".to_owned(), "localhost:8444".to_owned()),
        ("cookie".to_owned(), format!("__Host-salsa_session={alice}")),
        ("sec-fetch-site".to_owned(), "same-origin".to_owned()),
    ];
    let uri = format!("/api/v1/recordings/{a}/video");
    let (status, ct, body) = fetch(&app, &uri, &headers).await;
    let body = body.unwrap();
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    assert_eq!(ct, "video/mp4");
    assert_eq!(&body[4..8], b"ftyp");
    let has = |name: &[u8]| body.windows(name.len()).filter(|w| w == &name).count();
    // The video's track and the sound's.
    assert_eq!((has(b"avcC"), has(b"dOps")), (1, 1));
    assert!(!runs.exists(), "no replay ran");
    let kept = crate::video::video_dir(&state.config.state_dir).join(format!("{a}.mp4"));
    assert_eq!(std::fs::read(&kept).unwrap(), body);
    let mut range = headers.clone();
    range.push(("range".to_owned(), "bytes=4-7".to_owned()));
    let (status, _, part) = fetch(&app, &uri, &range).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(part.unwrap(), b"ftyp");
}

/// An audit track that isn't whole (here, it stopped before the session did) is read no further
/// and not used: the video is replayed from the same recording, as one without a track is.
#[tokio::test]
async fn a_recording_whose_audit_track_stopped_is_replayed() {
    use std::os::unix::fs::PermissionsExt as _;
    let bin = tempfile::tempdir().unwrap();
    let program = bin.path().join("replay");
    let runs = bin.path().join("runs.log");
    let output = bin.path().join("out");
    std::fs::write(&output, replay_output(2345)).unwrap();
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\necho run >> {}\ncat {} >&3\n",
            runs.display(),
            output.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (state, _root) = login_state_with(program).await;
    let (alice, alice_id) =
        session_for(&state, "alice", salsa_control::sessions::Method::Oidc, 0).await;
    let a = rec_id(0x73e);
    let mut idr = vec![2, 1];
    for nal in [&[0x67, 0x42, 0x00, 0x0a, 0xf8][..], &[0x68, 0xce, 0x38, 0x80], &[0x65, 0x88, 0x84, 0x00]] {
        idr.extend_from_slice(&[0, 0, 0, 1]);
        idr.extend_from_slice(nal);
    }
    let mut segments = short_session();
    segments[0].extend([
        (600_000, kind::AUDIT, vec![1, 0, 16, 0, 16]),
        (600_000, kind::AUDIT, idr),
    ]);
    segments[1].insert(5, (1_100_000, kind::AUDIT, vec![4]));
    desktop(&state, &a, &alice_id, &segments, true).await;
    let app = router(state.clone());
    let headers = vec![
        ("host".to_owned(), "localhost:8444".to_owned()),
        ("cookie".to_owned(), format!("__Host-salsa_session={alice}")),
        ("sec-fetch-site".to_owned(), "same-origin".to_owned()),
    ];
    let (status, ct, body) = fetch(&app, &format!("/api/v1/recordings/{a}/video"), &headers).await;
    let body = body.unwrap();
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    assert_eq!(ct, "video/mp4");
    assert_eq!(&body[4..8], b"ftyp");
    assert_eq!(
        std::fs::read_to_string(&runs).unwrap(),
        "run\n",
        "the replay made it"
    );
}

/// One stand-in replay's output: the video's size, a key frame at 0 (an SPS, a PPS and an IDR
/// slice) and the end at `end_ms`, which tells the videos two runs make apart.
fn replay_output(end_ms: u64) -> Vec<u8> {
    use salsa_rec::mp4::out;
    let mut bytes = Vec::new();
    let mut record = |t_us: u64, kind: u8, payload: &[u8]| {
        bytes.extend_from_slice(&t_us.to_be_bytes());
        bytes.push(kind);
        bytes.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        bytes.extend_from_slice(payload);
    };
    record(0, out::SIZE, &[0, 16, 0, 16]);
    let mut key = vec![1];
    for nal in [&[0x67, 0x42, 0x00, 0x0a, 0xf8][..], &[0x68, 0xce, 0x38, 0x80], &[0x65, 0x88, 0x84, 0x00]] {
        key.extend_from_slice(&[0, 0, 0, 1]);
        key.extend_from_slice(nal);
    }
    record(0, out::VIDEO, &key);
    record(end_ms * 1000, out::END, &[]);
    bytes
}

/// A live recording's video is made of what is recorded so far, and the
/// requests that name one playback are answered from the video made at its first, so a player's
/// ranges come from one file; another playback, another person's of the same name, or a request
/// that names none is made again. Once the recording has ended, it has one video, and a playback
/// that began while it was live goes on with its own. A playback's name is checked.
#[tokio::test]
async fn a_live_recordings_playback_is_served_from_one_video() {
    use std::os::unix::fs::PermissionsExt as _;
    let bin = tempfile::tempdir().unwrap();
    let program = bin.path().join("replay");
    let runs = bin.path().join("runs.log");
    for n in 1..=8u64 {
        std::fs::write(bin.path().join(format!("out-{n}")), replay_output(1000 + n * 100)).unwrap();
    }
    // Each run sends the output named by its count, and doesn't read the records.
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\necho run >> {runs}\nn=$(wc -l < {runs})\ncat {dir}/out-$n >&3\n",
            runs = runs.display(),
            dir = bin.path().display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let ran = || std::fs::read_to_string(&runs).map_or(0, |r| r.lines().count());
    let (state, _root) = login_state_with(program).await;
    let oidc = salsa_control::sessions::Method::Oidc;
    let (alice, alice_id) = session_for(&state, "alice", oidc, 0).await;
    let (carol, _) = session_for(&state, "carol", oidc, 0).await;
    state
        .db
        .run(|s| s.grant("carol@example.test", "auditor", salsa_control::store::now()))
        .await
        .unwrap();
    let a = rec_id(0x73d);
    desktop(&state, &a, &alice_id, &short_session(), false).await;
    state
        .sessions
        .lock()
        .unwrap()
        .insert(a.clone(), crate::hub::Hub::stand_in(&alice_id));
    let app = router(state.clone());
    let get = |token: &str, query: &str, range: Option<&str>| {
        let mut h = vec![
            ("host".to_owned(), "localhost:8444".to_owned()),
            ("cookie".to_owned(), format!("__Host-salsa_session={token}")),
            ("sec-fetch-site".to_owned(), "same-origin".to_owned()),
        ];
        if let Some(r) = range {
            h.push(("range".to_owned(), r.to_owned()));
        }
        let (app, uri) = (app.clone(), format!("/api/v1/recordings/{a}/video{query}"));
        async move {
            let (status, _, body) = fetch(&app, &uri, &h).await;
            (status, body.unwrap())
        }
    };

    // A playback's first request makes the video; its ranges come from that one, made once.
    let (status, one) = get(&alice, "?playback=p1", Some("bytes=0-")).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(&one[4..8], b"ftyp");
    assert_eq!(ran(), 1);
    for range in ["bytes=100-", "bytes=0-", "bytes=37-"] {
        let (status, part) = get(&alice, "?playback=p1", Some(range)).await;
        assert_eq!(status, StatusCode::PARTIAL_CONTENT, "{range}");
        let from: usize = range[6..range.len() - 1].parse().unwrap();
        assert_eq!(part, &one[from..], "{range}");
    }
    assert_eq!(ran(), 1, "one playback, one replay");

    // Another playback is made again, of what is recorded by then: another video.
    let (status, two) = get(&alice, "?playback=p2", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_ne!(two, one);
    assert_eq!(ran(), 2);
    // So is another person's playback of the same name, and each request that names none.
    let (status, _) = get(&carol, "?playback=p1", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ran(), 3);
    for n in 4..=5 {
        let (status, _) = get(&alice, "", Some("bytes=10-")).await;
        assert_eq!(status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(ran(), n);
    }
    // The first playback still has its own.
    let (_, again) = get(&alice, "?playback=p1", None).await;
    assert_eq!(again, one);

    // A playback's name: 1 to 64 letters, digits, `-` and `_`, given once; no other parameter.
    let long = "x".repeat(65);
    for bad in ["?playback=", "?playback=a%20b", "?playback=%C3%A9", &format!("?playback={long}"), "?playback=a&playback=b", "?other=1"] {
        let (status, body) = get(&alice, bad, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        assert!(problem(&String::from_utf8(body).unwrap(), "invalid_request"), "{bad}");
    }
    let (status, _) = get(&alice, &format!("?playback=A-z_9{}", "x".repeat(59)), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ran(), 6);

    // The recording ends: the first playback goes on with its own video; any other gets the one
    // video of the whole recording, made once.
    state.sessions.lock().unwrap().remove(&a);
    let (_, still) = get(&alice, "?playback=p1", Some("bytes=0-")).await;
    assert_eq!(still, one);
    let (status, whole) = get(&alice, "?playback=p3", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ran(), 7);
    let (_, same) = get(&carol, "", None).await;
    assert_eq!(same, whole);
    assert_eq!(ran(), 7);
}

/// A checkpoint part of a `w` × `h` picture with one blob.
fn shot(t: u64, form: u8, run: u32, seq: u32, part: u16, last: bool) -> Rec {
    let payload = salsa_rec::checkpoint::Part {
        form,
        run,
        seq,
        part,
        last,
        width: 64,
        height: 64,
        blobs: vec![&[seq as u8 + 1][..]],
        tiles: vec![(0, 0)],
    }
    .encode();
    (t, kind::CHECKPOINT, payload)
}

/// A checkpoint's body: its head, and its records.
fn parse_shot(body: &[u8]) -> (Value, Vec<Rec>) {
    let (head, recs, ended) = parse(body);
    assert!(ended);
    (head, recs)
}

#[tokio::test]
async fn a_seek_doesnt_verify_the_recording_again_and_a_grown_one_only_what_follows() {
    let root = web_root();
    let dev = dev_state(root.path()).await;
    let a = rec_id(0xa);
    let session = short_session();
    let made = desktop(&dev, &a, "dev", &session[..1], false).await;
    let app = router(dev.clone());
    let path = crate::recording::spool_dir(&dev.config.state_dir).join(format!("{a}.rec"));
    let whole = || records::whole_reads(&path);
    let get = |from: u64| {
        let (app, a) = (app.clone(), a.clone());
        async move {
            let (status, _, body) =
                fetch(&app, &format!("/api/v1/recordings/{a}/records?from_ms={from}"), &[]).await;
            assert_eq!(status, StatusCode::OK);
            parse(&body.unwrap())
        }
    };
    let before = whole();
    let (_, recs, _) = get(0).await;
    assert_eq!(recs, session[0]);
    assert_eq!(whole(), before + 1);
    // Seeks: the file is as it was, and isn't read whole again.
    for from in [158, 0, 2000] {
        let (summary, _, ended) = get(from).await;
        assert!(ended);
        assert_eq!(summary["from_ms"], from);
    }
    assert_eq!(whole(), before + 1);
    // It grew (a live recording's next segment, and its end): only what follows is verified.
    std::fs::write(&path, seal(&made, &session, true)).unwrap();
    let (summary, recs, _) = get(0).await;
    assert_eq!(recs, session.concat());
    assert_eq!(summary["duration_ms"], 2345);
    assert_eq!(whole(), before + 1);
    // Changed otherwise: verified whole again, and refused.
    let mut data = std::fs::read(&path).unwrap();
    let n = data.len();
    data[n - 20] ^= 1;
    std::fs::write(&path, &data).unwrap();
    let (status, _, _) = fetch(&app, &format!("/api/v1/recordings/{a}/records"), &[]).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(whole(), before + 2);
}

#[tokio::test]
async fn a_checkpoint_is_its_key_and_deltas_up_to_a_time() {
    use salsa_rec::checkpoint::{DELTA, KEY};
    let (state, _root) = login_state().await;
    let oidc = salsa_control::sessions::Method::Oidc;
    let (alice, alice_id) = session_for(&state, "alice", oidc, 0).await;
    let (bob, _) = session_for(&state, "bob", oidc, 0).await;
    let (a, b) = (rec_id(0xa), rec_id(0xb));
    // A key at 1 s in two parts, a delta at 6 s, a delta whose base is gone at 16 s (doesn't
    // count), another run's key at 21 s, in segments of their own.
    let segments = vec![
        vec![event(0, json!({"event": "opened"})), epoch(500_000), end(600_000)],
        vec![shot(1_000_000, KEY, 7, 0, 0, false), shot(1_000_100, KEY, 7, 0, 1, true)],
        vec![rect(3_000_000), shot(6_000_000, DELTA, 7, 1, 0, true)],
        vec![shot(16_000_000, DELTA, 7, 3, 0, true)],
        vec![shot(21_000_000, KEY, 8, 0, 0, true), end(22_000_000)],
    ];
    desktop(&state, &a, &alice_id, &segments, true).await;
    recording(&state, &b, &alice_id, "2026-11-06T12:00:01Z").await;
    let app = router(state.clone());
    let as_user = |token: &str| {
        vec![
            ("host".to_owned(), "localhost:8444".to_owned()),
            ("cookie".to_owned(), format!("__Host-salsa_session={token}")),
            ("sec-fetch-site".to_owned(), "same-origin".to_owned()),
        ]
    };
    let uri = |id: &str, q: &str| format!("/api/v1/recordings/{id}/checkpoint{q}");
    let shot_at = |ms: u64| {
        let (app, uri, headers) = (app.clone(), uri(&a, &format!("?at_ms={ms}")), as_user(&alice));
        async move {
            let (status, ct, body) = fetch(&app, &uri, &headers).await;
            assert_eq!(status, StatusCode::OK, "{ms}");
            assert_eq!(ct, records::CONTENT);
            parse_shot(&body.unwrap())
        }
    };
    let all = segments.concat();
    let path = crate::recording::spool_dir(&state.config.state_dir).join(format!("{a}.rec"));
    let whole = || records::whole_reads(&path);
    let before = whole();
    // Before the first: none.
    let (head, recs) = shot_at(999).await;
    assert_eq!(
        head,
        json!({"format": 1, "recording": a, "at_ms": 999, "t_ms": null, "width": null, "height": null})
    );
    assert!(recs.is_empty());
    // The key, both parts.
    let (head, recs) = shot_at(5999).await;
    assert_eq!((head["t_ms"].as_u64(), head["width"].as_u64()), (Some(1000), Some(64)));
    assert_eq!(recs, all[3..5]);
    // The delta drawn over its key; and after the broken one, still it.
    for ms in [6000, 20_999] {
        let (head, recs) = shot_at(ms).await;
        assert_eq!(head["t_ms"], 6000, "{ms}");
        assert_eq!(recs, [&all[3..5], &all[6..7]].concat(), "{ms}");
    }
    // The other run's key alone.
    let (head, recs) = shot_at(1 << 40).await;
    assert_eq!(head["t_ms"], 21_000);
    assert_eq!(recs, all[8..9]);
    // The first ask verified the recording whole; the four after it, nothing again.
    assert_eq!(whole(), before + 1);
    // Audited once for the playback: alice's five asks are one entry, with format checkpoint.
    let entries = played(&state, &a, 1).await;
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0].1["format"], "checkpoint");

    // Access as the records': bob may not; a terminal recording has none; at_ms is required and
    // an integer.
    let (status, _, _) = fetch(&app, &uri(&a, "?at_ms=0"), &as_user(&bob)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, body) = fetch(&app, &uri(&b, "?at_ms=0"), &as_user(&alice)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(problem(&String::from_utf8(body.unwrap()).unwrap(), "invalid_request"));
    for q in ["", "?at_ms=", "?at_ms=x", "?at_ms=-1", "?at_ms=1&from_ms=2"] {
        let (status, _, _) = fetch(&app, &uri(&a, q), &as_user(&alice)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{q:?}");
    }
}

/// A call's data records (`request` or `reply_data`), its body in one piece.
fn data(t: u64, k: u8, n: u64, body: &[u8]) -> Rec {
    (t, k, salsa_rec::data_payload(n, body))
}

/// A desktop agent's session: an observation whose reply carries a PNG, a stretch of display
/// records alone, then an approval with its screen (`image` records) and an act that clicks.
fn agent_session(png: &[u8], screen: &[u8]) -> Vec<Vec<Rec>> {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    let observed = json!({"jsonrpc": "2.0", "id": 1, "result": {
        "content": [{"type": "image", "data": b64, "mimeType": "image/png"}],
        "structuredContent": {"width": 1024, "height": 768}}});
    let observed = serde_json::to_vec(&observed).unwrap();
    let asked = br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"observe","arguments":{"handle":"h"}}}"#;
    let screen_sha = salsa_rec::sha256(screen);
    let act = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "act",
        "arguments": {"handle": "h", "actions": [{"type": "click", "x": 5, "y": 6}]}}});
    let acted = br#"{"jsonrpc":"2.0","id":2,"result":{"content":[],"structuredContent":{"ok":true}}}"#;
    let mut approval = vec![];
    for p in salsa_rec::image_payloads(&screen_sha, screen) {
        approval.push((3_000_000, kind::IMAGE, p));
    }
    approval.push(event(
        3_000_100,
        json!({"event": "approval", "approval": "ap-1", "status": "pending", "call": 2,
               "screen": {"image": {"sha256": salsa_rec::anchor::hex(&screen_sha)}}}),
    ));
    vec![
        vec![event(0, json!({"event": "opened"})), epoch(100_000), begin(100_100), end(100_200)],
        vec![
            call(1_000_000, 1, "observe"),
            data(1_000_001, kind::REQUEST, 1, asked),
            data(1_100_000, kind::REPLY_DATA, 1, &observed),
            reply(1_100_001, 1, 200),
        ],
        // The desktop alone: no record the trajectory reads.
        vec![begin(2_000_000), rect(2_000_100), end(2_000_200)],
        [
            approval,
            vec![
                call(3_500_000, 2, "act"),
                data(3_500_001, kind::REQUEST, 2, &serde_json::to_vec(&act).unwrap()),
                data(3_600_000, kind::REPLY_DATA, 2, acted),
                reply(3_600_001, 2, 200),
                event(4_000_000, json!({"event": "end", "reason": "closed"})),
            ],
        ]
        .concat(),
    ]
}

/// `recording_trajectory` is the CLI's export of the
/// same recording, read only from the segments that hold its records, under the records' access
/// rules, and audited; `recording_image` serves the images it names, from what the trajectory's
/// build kept.
#[tokio::test]
async fn a_recordings_trajectory_is_its_export_and_its_images_are_served() {
    let (state, _root) = login_state().await;
    let oidc = salsa_control::sessions::Method::Oidc;
    let (alice, alice_id) = session_for(&state, "alice", oidc, 0).await;
    let (bob, _) = session_for(&state, "bob", oidc, 0).await;
    let (carol, _) = session_for(&state, "carol", oidc, 0).await;
    state
        .db
        .run(|s| s.grant("carol@example.test", "auditor", salsa_control::store::now()))
        .await
        .unwrap();
    let (a, unknown) = (rec_id(0x7a), rec_id(0x70));
    let png: Vec<u8> = [&[0x89, b'P', b'N', b'G'][..], &[7u8; 300]].concat();
    let jpeg: Vec<u8> = [&[0xFF, 0xD8, 0xFF][..], &[9u8; 200]].concat();
    let segments = agent_session(&png, &jpeg);
    let made = desktop(&state, &a, &alice_id, &segments, true).await;
    let app = router(state.clone());
    let as_user = |token: &str| {
        vec![
            ("host".to_owned(), "localhost:8444".to_owned()),
            ("cookie".to_owned(), format!("__Host-salsa_session={token}")),
            ("sec-fetch-site".to_owned(), "same-origin".to_owned()),
        ]
    };
    let uri = |id: &str| format!("/api/v1/recordings/{id}/trajectory");
    let image = |id: &str, sha: &str| format!("/api/v1/recordings/{id}/image?sha256={sha}");

    // Pass 1 notes the segments that hold the trajectory's records: not the display's alone.
    let file = seal(&made, &segments, true);
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(indexed(dir.path(), "a.rec", &file, &a, &made).index.agent_segs, [0, 1, 3]);

    // Access is the records': another's is 403 to an owner, an auditor's unknown 404; a query is 400.
    let (status, _, _) = fetch(&app, &uri(&a), &as_user(&bob)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = fetch(&app, &image(&a, &"0".repeat(64)), &as_user(&bob)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = fetch(&app, &uri(&unknown), &as_user(&carol)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, body) = fetch(&app, &format!("{}?x=1", uri(&a)), &as_user(&alice)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(problem(&String::from_utf8(body.unwrap()).unwrap(), "invalid_request"));
    for bad in ["", "abc", &"A".repeat(64), &"0".repeat(65)] {
        let (status, _, body) = fetch(&app, &image(&a, bad), &as_user(&alice)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad:?}");
        assert!(problem(&String::from_utf8(body.unwrap()).unwrap(), "invalid_request"));
    }
    assert!(played(&state, &a, 0).await.is_empty());

    // The owner's: the CLI's export of the same file, byte for byte; audited.
    let builds = crate::trajectory::BUILDS.load(std::sync::atomic::Ordering::Relaxed);
    let (status, ct, body) = fetch(&app, &uri(&a), &as_user(&alice)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ct, crate::trajectory::CONTENT);
    let body = body.unwrap();
    let (export, _) = salsa_rec::export_trajectory(&file, &a, |_| {
        Ok(salsa_rec::DataKey::from_bytes(made.key.expose()).unwrap())
    })
    .unwrap();
    assert_eq!(String::from_utf8(body.clone()).unwrap(), String::from_utf8(export.lines).unwrap());
    let lines: Vec<Value> = body
        .split(|&b| b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_slice(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 5, "{lines:?}");
    let png_sha = salsa_rec::anchor::hex(&salsa_rec::sha256(&png));
    let jpeg_sha = salsa_rec::anchor::hex(&salsa_rec::sha256(&jpeg));
    assert_eq!(lines[1]["call"]["tool"], "observe");
    assert_eq!(lines[1]["call"]["images"], json!([png_sha]));
    assert_eq!(lines[2]["approval"]["approval"], "ap-1");
    assert_eq!(lines[3]["call"]["arguments"]["actions"][0], json!({"type": "click", "x": 5, "y": 6}));
    assert_eq!(lines[4]["end"], json!({"calls": 2, "approvals": 1, "images": 2,
        "partial_images": 0, "state": "complete"}));
    let got = played(&state, &a, 1).await;
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1["format"], "trajectory");

    // Its images, from what the build kept: a PNG and a JPEG, by their types; not audited again.
    for (sha, bytes, ct) in [(&png_sha, &png, "image/png"), (&jpeg_sha, &jpeg, "image/jpeg")] {
        let (status, got_ct, body) = fetch(&app, &image(&a, sha), &as_user(&alice)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(got_ct, ct);
        assert_eq!(&body.unwrap(), bytes);
    }
    assert_eq!(crate::trajectory::BUILDS.load(std::sync::atomic::Ordering::Relaxed), builds + 1);
    // An image the recording doesn't have: 404.
    let (status, _, body) = fetch(&app, &image(&a, &"0".repeat(64)), &as_user(&alice)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(problem(&String::from_utf8(body.unwrap()).unwrap(), "not_found"));
    assert_eq!(played(&state, &a, 2).await.len(), 1);

    // An auditor's first image is audited; their trajectory always is.
    let (status, _, _) = fetch(&app, &image(&a, &png_sha), &as_user(&carol)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(played(&state, &a, 2).await.len(), 2);
    let (status, _, _) = fetch(&app, &uri(&a), &as_user(&carol)).await;
    assert_eq!(status, StatusCode::OK);
    let got = played(&state, &a, 3).await;
    assert_eq!(got.len(), 3);
    assert!(got.iter().all(|(_, d)| d["format"] == "trajectory"), "{got:?}");

    // A recording that changed is built again.
    let more = [segments.clone(), vec![vec![call(5_000_000, 3, "observe")]]].concat();
    std::fs::write(
        crate::recording::spool_dir(&state.config.state_dir).join(format!("{a}.rec")),
        seal(&made, &more, false),
    )
    .unwrap();
    let (status, _, body) = fetch(&app, &uri(&a), &as_user(&alice)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8(body.unwrap()).unwrap().contains(r#""calls":3"#));
    assert_eq!(crate::trajectory::BUILDS.load(std::sync::atomic::Ordering::Relaxed), builds + 2);
}

/// An MCP call on `agent`'s session as the dev agent, recorded as an agent run's are (its `call`
/// and `request` records, the call, then its reply's): its result.
async fn recorded_call(
    state: &AppState,
    agent: &std::sync::Arc<crate::agent::Agent>,
    tool: &'static str,
    arguments: Value,
) -> Value {
    use crate::mcp::tools;
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": tool, "arguments": arguments}});
    let head = crate::calls::Head::mcp(
        &axum::http::Method::POST,
        &"/mcp".parse().unwrap(),
        &axum::http::HeaderMap::new(),
        tool,
        &json!(1),
        None,
        None,
    );
    let call = crate::calls::Call::start(agent, head, Some(request.to_string().as_bytes()));
    let ctx = tools::Ctx {
        state: state.clone(),
        principal: salsa_control::Principal::Dev,
        cap: tools::MAX_WAIT,
        tracker: Default::default(),
        opened: None,
        call: Some(call.number()),
        elicit: None,
        retry: Default::default(),
        authority: "127.0.0.1:8443".into(),
        metered: true,
    };
    let tools::Reply::Complete(result) =
        tools::call(&ctx, tool, arguments.as_object().unwrap().clone()).await
    else {
        panic!("{tool} isn't complete");
    };
    assert_eq!(result["isError"], false, "{result}");
    call.replied(&serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": 1, "result": result})).unwrap());
    result
}

/// An agent's desktop session in which the agent circles a button and
/// leaves a note, clicks, clears them, then leaves a note whose time runs out. What the edge sends
/// its recording, written as the adapter writes it, keeps each mark (its call, its principal, its
/// shape, place and words, and its end), and so does the bucket's copy once it is uploaded: it
/// verifies, and its trajectory lists the marks in order with the calls. After a restart the edge
/// still plays them: the records carry them, the timeline lists them, and a stream from a time
/// while they were shown carries them first.
#[tokio::test]
async fn an_agents_marks_are_recorded_and_survive_the_upload_and_a_restart() {
    use crate::desktop::testing::Got;
    let root = web_root();
    let state = crate::desktop_mcp_tests::dev_state(root.path()).await;
    let (agent, played) = state
        .agents
        .insert_desk_task("dev", "desk", Duration::from_secs(600));
    let h = agent.handle.clone();
    recorded_call(&state, &agent, "observe", json!({"handle": h})).await;
    let drawn = recorded_call(&state, &agent, "annotate", json!({"handle": h, "marks": [
        {"type": "circle", "rect": {"x": 600, "y": 360, "width": 160, "height": 48}, "label": "Sign in"},
        {"type": "note", "at": {"x": 780, "y": 370}, "text": "Click <b>Sign in</b>, then type your code"},
    ]}))
    .await;
    assert_eq!(drawn["structuredContent"]["ids"], json!([1, 2]));
    recorded_call(&state, &agent, "act", json!({"handle": h,
        "actions": [{"type": "click", "x": 680, "y": 384}]}))
    .await;
    recorded_call(&state, &agent, "annotate", json!({"handle": h, "clear": true})).await;
    recorded_call(&state, &agent, "annotate", json!({"handle": h, "ttl_ms": 50,
        "marks": [{"type": "point", "at": {"x": 10, "y": 20}}]}))
    .await;
    // What the edge sent the recording: the calls' records and the events, in order.
    let sent = || -> Vec<Rec> {
        played
            .got()
            .into_iter()
            .filter_map(|g| match g {
                Got::Record(k, p) => Some((0, k, p)),
                _ => None,
            })
            .collect()
    };
    let start = std::time::Instant::now();
    while !sent().iter().any(|r| r.2.starts_with(br#"{"event":"mark_ended""#) && r.2.ends_with(br#""expired"}"#)) {
        assert!(start.elapsed() < Duration::from_secs(5), "the note never expired");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let mut recs = sent();
    for (i, r) in recs.iter_mut().enumerate() {
        r.0 = 1_000_500 + 10_000 * i as u64;
    }
    let events: Vec<Value> = recs
        .iter()
        .filter(|r| r.1 == kind::EVENT)
        .map(|r| serde_json::from_slice(&r.2).unwrap())
        .filter(|v: &Value| v["event"].as_str().is_some_and(|e| e.starts_with("mark")))
        .collect();
    assert_eq!(
        events,
        [
            json!({"event": "mark", "call": 2, "by": "dev", "id": 1, "type": "circle",
                "rect": {"x": 844, "y": 506, "width": 225, "height": 68}, "label": "Sign in",
                "text": "", "screen": {"width": 1920, "height": 1080}}),
            json!({"event": "mark", "call": 2, "by": "dev", "id": 2, "type": "note",
                "rect": {"x": 1097, "y": 521, "width": 0, "height": 0}, "label": "",
                "text": "Click <b>Sign in</b>, then type your code",
                "screen": {"width": 1920, "height": 1080}}),
            json!({"event": "mark_ended", "ids": [1, 2], "why": "cleared"}),
            json!({"event": "mark", "call": 5, "by": "dev", "id": 3, "type": "point",
                "rect": {"x": 14, "y": 28, "width": 0, "height": 0}, "label": "", "text": "",
                "screen": {"width": 1920, "height": 1080}}),
            json!({"event": "mark_ended", "ids": [3], "why": "expired"}),
        ]
    );
    // The recording as the adapter writes it: the desktop's first frame, the records up to the
    // first marks, a new Epoch while they are shown, the rest, and the session's end.
    let drawn_at = recs
        .iter()
        .position(|r| r.2.starts_with(br#"{"event":"mark","call":2,"by":"dev","id":2"#))
        .unwrap();
    let (before, after) = recs.split_at(drawn_at + 1);
    let epoch_t = before.last().unwrap().0 + 1;
    let end_t = after.last().unwrap().0 + 1;
    let segments = vec![
        vec![event(0, json!({"event": "opened"})), epoch(100_000), begin(100_100), end(100_200)],
        before.to_vec(),
        vec![epoch(epoch_t), begin(epoch_t + 1), end(epoch_t + 2)],
        [after.to_vec(), vec![event(end_t, json!({"event": "end", "reason": "closed"}))]].concat(),
    ];
    let id = rec_id(0x3a7c);
    let made = desktop(&state, &id, "dev", &segments, true).await;
    let file = seal(&made, &segments, true);
    let key = || salsa_rec::DataKey::from_bytes(made.key.expose()).unwrap();

    // Uploaded while the session ran, then after it ended by an uploader started anew: the
    // bucket's copy is the file, and verifies.
    let bucket = salsa_devkit::s3::FakeS3::start().await.unwrap();
    let config = crate::storage::testing::config(&bucket, root.path());
    let state_dir = state.config.state_dir.clone();
    let path = crate::recording::spool_dir(&state_dir).join(format!("{id}.rec"));
    let fetched = || async {
        let bucket = crate::storage::bucket(&config, "test").unwrap();
        crate::storage::fetch(&bucket, &config.prefix, Some(&id))
            .await
            .unwrap()
            .bytes
    };
    for bytes in [seal(&made, &segments[..2], false), file.clone()] {
        std::fs::write(&path, &bytes).unwrap();
        let cadence = crate::storage::testing::quick();
        let up = crate::storage::Uploader::open(&config, &state_dir, "test", cadence).unwrap();
        let stop = tokio_util::sync::CancellationToken::new();
        up.start(stop.clone());
        let start = std::time::Instant::now();
        while fetched().await != bytes {
            assert!(start.elapsed() < Duration::from_secs(10), "never uploaded");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        stop.cancel();
        // Its task has ended (it holds the uploader until then) before the file changes: a look
        // it had begun would else read the next file half written, and put a part of that where
        // the next uploader, as an edge started anew alone in its spool, puts its own.
        let start = std::time::Instant::now();
        while std::sync::Arc::strong_count(&up) > 1 {
            assert!(start.elapsed() < Duration::from_secs(10), "the uploader never stopped");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    let copy = fetched().await;
    let (trajectory, v) = salsa_rec::export_trajectory(&copy, &id, |_| Ok(key())).unwrap();
    assert_eq!(v.state(), "complete");
    let lines: Vec<Value> = trajectory
        .lines
        .split(|&b| b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_slice(l).unwrap())
        .collect();
    let steps: Vec<String> = lines
        .iter()
        .filter_map(|l| {
            let (what, v) = l.as_object()?.iter().next()?;
            match what.as_str() {
                "call" => Some(format!("call {} {}", v["call"], v["tool"].as_str()?)),
                "mark" => Some(format!("mark {} {} {}", v["id"], v["type"].as_str()?, v["ended"].as_str()?)),
                _ => None,
            }
        })
        .collect();
    assert_eq!(
        steps,
        [
            "call 1 observe",
            "call 2 annotate",
            "mark 1 circle cleared",
            "mark 2 note cleared",
            "call 3 act",
            "call 4 annotate",
            "call 5 annotate",
            "mark 3 point expired",
        ]
    );
    let note = &lines.iter().find(|l| l["mark"]["id"] == 2).unwrap()["mark"];
    let t = |r: &Rec| json!(r.0 / 1000);
    let cleared = recs.iter().find(|r| r.2.ends_with(br#""cleared"}"#)).unwrap();
    assert_eq!(
        note,
        &json!({"t_ms": t(&recs[drawn_at]), "call": 2, "by": "dev", "id": 2, "type": "note",
            "rect": {"x": 1097, "y": 521, "width": 0, "height": 0}, "label": "",
            "text": "Click <b>Sign in</b>, then type your code",
            "screen": {"width": 1920, "height": 1080}, "ended_ms": t(cleared), "ended": "cleared"})
    );

    // A restart: the edge's state anew over the same state directory.
    drop(agent);
    drop(state);
    let state = crate::desktop_mcp_tests::dev_state(root.path()).await;
    let app = router(state.clone());
    let (status, _, body) = fetch(&app, &format!("/api/v1/recordings/{id}/records"), &[]).await;
    assert_eq!(status, StatusCode::OK);
    let (summary, got, ended) = parse(&body.unwrap());
    assert!(ended);
    assert_eq!(got, segments.concat());
    let marks: Vec<&Value> = summary["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["kind"] == "mark")
        .collect();
    // Each at the first ms its mark is shown at.
    let began: Vec<u64> = recs
        .iter()
        .filter(|r| r.2.starts_with(br#"{"event":"mark","#))
        .map(|r| r.0.div_ceil(1000))
        .collect();
    assert_eq!(
        marks.iter().map(|row| row["t_ms"].as_u64().unwrap()).collect::<Vec<_>>(),
        began
    );
    assert_eq!(
        marks.iter().map(|row| row["text"].as_str().unwrap()).collect::<Vec<_>>(),
        [
            "the agent's circle: Sign in",
            "the agent's note: Click <b>Sign in</b>, then type your cod…",
            "the agent's point",
        ]
    );
    // From the Epoch while the circle and the note were shown: their `mark` events first.
    let uri = format!("/api/v1/recordings/{id}/records?from_ms={}", epoch_t / 1000 + 1);
    let (status, _, body) = fetch(&app, &uri, &[]).await;
    assert_eq!(status, StatusCode::OK);
    let (_, got, _) = parse(&body.unwrap());
    let shown: Vec<Rec> = before
        .iter()
        .filter(|r| r.2.starts_with(br#"{"event":"mark","#))
        .cloned()
        .collect();
    assert_eq!(shown.len(), 2);
    assert_eq!(got[..2], shown[..]);
    assert_eq!(got[2], segments[2][0]);
}
