// A person's file transfers in their own terminal session, through the
// router, with the session's adapter played (its `ToAdapter::File` steps answered here). Included in
// the router tests (`http.rs`), with the app API's helpers (`app_api::tests`).

use std::collections::HashMap;

use axum::http::StatusCode;
use salsa_ipc::{
    FILE_PIECE, FileAnswer, FileSource, FileStep, FromAdapter, JobError, JobErrorCode, ToAdapter,
};
use salsa_proto::control::Role;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use super::*;
use crate::app_api::tests::{LOGIN_HOST, SO, h, login_state, signed_in, target_input, with};
use crate::files::session::{Kind, Played, SessionFiles, Whose};
use crate::hub::{Cmd, Hub};

const A: &str = "s-0000000000000000000000f1";
const D: &str = "s-0000000000000000000000f2";

/// What the played adapter saw: each upload's bytes at its `Finish`, and each cancelled transfer.
struct Seen {
    uploads: mpsc::UnboundedReceiver<(String, Vec<u8>)>,
    cancels: mpsc::UnboundedReceiver<u64>,
}

/// Plays a terminal's adapter for its transfers: every download is `file`, but `missing` (not
/// found) and `huge` (over the limit); every upload replaces a file, but `full.bin`'s first write
/// fails.
fn play((hub, mut played): (mpsc::Receiver<Cmd>, Played), file: Vec<u8>) -> Seen {
    let (up_tx, uploads) = mpsc::unbounded_channel();
    let (cancel_tx, cancels) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut reads: HashMap<u64, usize> = HashMap::new();
        let mut puts: HashMap<u64, (String, Vec<u8>)> = HashMap::new();
        // The session goes on while these are held.
        let _session = (hub, played.page);
        while let Some(message) = played.adapter.recv().await {
            let ToAdapter::File { id, transfer, step } = message else {
                continue;
            };
            let refuse = |code, message: &str| {
                Err(JobError {
                    code,
                    message: message.into(),
                })
            };
            let answer = match step {
                FileStep::Get {
                    from: FileSource::Path(path),
                    ..
                } if path == "missing" => {
                    refuse(JobErrorCode::NotFound, "missing doesn't exist")
                }
                FileStep::Get {
                    from: FileSource::Path(path),
                    ..
                } if path == "huge" => {
                    refuse(JobErrorCode::OutOfBounds, "huge is over the limit")
                }
                FileStep::Get {
                    from: FileSource::Path(path),
                    ..
                } => {
                    reads.insert(transfer, 0);
                    Ok(FileAnswer::Opened {
                        path: format!("/home/u/{path}"),
                        size: Some(file.len() as u64),
                        modified_at: None,
                        replaces: false,
                    })
                }
                FileStep::Read => {
                    let at = reads[&transfer];
                    let end = (at + FILE_PIECE).min(file.len());
                    reads.insert(transfer, end);
                    Ok(FileAnswer::Data(file[at..end].to_vec()))
                }
                FileStep::Put { path, .. } => {
                    let path = format!("/home/u/{path}");
                    puts.insert(transfer, (path.clone(), Vec::new()));
                    Ok(FileAnswer::Opened {
                        path,
                        size: Some(1),
                        modified_at: None,
                        replaces: true,
                    })
                }
                FileStep::Write(_) if puts[&transfer].0.ends_with("/full.bin") => {
                    refuse(JobErrorCode::PermissionDenied, "the target's disk is full")
                }
                FileStep::Write(data) => {
                    puts.get_mut(&transfer).unwrap().1.extend_from_slice(&data);
                    Ok(FileAnswer::Written {
                        offset: puts[&transfer].1.len() as u64,
                    })
                }
                FileStep::Finish => {
                    let (path, bytes) = match puts.remove(&transfer) {
                        Some(put) => {
                            let _ = up_tx.send(put.clone());
                            put
                        }
                        None => (String::new(), file.clone()),
                    };
                    Ok(FileAnswer::Done {
                        path,
                        size: bytes.len() as u64,
                        sha256: Some(Sha256::digest(&bytes).into()),
                    })
                }
                FileStep::Cancel => {
                    let _ = cancel_tx.send(transfer);
                    Ok(FileAnswer::Cancelled)
                }
                other => panic!("a step these operations never send: {other:?}"),
            };
            let _ = played.says.send(FromAdapter::File { id, answer });
        }
    });
    Seen { uploads, cancels }
}

/// A person's terminal session `id` of `owner` on `target`, which moves files.
fn terminal(
    state: &AppState,
    id: &str,
    owner: &str,
    target: &str,
) -> (mpsc::Receiver<Cmd>, Played) {
    let rx = Hub::register_live(
        &state.sessions,
        id,
        owner,
        target,
        1_000,
        vec![(Role::Controller, "x".into())],
    );
    (rx, moves_files(state, id, None))
}

/// Gives the registered terminal session `id` its files, its adapter played; `user` is an embed
/// session's.
fn moves_files(state: &AppState, id: &str, user: Option<&str>) -> Played {
    let mut hubs = state.sessions.lock().unwrap();
    let hub = hubs.get_mut(id).unwrap();
    let whose = Whose {
        actor: hub.owner().to_owned(),
        session: id.to_owned(),
        user: user.map(str::to_owned),
        target: hub.info.target.clone(),
        kind: Kind::Terminal,
    };
    let (files, played) = SessionFiles::played(state.files_setup(), whose, false);
    hub.files = Some(files);
    played
}

/// An embed terminal session `id` of `user`, which moves files.
fn embed_terminal(state: &AppState, id: &str, user: &str) -> (mpsc::Receiver<Cmd>, Played) {
    let rx = Hub::register_embed_session(&state.sessions, id, "dev", user, ("dev-ssh", false));
    (rx, moves_files(state, id, Some(user)))
}

/// Sets dev-ssh's file transfers to `mode`.
async fn files_mode(state: &AppState, mode: &str) {
    let mode = mode.to_owned();
    state
        .db
        .run(move |s| {
            let mut input = target_input("dev-ssh", "ssh", &["ops"]);
            input.files = Some(mode);
            let entry = input.check().map_err(|e| anyhow::anyhow!(e))?;
            s.add_target(&entry, true, 2)?;
            Ok(())
        })
        .await
        .unwrap();
}

struct Got {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Vec<u8>,
}

impl Got {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_default()
    }

    fn code(&self) -> String {
        self.json()["code"].as_str().unwrap_or_default().to_owned()
    }
}

/// A request as the app's page makes it, signed in as `cookie`; `body` with its
/// `Content-Length` unless `length` says otherwise.
async fn send(
    app: &Router,
    method: &str,
    uri: &str,
    cookie: &(&'static str, String),
    body: Option<(Vec<u8>, Option<String>)>,
) -> Got {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let mut request = axum::http::Request::builder().method(method).uri(uri);
    for (k, v) in with(&h(&[("host", LOGIN_HOST), SO]), std::slice::from_ref(cookie)) {
        request = request.header(k, v);
    }
    let body = match body {
        None => axum::body::Body::empty(),
        Some((bytes, length)) => {
            let length = length.unwrap_or_else(|| bytes.len().to_string());
            if !length.is_empty() {
                request = request.header("content-length", length);
            }
            axum::body::Body::from(bytes)
        }
    };
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let (status, headers) = (response.status(), response.headers().clone());
    let body = response.into_body().collect().await.unwrap().to_bytes().to_vec();
    Got {
        status,
        headers,
        body,
    }
}

/// The `file.transferred` entries' details, oldest first.
async fn transfers(state: &AppState) -> Vec<(String, String, Value)> {
    state.audit.written().await;
    state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "file.transferred")
        .map(|e| (e.actor, e.subject, e.detail))
        .collect()
}

fn url(id: &str, path: &str) -> String {
    format!("/api/v1/live-sessions/{id}/file?path={path}")
}

#[tokio::test]
async fn files_move_both_ways_in_a_persons_own_terminal_and_are_audited() {
    let (state, _root, _) = login_state().await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let file: Vec<u8> = (0..FILE_PIECE + 100).map(|i| (i % 251) as u8).collect();
    let mut seen = play(terminal(&state, A, &alice_id, "dev-ssh"), file.clone());
    let app = crate::http::router(state.clone());

    // A download: the file's size, its name, its bytes; audited as done with its SHA-256.
    let got = send(&app, "GET", &url(A, "notes%20v2.bin"), &alice, None).await;
    assert_eq!(got.status, StatusCode::OK, "{:?}", got.json());
    assert_eq!(got.headers["content-length"], file.len().to_string().as_str());
    assert_eq!(got.headers["content-type"], "application/octet-stream");
    assert_eq!(
        got.headers["content-disposition"],
        "attachment; filename=\"notes_v2.bin\"; filename*=UTF-8''notes%20v2.bin"
    );
    assert_eq!(got.body, file);
    let sha = salsa_ipc::hex(&Sha256::digest(&file));

    // An upload: renamed into place, its answer and the bytes the target got.
    let up = b"hello from the browser\n".to_vec();
    let got = send(&app, "POST", &url(A, "in.txt"), &alice, Some((up.clone(), None))).await;
    assert_eq!(got.status, StatusCode::OK, "{:?}", got.json());
    let up_sha = salsa_ipc::hex(&Sha256::digest(&up));
    assert_eq!(
        got.json(),
        serde_json::json!({"path": "/home/u/in.txt", "size": up.len(), "sha256": up_sha, "replaced": true})
    );
    assert_eq!(seen.uploads.recv().await.unwrap(), ("/home/u/in.txt".into(), up.clone()));

    // An empty file uploads too.
    let got = send(&app, "POST", &url(A, "empty"), &alice, Some((Vec::new(), None))).await;
    assert_eq!(got.status, StatusCode::OK, "{:?}", got.json());
    assert_eq!(seen.uploads.recv().await.unwrap().1, Vec::<u8>::new());

    // The target's errors, as the API's: a missing file 404, one over the limit 413.
    let got = send(&app, "GET", &url(A, "missing"), &alice, None).await;
    assert_eq!((got.status, got.code()), (StatusCode::NOT_FOUND, "not_found".into()));
    let got = send(&app, "GET", &url(A, "huge"), &alice, None).await;
    assert_eq!(got.status, StatusCode::PAYLOAD_TOO_LARGE, "{:?}", got.json());

    let entries = transfers(&state).await;
    let detail = |d: &str, p: &str, b: usize, o: &str, r: Value, s: Value| {
        (
            alice_id.clone(),
            A.to_owned(),
            serde_json::json!({"direction": d, "path": p, "bytes": b, "outcome": o, "reason": r, "sha256": s}),
        )
    };
    assert_eq!(
        entries,
        [
            detail("download", "/home/u/notes v2.bin", file.len(), "done", Value::Null, sha.into()),
            detail("upload", "/home/u/in.txt", up.len(), "done", Value::Null, up_sha.into()),
            detail(
                "upload",
                "/home/u/empty",
                0,
                "done",
                Value::Null,
                salsa_ipc::hex(&Sha256::digest(b"")).into()
            ),
            detail("download", "missing", 0, "failed", "not_found".into(), Value::Null),
            detail("download", "huge", 0, "failed", "invalid_request".into(), Value::Null),
        ]
    );
    assert!(seen.cancels.try_recv().is_err(), "nothing was cancelled");
}

#[tokio::test]
async fn files_obey_the_targets_setting_the_sessions_owner_and_the_limits() {
    let (mut state, _root, _) = login_state().await;
    // This server's limit: there is none unless one is set.
    let max = 1 << 30;
    let mut config = (*state.config).clone();
    config.targets.files.max_bytes = Some(max);
    state.config = std::sync::Arc::new(config);
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (bob, _) = signed_in(&state, "bob", &["ops"]).await;
    let _seen = play(terminal(&state, A, &alice_id, "dev-ssh"), b"x".to_vec());
    let _desk = Hub::register_live_desktop(&state.sessions, D, &alice_id, "ops-vnc", 1_000);
    let app = crate::http::router(state.clone());
    let put = |b: &[u8]| Some((b.to_vec(), None));

    // The setting: off refuses both, with the reason; download refuses uploads alone. Each
    // refusal is audited.
    files_mode(&state, "off").await;
    let got = send(&app, "GET", &url(A, "a"), &alice, None).await;
    assert_eq!((got.status, got.code()), (StatusCode::FORBIDDEN, "forbidden".into()));
    let detail = |got: &Got| got.json()["detail"].as_str().unwrap_or_default().to_owned();
    assert_eq!(detail(&got), "file transfers on dev-ssh are off");
    let got = send(&app, "POST", &url(A, "b"), &alice, put(b"y")).await;
    assert_eq!((got.status, got.code()), (StatusCode::FORBIDDEN, "forbidden".into()));
    files_mode(&state, "download").await;
    let got = send(&app, "POST", &url(A, "c"), &alice, put(b"y")).await;
    assert_eq!(got.status, StatusCode::FORBIDDEN);
    assert_eq!(detail(&got), "uploads to dev-ssh are off: it allows downloads alone");
    let got = send(&app, "GET", &url(A, "d"), &alice, None).await;
    assert_eq!(got.status, StatusCode::OK);
    files_mode(&state, "upload").await;
    // The target says so, for the app's menu.
    let got = send(&app, "GET", "/api/v1/targets/dev-ssh", &alice, None).await;
    assert_eq!(got.json()["files"], "upload");
    let got = send(&app, "GET", &url(A, "e"), &alice, None).await;
    assert_eq!(got.status, StatusCode::FORBIDDEN);
    assert_eq!(detail(&got), "downloads from dev-ssh are off: it allows uploads alone");
    let got = send(&app, "POST", &url(A, "f"), &alice, put(b"y")).await;
    assert_eq!(got.status, StatusCode::OK);
    files_mode(&state, "both").await;
    let refused: Vec<(String, String)> = transfers(&state)
        .await
        .into_iter()
        .filter(|(_, _, d)| d["outcome"] == "refused")
        .map(|(_, _, d)| {
            assert_eq!(d["reason"], "forbidden");
            (d["direction"].as_str().unwrap().into(), d["path"].as_str().unwrap().into())
        })
        .collect();
    let pair = |d: &str, p: &str| (d.to_owned(), p.to_owned());
    assert_eq!(
        refused,
        [pair("download", "a"), pair("upload", "b"), pair("upload", "c"), pair("download", "e")]
    );

    // Another person's session, a desktop, an unknown one: alike, 404.
    for (who, id) in [(&bob, A), (&alice, D), (&alice, "s-nothing")] {
        let got = send(&app, "GET", &url(id, "a"), who, None).await;
        assert_eq!((got.status, got.code()), (StatusCode::NOT_FOUND, "not_found".into()));
    }

    // The path: required, not empty, no NUL, at most 4,096 bytes; no other parameter.
    let long = "a".repeat(crate::files::MAX_PATH + 1);
    for query in ["", "?path=", "?path=a%00b", &format!("?path={long}"), "?path=a&x=1"] {
        let uri = format!("/api/v1/live-sessions/{A}/file{query}");
        let got = send(&app, "GET", &uri, &alice, None).await;
        assert_eq!((got.status, got.code()), (StatusCode::BAD_REQUEST, "invalid_request".into()));
    }

    // An upload's size: its Content-Length, required; over the server's limit is 413 before the target hears
    // of it, and audited as refused.
    let got = send(&app, "POST", &url(A, "g"), &alice, Some((b"y".to_vec(), Some(String::new())))).await;
    assert_eq!(got.status, StatusCode::BAD_REQUEST);
    let over = max + 1;
    let got = send(&app, "POST", &url(A, "h"), &alice, Some((Vec::new(), Some(over.to_string())))).await;
    assert_eq!(got.status, StatusCode::PAYLOAD_TOO_LARGE);

    // At most four at once in a session; the fifth, either way, is refused and audited.
    let hub = crate::hub::lookup(&state.sessions, A).unwrap();
    let room = hub.files.as_ref().unwrap();
    let held = room.hold_all();
    let got = send(&app, "GET", &url(A, "i"), &alice, None).await;
    assert_eq!((got.status, got.code()), (StatusCode::SERVICE_UNAVAILABLE, "busy".into()));
    let got = send(&app, "POST", &url(A, "j"), &alice, put(b"yz")).await;
    assert_eq!((got.status, got.code()), (StatusCode::SERVICE_UNAVAILABLE, "busy".into()));
    drop(held);
    let got = send(&app, "GET", &url(A, "i"), &alice, None).await;
    assert_eq!(got.status, StatusCode::OK);
    let limits: Vec<Value> = transfers(&state)
        .await
        .into_iter()
        .filter(|(_, _, d)| d["outcome"] == "refused" && d["reason"] != "forbidden")
        .map(|(_, _, d)| serde_json::json!([d["direction"], d["path"], d["bytes"], d["reason"]]))
        .collect();
    assert_eq!(
        limits,
        [
            serde_json::json!(["upload", "h", over, "too_large"]),
            serde_json::json!(["download", "i", 0, "busy"]),
            serde_json::json!(["upload", "j", 2, "busy"]),
        ]
    );
}

#[tokio::test]
async fn files_a_download_dropped_part_way_is_cancelled_on_the_target_and_audited() {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let (state, _root, _) = login_state().await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let file = vec![7u8; FILE_PIECE * 3];
    let mut seen = play(terminal(&state, A, &alice_id, "dev-ssh"), file.clone());
    let app = crate::http::router(state.clone());
    let mut request = axum::http::Request::builder().method("GET").uri(url(A, "big.bin"));
    for (k, v) in with(&h(&[("host", LOGIN_HOST), SO]), std::slice::from_ref(&alice)) {
        request = request.header(k, v);
    }
    let response = app
        .oneshot(request.body(axum::body::Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    // The first piece, then the person's Cancel: the connection drops the body.
    let mut body = response.into_body();
    let first = body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert_eq!(first.len(), FILE_PIECE);
    drop(body);
    let cancelled = tokio::time::timeout(std::time::Duration::from_secs(10), seen.cancels.recv())
        .await
        .expect("the target hears the cancel");
    assert!(cancelled.is_some());
    let entries = transfers(&state).await;
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0].2["outcome"], "cancelled");
    assert_eq!(entries[0].2["bytes"], FILE_PIECE);
}

#[tokio::test]
async fn files_a_transfer_dropped_before_the_target_opened_it_is_cancelled_and_audited() {
    use tower::ServiceExt;
    let (state, _root, _) = login_state().await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (_hub, mut played) = terminal(&state, A, &alice_id, "dev-ssh");
    let app = crate::http::router(state.clone());
    for (method, body) in [("POST", b"abc".to_vec()), ("GET", Vec::new())] {
        let mut request = axum::http::Request::builder()
            .method(method)
            .uri(url(A, "slow.bin"));
        for (k, v) in with(&h(&[("host", LOGIN_HOST), SO]), std::slice::from_ref(&alice)) {
            request = request.header(k, v);
        }
        if method == "POST" {
            request = request.header("content-length", body.len().to_string());
        }
        let request = request.body(axum::body::Body::from(body)).unwrap();
        let call = tokio::spawn(app.clone().oneshot(request));
        // The target hears the first step and hasn't answered it when the person goes.
        let first = tokio::time::timeout(std::time::Duration::from_secs(10), played.adapter.recv())
            .await
            .expect("the first step")
            .unwrap();
        let ToAdapter::File {
            transfer,
            step: FileStep::Put { .. } | FileStep::Get { .. },
            ..
        } = first
        else {
            panic!("not a first step");
        };
        call.abort();
        let _ = call.await;
        let next = tokio::time::timeout(std::time::Duration::from_secs(10), played.adapter.recv())
            .await
            .expect("the target hears the cancel")
            .unwrap();
        assert!(
            matches!(next, ToAdapter::File { transfer: t, step: FileStep::Cancel, .. } if t == transfer),
            "{method}: not its cancel"
        );
    }
    let entries: Vec<Value> = transfers(&state).await.into_iter().map(|e| e.2).collect();
    assert_eq!(
        entries,
        ["upload", "download"].map(|d| serde_json::json!({
            "direction": d, "path": "slow.bin", "bytes": 0, "outcome": "cancelled",
            "reason": null, "sha256": null,
        }))
    );
}

#[tokio::test]
async fn files_an_upload_whose_body_isnt_its_content_length_is_refused_and_cancelled() {
    let (state, _root, _) = login_state().await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let mut seen = play(terminal(&state, A, &alice_id, "dev-ssh"), Vec::new());
    let app = crate::http::router(state.clone());
    for (path, body, length) in [("long", b"yy".to_vec(), "1"), ("short", b"y".to_vec(), "2")] {
        let got = send(&app, "POST", &url(A, path), &alice, Some((body, Some(length.into())))).await;
        assert_eq!((got.status, got.code()), (StatusCode::BAD_REQUEST, "invalid_request".into()));
        let cancelled = tokio::time::timeout(std::time::Duration::from_secs(10), seen.cancels.recv())
            .await
            .expect("the target hears the cancel");
        assert!(cancelled.is_some());
    }
    assert!(seen.uploads.try_recv().is_err(), "nothing was renamed into place");
    let ends: Vec<(String, Value)> = transfers(&state)
        .await
        .into_iter()
        .map(|e| (e.2["path"].as_str().unwrap().to_owned(), e.2["outcome"].clone()))
        .collect();
    assert_eq!(
        ends,
        [
            ("/home/u/long".to_owned(), "failed".into()),
            ("/home/u/short".to_owned(), "cancelled".into())
        ]
    );
}

/// A request as the app's page makes it, signed in as `cookie`, whose body is `body`'s chunks as
/// they come, with a `Content-Length` of `length`.
fn streamed(
    method: &str,
    uri: &str,
    cookie: &(&'static str, String),
    length: usize,
    body: mpsc::Receiver<Vec<u8>>,
) -> axum::http::Request<axum::body::Body> {
    let mut request = axum::http::Request::builder().method(method).uri(uri);
    for (k, v) in with(&h(&[("host", LOGIN_HOST), SO]), std::slice::from_ref(cookie)) {
        request = request.header(k, v);
    }
    let chunks = futures_util::stream::unfold(body, |mut rx| async move {
        let chunk = rx.recv().await?;
        Some((Ok::<_, std::io::Error>(axum::body::Bytes::from(chunk)), rx))
    });
    request
        .header("content-length", length.to_string())
        .body(axum::body::Body::from_stream(chunks))
        .unwrap()
}

#[tokio::test]
async fn files_a_refused_upload_is_answered_once_its_body_has_been_read_and_audited_once() {
    // Over HTTP/1.1 an answer sent while the browser is still sending the body is lost when the
    // connection closes under it: the browser says the connection broke, and sends it again.
    use tower::ServiceExt;
    let (state, _root, _) = login_state().await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let mut seen = play(terminal(&state, A, &alice_id, "dev-ssh"), Vec::new());
    let app = crate::http::router(state.clone());
    files_mode(&state, "download").await;
    let pieces = 8;
    let (tx, rx) = mpsc::channel(1);
    let request = streamed("POST", &url(A, "big.bin"), &alice, FILE_PIECE * pieces, rx);
    let call = tokio::spawn(app.clone().oneshot(request));
    // Each piece is read, though the upload is refused: a channel of one holds the sender until
    // the one before has been taken.
    for _ in 0..pieces {
        tx.send(vec![1u8; FILE_PIECE]).await.expect("the body is read");
        assert!(!call.is_finished(), "answered before the body's end");
    }
    drop(tx);
    let response = tokio::time::timeout(std::time::Duration::from_secs(10), call)
        .await
        .expect("answered at the body's end")
        .unwrap()
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let entries: Vec<Value> = transfers(&state).await.into_iter().map(|e| e.2).collect();
    assert_eq!(
        entries,
        [serde_json::json!({
            "direction": "upload", "path": "big.bin", "bytes": 0, "outcome": "refused",
            "reason": "forbidden", "sha256": null,
        })]
    );

    // A failure on the target, part-way: the same.
    files_mode(&state, "both").await;
    let (tx, rx) = mpsc::channel(1);
    let request = streamed("POST", &url(A, "full.bin"), &alice, FILE_PIECE * pieces, rx);
    let call = tokio::spawn(app.clone().oneshot(request));
    for _ in 0..pieces {
        tx.send(vec![1u8; FILE_PIECE]).await.expect("the body is read");
        assert!(!call.is_finished(), "answered before the body's end");
    }
    drop(tx);
    let response = tokio::time::timeout(std::time::Duration::from_secs(10), call)
        .await
        .expect("answered at the body's end")
        .unwrap()
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(seen.cancels.try_recv().is_ok(), "cancelled on the target");
}

#[tokio::test]
async fn files_the_servers_shutdown_stops_an_upload_cancelled_on_the_target_and_audited() {
    use tower::ServiceExt;
    let (state, _root, _) = login_state().await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let mut seen = play(terminal(&state, A, &alice_id, "dev-ssh"), Vec::new());
    let app = crate::http::router(state.clone());
    let (tx, rx) = mpsc::channel(1);
    let request = streamed("POST", &url(A, "big.bin"), &alice, FILE_PIECE * 4, rx);
    let call = tokio::spawn(app.clone().oneshot(request));
    tx.send(vec![1u8; FILE_PIECE]).await.unwrap();
    tx.send(vec![1u8; FILE_PIECE]).await.unwrap();
    state.shutdown.cancel();
    let response = tokio::time::timeout(std::time::Duration::from_secs(10), call)
        .await
        .expect("answered at the shutdown")
        .unwrap()
        .unwrap();
    // The target removed what it had before the answer: the cancel was heard and answered.
    assert!(seen.cancels.try_recv().is_ok(), "cancelled on the target before the answer");
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let entries: Vec<Value> = transfers(&state).await.into_iter().map(|e| e.2).collect();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(
        (&entries[0]["outcome"], &entries[0]["reason"]),
        (&"failed".into(), &"shutdown".into())
    );
    assert!(seen.uploads.try_recv().is_err(), "nothing was renamed into place");
    drop(tx);
}

/// A request with exactly `headers`, and `body` with its `Content-Length`.
async fn request(
    app: &Router,
    method: &str,
    uri: &str,
    headers: &[(&'static str, String)],
    body: Option<Vec<u8>>,
) -> Got {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let mut request = axum::http::Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        request = request.header(*k, v.as_str());
    }
    let body = match body {
        None => axum::body::Body::empty(),
        Some(bytes) => {
            request = request.header("content-length", bytes.len().to_string());
            axum::body::Body::from(bytes)
        }
    };
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let (status, headers) = (response.status(), response.headers().clone());
    let body = response.into_body().collect().await.unwrap().to_bytes().to_vec();
    Got {
        status,
        headers,
        body,
    }
}

/// embed-terminal-files: an embedder's backend (the dev principal, which `[embed]` lists) asks for
/// a file grant for its embed terminal session of one user; with it, the host's page (an origin
/// `[embed]` lists, with CORS) uploads to and downloads from that session's target, under the
/// target's setting, each transfer audited by the principal with the embed user. The grant moves
/// no other session's files and reaches no other operation; another user's session, a person's
/// own and a desktop get no grant.
#[tokio::test]
async fn files_an_embed_terminal_moves_with_a_file_grant_from_a_listed_origin() {
    use crate::app_api::tests::{DEV_HOST, call, dev_state, dpop, ok, problem};
    use crate::embed::files::SCHEME;
    use crate::embed::playback::GRANT_TTL_S;

    const LISTED: &str = "http://localhost:8453";
    const B: &str = "s-0000000000000000000000f3";
    const P: &str = "s-0000000000000000000000f4";
    let (mut state, _dir, agent) = dev_state(&[]).await;
    let mut config = (*state.config).clone();
    config.targets.embed = Some(crate::config::Embed {
        origins: vec![LISTED.into()],
        principals: vec!["dev".into()],
    });
    state.config = std::sync::Arc::new(config);
    let file = b"from the target\n".to_vec();
    let mut seen = play(
        embed_terminal(&state, A, "u1"),
        file.clone(),
    );
    let _b = play(
        embed_terminal(&state, B, "u2"),
        file.clone(),
    );
    let _p = play(terminal(&state, P, "dev", "dev-ssh"), file.clone());
    let _desk = Hub::register_live_desktop(&state.sessions, D, "dev", "dev-vnc", 1_000);
    let app = crate::http::router(state.clone());
    let mint = |body: Value| {
        let (app, headers) = (app.clone(), dpop(&agent, "POST", DEV_HOST, "/api/v1/embed/files"));
        async move { call(&app, "POST", "/api/v1/embed/files", &headers, Some(body.to_string())).await }
    };

    // The grant: for that session, its file's URL under the API, for five minutes.
    let a = mint(serde_json::json!({"session": A, "user": "u1"})).await;
    let minted = ok(&a).clone();
    let grant = minted["grant"].as_str().unwrap().to_owned();
    assert_eq!(grant.len(), 43, "{minted}");
    assert_eq!(minted["session"], A);
    assert_eq!(minted["url"], format!("https://{DEV_HOST}/api/v1/live-sessions/{A}/file"));
    let expires = salsa_control::store::parse_rfc3339(minted["expires_at"].as_str().unwrap()).unwrap();
    let left = expires - salsa_control::store::now();
    assert!((GRANT_TTL_S - 5..=GRANT_TTL_S).contains(&left), "{minted}");
    // Its refusals: the body's shape; another user's session, a person's own (no embed user), a
    // desktop and an unknown session are as if they weren't there.
    for body in [
        serde_json::json!({}),
        serde_json::json!({"session": A}),
        serde_json::json!({"session": A, "user": "u1", "x": 1}),
        serde_json::json!({"session": A, "user": 1}),
    ] {
        assert_eq!(mint(body).await.status, StatusCode::BAD_REQUEST);
    }
    for (session, user) in [(A, "u2"), (P, "u1"), (D, "u1"), ("s-000000000000000000000000", "u1")] {
        let a = mint(serde_json::json!({"session": session, "user": user})).await;
        assert_eq!(a.status, StatusCode::NOT_FOUND, "{session} {user}: {a:?}");
    }

    let auth = format!("{SCHEME} {grant}");
    let from = |origin: &str, auth: Option<&str>| {
        let mut headers = h(&[("host", DEV_HOST), ("origin", origin), ("sec-fetch-site", "cross-site")]);
        if let Some(auth) = auth {
            headers.push(("authorization", auth.to_owned()));
        }
        headers
    };
    let acao = |got: &Got| {
        got.headers
            .get("access-control-allow-origin")
            .map(|v| v.to_str().unwrap().to_owned())
    };

    // The preflight: the listed origin may GET and POST with Authorization and Content-Type;
    // another origin may not.
    let preflight = |origin: &'static str| {
        let headers = h(&[
            ("host", DEV_HOST),
            ("origin", origin),
            ("access-control-request-method", "POST"),
            ("access-control-request-headers", "authorization,content-type"),
        ]);
        let app = app.clone();
        async move { request(&app, "OPTIONS", &url(A, "x"), &headers, None).await }
    };
    let r = preflight(LISTED).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(acao(&r).as_deref(), Some(LISTED));
    assert_eq!(r.headers["access-control-allow-methods"], "GET, POST");
    assert_eq!(r.headers["access-control-allow-headers"], "authorization, content-type, range, if-range");
    let r = preflight("https://evil.example").await;
    assert_eq!((r.status, acao(&r)), (StatusCode::FORBIDDEN, None));

    // From the listed origin, the grant uploads and downloads, with CORS.
    let up = b"from the host's page\n".to_vec();
    let got = request(&app, "POST", &url(A, "in.txt"), &from(LISTED, Some(&auth)), Some(up.clone())).await;
    assert_eq!(got.status, StatusCode::OK, "{:?}", got.json());
    assert_eq!(acao(&got).as_deref(), Some(LISTED));
    assert_eq!(got.json()["path"], "/home/u/in.txt");
    assert_eq!(seen.uploads.recv().await.unwrap(), ("/home/u/in.txt".into(), up.clone()));
    let got = request(&app, "GET", &url(A, "out.txt"), &from(LISTED, Some(&auth)), None).await;
    assert_eq!(got.status, StatusCode::OK);
    assert_eq!(acao(&got).as_deref(), Some(LISTED));
    assert_eq!(got.body, file);

    // Another session's files, with the same grant: forbidden, and the page reads why.
    let got = request(&app, "GET", &url(B, "out.txt"), &from(LISTED, Some(&auth)), None).await;
    assert_eq!((got.status, got.code()), (StatusCode::FORBIDDEN, "forbidden".into()));
    assert_eq!(acao(&got).as_deref(), Some(LISTED));
    // The listed origin with no grant, or an unknown one; an unlisted origin with the grant.
    let got = request(&app, "GET", &url(A, "out.txt"), &from(LISTED, None), None).await;
    assert_eq!((got.status, acao(&got).as_deref()), (StatusCode::FORBIDDEN, Some(LISTED)));
    let forged = format!("{SCHEME} {}", "A".repeat(43));
    let got = request(&app, "GET", &url(A, "out.txt"), &from(LISTED, Some(&forged)), None).await;
    assert_eq!((got.status, got.code()), (StatusCode::UNAUTHORIZED, "unauthenticated".into()));
    let got = request(&app, "GET", &url(A, "out.txt"), &from("https://evil.example", Some(&auth)), None).await;
    assert_eq!((got.status, acao(&got)), (StatusCode::FORBIDDEN, None));
    // The grant reaches no other operation: from the listed origin, nor from a tool.
    let got = request(&app, "GET", "/api/v1/targets", &from(LISTED, Some(&auth)), None).await;
    assert_eq!((got.status, acao(&got)), (StatusCode::FORBIDDEN, None));
    let a = call(&app, "GET", "/api/v1/targets", &h(&[("host", DEV_HOST), ("authorization", &auth)]), None).await;
    problem(&a, 401, "unauthenticated", &[]);

    // The target's setting holds: off refuses, with the reason, and the page reads it.
    files_mode(&state, "off").await;
    let got = request(&app, "POST", &url(A, "no.txt"), &from(LISTED, Some(&auth)), Some(b"n".to_vec())).await;
    assert_eq!((got.status, got.code()), (StatusCode::FORBIDDEN, "forbidden".into()));
    assert_eq!(acao(&got).as_deref(), Some(LISTED));
    assert_eq!(got.json()["detail"], "file transfers on dev-ssh are off");

    // Each transfer is the principal's, with the embed session's user.
    let entries = transfers(&state).await;
    let summary: Vec<(String, String, String, String, String)> = entries
        .iter()
        .map(|(actor, subject, d)| {
            (
                actor.clone(),
                subject.clone(),
                d["direction"].as_str().unwrap().into(),
                d["outcome"].as_str().unwrap().into(),
                d["user"].as_str().unwrap_or("-").into(),
            )
        })
        .collect();
    let row = |d: &str, o: &str| ("dev".to_owned(), A.to_owned(), d.to_owned(), o.to_owned(), "u1".to_owned());
    assert_eq!(summary, [row("upload", "done"), row("download", "done"), row("upload", "refused")]);
}
