//! `speech_transcribe` through the router, to a fake OpenAI: what reaches the provider, and what
//! is kept of a clip (nothing) and of the words the person sends (the message alone).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::StatusCode;
use salsa_control::providers::Settings;
use salsa_ipc::Secret;
use salsa_ipc::keys::Precondition;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

use super::*;
use crate::oauth::cimd::{Dialing, Egress};
use crate::runs::{Runs, Spawner};

/// The words the fake provider hears in every clip.
const WORDS: &str = "Find the largest file in tmp, zebra-quartz-9";
/// What every clip of the tests holds, to look for.
const MARK: &[u8] = b"CLIP-ONLY-BYTES-41c7";

/// An egress that dials every provider at a loopback port.
struct At(u16);

impl Egress for At {
    fn dial<'a>(&'a self, _host: &'a str, _port: u16) -> Dialing<'a> {
        Box::pin(async { Err(crate::oauth::cimd::refused_for_tests("not here")) })
    }

    fn provider<'a>(&'a self, _name: &'a str) -> Dialing<'a> {
        let port = self.0;
        Box::pin(async move {
            tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .map_err(|e| crate::oauth::cimd::refused_for_tests(&e.to_string()))
        })
    }
}

/// A fake OpenAI that answers every request `{"text": WORDS}`: its port, and each request's head
/// and body.
async fn fake_openai() -> (u16, Arc<Mutex<Vec<(String, Vec<u8>)>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let kept = asked.clone();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let kept = kept.clone();
            tokio::spawn(async move {
                let mut got = Vec::new();
                let mut buf = [0u8; 65536];
                let (head_len, length) = loop {
                    let n = tcp.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    got.extend_from_slice(&buf[..n]);
                    if let Some(at) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&got[..at]).to_lowercase();
                        let length = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        break (at + 4, length);
                    }
                };
                while got.len() < head_len + length {
                    let n = tcp.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    got.extend_from_slice(&buf[..n]);
                }
                let head = String::from_utf8_lossy(&got[..head_len]).into_owned();
                kept.lock().unwrap().push((head, got[head_len..].to_vec()));
                let answer = json!({ "text": WORDS }).to_string();
                let answer = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{answer}",
                    answer.len()
                );
                let _ = tcp.write_all(answer.as_bytes()).await;
            });
        }
    });
    (port, asked)
}

/// `--dev`, with the provider `whisper` (OpenAI's, on the fake) and, when `on`, speech to text by
/// it: the state, the fake's requests.
async fn speaking(
    dir: &std::path::Path,
    on: bool,
) -> (AppState, Arc<Mutex<Vec<(String, Vec<u8>)>>>) {
    let (port, asked) = fake_openai().await;
    let mut state = crate::lease::tests::dev_state(dir).await;
    state.runs = Arc::new(Runs::new(Some(Arc::new(At(port))), Spawner::InProcess));
    state
        .keys
        .put_provider_key("whisper", Secret::new(b"sk-fake-speech".to_vec()))
        .await
        .unwrap();
    let settings = Settings {
        kind: "openai".into(),
        model: "gpt-6.2-sol".into(),
        base_url: format!("http://127.0.0.1:{port}/v1"),
        roles: Vec::new(),
        run_tokens: salsa_control::providers::DEFAULT_RUN_TOKENS,
        ca_certificates: String::new(),
    };
    state
        .db
        .run(move |s| {
            s.put_provider("whisper", &settings, true, &Precondition::Absent, "dev", 1)?
                .map_err(|r| anyhow::anyhow!("{r:?}"))?;
            if on {
                s.put_speech(Some(("whisper", None)), None, "dev", 1)?
                    .map_err(|r| anyhow::anyhow!("{r:?}"))?;
            }
            Ok(())
        })
        .await
        .unwrap();
    (state, asked)
}

/// A clip: WebM's magic, the mark, and `len` bytes in all.
fn clip(len: usize) -> Vec<u8> {
    let mut clip = b"\x1aE\xdf\xa3".to_vec();
    while clip.len() < len {
        clip.extend_from_slice(MARK);
    }
    clip.truncate(len);
    clip
}

/// `method path` through the router as `--dev`'s browser: the status and the JSON answer.
async fn call(
    state: &AppState,
    method: &str,
    path: &str,
    media: &str,
    body: Vec<u8>,
) -> (StatusCode, Value) {
    let request = axum::http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", crate::lease::tests::DEV_HOST)
        .header("content-type", media)
        .body(Body::from(body))
        .unwrap();
    let answer = crate::http::router(state.clone())
        .oneshot(request)
        .await
        .unwrap();
    let status = answer.status();
    let bytes = http_body_util::BodyExt::collect(answer.into_body())
        .await
        .unwrap()
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn transcribe(state: &AppState, media: &str, body: Vec<u8>) -> (StatusCode, Value) {
    call(state, "POST", "/api/v1/speech/transcriptions", media, body).await
}

/// Every file under `dir`, as bytes: the store (its WAL too), the recordings, the audit's files.
fn every_file(dir: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for entry in std::fs::read_dir(&d).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                todo.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                found.push((path, bytes));
            }
        }
    }
    found
}

/// The files under `dir` that hold `needle`.
fn holding(dir: &std::path::Path, needle: &[u8]) -> Vec<std::path::PathBuf> {
    every_file(dir)
        .into_iter()
        .filter(|(_, bytes)| bytes.windows(needle.len()).any(|w| w == needle))
        .map(|(path, _)| path)
        .collect()
}

#[tokio::test]
async fn a_clip_is_transcribed_and_kept_nowhere_and_only_the_message_sent_is() {
    let (logs, _guard) = crate::testlog::Logs::capture();
    let dir = tempfile::tempdir().unwrap();
    let (state, asked) = speaking(dir.path(), true).await;
    // The person may speak: provider_list says so.
    let (status, listed) = call(&state, "GET", "/api/v1/providers", "", Vec::new()).await;
    assert_eq!((status, &listed["speech"]), (StatusCode::OK, &json!(true)));

    let said = clip(64 * 1024);
    let (status, answer) = transcribe(&state, "audio/webm;codecs=opus", said.clone()).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({"text": WORDS, "trouble": null}));
    // The clip went to OpenAI's transcription endpoint, whole, with the key and the model.
    let got = asked.lock().unwrap().clone();
    assert_eq!(got.len(), 1);
    let (head, body) = &got[0];
    assert!(
        head.starts_with("POST /v1/audio/transcriptions HTTP/1.1"),
        "{head}"
    );
    assert!(
        head.contains("authorization: Bearer sk-fake-speech"),
        "{head}"
    );
    assert!(
        head.contains("content-type: multipart/form-data; boundary="),
        "{head}"
    );
    assert!(body.windows(said.len()).any(|w| w == said));
    assert!(String::from_utf8_lossy(body).contains("gpt-4o-transcribe"));

    // Neither the clip nor its words are in the store, the recordings or the audit's files, nor
    // in the log, which says that it was transcribed.
    let state_dir = dir.path().join("state");
    assert_eq!(holding(&state_dir, MARK), Vec::<std::path::PathBuf>::new());
    assert_eq!(
        holding(&state_dir, WORDS.as_bytes()),
        Vec::<std::path::PathBuf>::new()
    );
    let text = logs.text();
    assert_eq!(logs.count("speech transcribed"), 1, "{text}");
    assert!(!text.contains("CLIP-ONLY"), "{text}");
    assert!(!text.contains("zebra-quartz"), "{text}");

    // The person sends the words, edited, to their run: the message is kept, as any is.
    let run = state
        .runs
        .started_for_test(
            &state,
            "dev",
            crate::runs::Spec {
                task: "Tidy tmp".into(),
                target: "dev-ssh".into(),
                desktop: false,
                about: String::new(),
                also: Vec::new(),
                provider: "whisper".into(),
                kind: "openai".into(),
                model: "gpt-6.2-sol".into(),
                budget: 1000,
                skill: None,
                guide: None,
            },
            crate::runs::State::Asking,
        )
        .await;
    let message = format!("{WORDS}, please");
    let (status, answer) = call(
        &state,
        "POST",
        &format!("/api/v1/runs/{}/messages", run.id),
        "application/json",
        json!({ "text": message }).to_string().into_bytes(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let deadline = Instant::now() + Duration::from_secs(20);
    while holding(&state_dir, message.as_bytes()).is_empty() {
        assert!(Instant::now() < deadline, "the message isn't kept");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(holding(&state_dir, MARK), Vec::<std::path::PathBuf>::new());
    assert!(!logs.text().contains("CLIP-ONLY"));
}

#[tokio::test]
async fn a_clip_over_the_limit_or_not_audio_or_unasked_for_never_reaches_the_provider() {
    let dir = tempfile::tempdir().unwrap();
    let (state, asked) = speaking(dir.path(), true).await;
    // Over two minutes' bytes: refused, in plain words.
    let (status, answer) = transcribe(&state, "audio/webm", clip(MAX_CLIP + 1)).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{answer}");
    assert_eq!(
        answer["detail"],
        "a clip may be at most 2 minutes (2 MiB), and this one is longer: say it in parts"
    );
    // Not audio, or nothing recorded.
    let (status, answer) = transcribe(&state, "text/plain", clip(1000)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert!(
        answer["detail"].as_str().unwrap().contains("must be audio"),
        "{answer}"
    );
    let (status, answer) = transcribe(&state, "audio/mp4", Vec::new()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert!(
        asked.lock().unwrap().is_empty(),
        "nothing reached the provider"
    );
    // The most a clip may be is taken.
    let (status, answer) = transcribe(&state, "audio/mp4", clip(MAX_CLIP)).await;
    assert_eq!((status, &answer["text"]), (StatusCode::OK, &json!(WORDS)));
    // Past the rate: refused, saying when to try again.
    for _ in 1..PER_MINUTE {
        assert_eq!(
            transcribe(&state, "audio/ogg", clip(100)).await.0,
            StatusCode::OK
        );
    }
    let (status, answer) = transcribe(&state, "audio/ogg", clip(100)).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{answer}");
    assert!(
        answer["detail"]
            .as_str()
            .unwrap()
            .contains("10 clips a minute"),
        "{answer}"
    );
    assert_eq!(asked.lock().unwrap().len(), PER_MINUTE as usize);
}

#[tokio::test]
async fn with_speech_off_there_is_no_microphone_and_no_transcription() {
    let dir = tempfile::tempdir().unwrap();
    let (state, asked) = speaking(dir.path(), false).await;
    let (_, listed) = call(&state, "GET", "/api/v1/providers", "", Vec::new()).await;
    assert_eq!(listed["speech"], false, "{listed}");
    let (status, answer) = transcribe(&state, "audio/webm", clip(1000)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert!(
        answer["detail"]
            .as_str()
            .unwrap()
            .contains("isn't set up for you"),
        "{answer}"
    );
    assert!(asked.lock().unwrap().is_empty());
    // An admin turns it on: the tag they read names it off.
    let (status, got) = call(&state, "GET", "/api/v1/admin/speech", "", Vec::new()).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["provider"], Value::Null);
    let put = |body: Value, tag: String| {
        let state = state.clone();
        async move {
            let request = axum::http::Request::put("/api/v1/admin/speech")
                .header("host", crate::lease::tests::DEV_HOST)
                .header("content-type", "application/json")
                .header("if-match", tag)
                .body(Body::from(body.to_string()))
                .unwrap();
            let answer = crate::http::router(state).oneshot(request).await.unwrap();
            let status = answer.status();
            let bytes = http_body_util::BodyExt::collect(answer.into_body())
                .await
                .unwrap()
                .to_bytes();
            (status, serde_json::from_slice::<Value>(&bytes).unwrap())
        }
    };
    let tag = got["etag"].as_str().unwrap().to_owned();
    let (status, answer) = put(json!({"provider": "nope"}), tag.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    let (status, set) = put(json!({"provider": "whisper"}), tag.clone()).await;
    assert_eq!(status, StatusCode::OK, "{set}");
    assert_eq!(
        (&set["provider"], &set["model"]),
        (&json!("whisper"), &json!("gpt-4o-transcribe"))
    );
    // There is nothing to create: it is always set, on or off.
    let request = axum::http::Request::put("/api/v1/admin/speech")
        .header("host", crate::lease::tests::DEV_HOST)
        .header("content-type", "application/json")
        .header("if-none-match", "*")
        .body(Body::from(json!({"provider": null}).to_string()))
        .unwrap();
    let answer = crate::http::router(state.clone())
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(answer.status(), StatusCode::PRECONDITION_FAILED);
    // The tag read before is stale now.
    let (status, _) = put(json!({"provider": null}), tag).await;
    assert_eq!(status, StatusCode::PRECONDITION_FAILED);
    let (_, listed) = call(&state, "GET", "/api/v1/providers", "", Vec::new()).await;
    assert_eq!(listed["speech"], true, "{listed}");
    assert_eq!(
        transcribe(&state, "audio/webm", clip(1000)).await.0,
        StatusCode::OK
    );
}
