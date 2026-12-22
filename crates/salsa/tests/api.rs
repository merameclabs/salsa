//! The agent API (`/api/v1`) against a real `salsa serve --dev` and a test sshd, as the
//! dev principal.

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{Env, STEP};
use serde_json::Value;

/// `METHOD path` as `--dev`'s dev principal, with a token and a proof from its agent file:
/// the status and the JSON body (null if empty).
async fn api(env: &Env, method: &str, path: &str, body: Option<&str>) -> (u16, Value) {
    try_api(&env.url, &env.state, method, path, body)
        .await
        .unwrap()
}

/// [`api`] on the server at `url` with the state directory `state`, or why it got no answer.
async fn try_api(
    url: &str,
    state: &Path,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Result<(u16, Value), String> {
    let full = format!("{}{path}", url.trim_end_matches('/'));
    let auth = salsa_dev::agent::auth_headers(&state.join("dev-agent.json"), method, &full)
        .await
        .map_err(|e| e.to_string())?;
    let mut headers: Vec<(&str, &str)> =
        auth.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
    headers.push(("Content-Type", "application/json"));
    let (status, bytes) =
        salsa_dev::client::http_request(url, method, path, &headers, body.map(str::as_bytes), true)
            .await
            .map_err(|e| e.to_string())?;
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).map_err(|e| e.to_string())?
    };
    Ok((status, json))
}

/// Waits until the server has `n` adapters.
async fn adapters_become(env: &Env, n: usize) {
    let start = Instant::now();
    while env.adapters().len() != n {
        assert!(
            start.elapsed() < STEP,
            "{} adapters, want {n}",
            env.adapters().len()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn api_open_key_is_idempotent() {
    let env = std::sync::Arc::new(Env::start());
    let open = r#"{"target":"dev-ssh","open_key":"agent:1"}"#;

    // 10 concurrent opens with one key: one adapter, one handle, one of them new.
    let tasks: Vec<_> = (0..10)
        .map(|_| {
            let env = env.clone();
            tokio::spawn(async move { api(&env, "POST", "/api/v1/sessions", Some(open)).await })
        })
        .collect();
    let mut replies = Vec::new();
    for task in tasks {
        replies.push(task.await.unwrap());
    }
    let handle = replies[0].1["handle"].as_str().unwrap().to_owned();
    assert!(handle.len() == 27 && handle.starts_with("sh-"), "{handle}");
    for (status, body) in &replies {
        assert_eq!(body["handle"], handle.as_str(), "{body}");
        assert_eq!(body["target"], "dev-ssh");
        assert_eq!(body["open_key"], "agent:1");
        assert_eq!(*status == 201, body["created"] == true, "{status} {body}");
    }
    let created = replies.iter().filter(|(s, _)| *s == 201).count();
    assert_eq!(created, 1, "{replies:?}");
    assert_eq!(env.adapters().len(), 1);

    // The key with another target is refused, and starts nothing.
    let (status, body) = api(
        &env,
        "POST",
        "/api/v1/sessions",
        Some(r#"{"target":"closed-port","open_key":"agent:1"}"#),
    )
    .await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"]["code"], "precondition_failed");
    assert_eq!(env.adapters().len(), 1);

    // A job runs on the session.
    let (status, body) = api(
        &env,
        "POST",
        &format!("/api/v1/sessions/{handle}/jobs"),
        Some(r#"{"cmd":"echo hi; exit 3"}"#),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    assert_eq!(body["status"], "exited");
    assert_eq!(body["exit_code"], 3);
    assert_eq!(body["head"], "hi\n");

    // Once the session has ended, the key opens a new one.
    let (status, _) = api(&env, "DELETE", &format!("/api/v1/sessions/{handle}"), None).await;
    assert_eq!(status, 204);
    adapters_become(&env, 0).await;
    let (status, body) = api(&env, "POST", "/api/v1/sessions", Some(open)).await;
    assert_eq!(status, 201, "{body}");
    assert_ne!(body["handle"], handle.as_str());
    assert_eq!(body["created"], true);
    adapters_become(&env, 1).await;
    let (status, body) = api(&env, "GET", "/api/v1/sessions", None).await;
    assert_eq!(status, 200);
    assert_eq!(body["sessions"].as_array().unwrap().len(), 1, "{body}");
}

/// Edge-restart survival (`agent::kept`): kill -9 of the edge leaves an agent's ssh session to
/// the edge started in its place. Its handle answers there, on the same adapter; the job it
/// started goes on, its output whole; the answer to a request the dead edge sent, which the
/// adapter gives after the kill, isn't taken for one to the new edge; and new jobs run.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_session_and_its_jobs_survive_kill_9_of_the_edge() {
    let env = Env::start();
    let (status, body) = api(
        &env,
        "POST",
        "/api/v1/sessions",
        Some(r#"{"target":"dev-ssh"}"#),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    let handle = body["handle"].as_str().unwrap().to_owned();
    let jobs = format!("/api/v1/sessions/{handle}/jobs");
    let run = |cmd: &str, yield_ms: u64| {
        serde_json::json!({"cmd": cmd, "yield_ms": yield_ms}).to_string()
    };
    // The dead edge's first request to the adapter, which it waits on when it dies: the adapter
    // answers it after the kill, when its job ends.
    let (url, state, path) = (env.url.clone(), env.state.clone(), jobs.clone());
    tokio::spawn(async move {
        let first = run("sleep 5; echo first", 30_000);
        let _ = try_api(&url, &state, "POST", &path, Some(&first)).await;
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    // A job whose output streams across the kill.
    let (status, body) = api(
        &env,
        "POST",
        &jobs,
        Some(&run(
            "for i in $(seq 1 40); do echo line-$i; sleep 0.1; done",
            200,
        )),
    )
    .await;
    assert_eq!(
        (status, body["status"].as_str()),
        (201, Some("running")),
        "{body}"
    );
    let lines = body["job"].as_str().unwrap().to_owned();
    let adapter = env.adapter();
    let edge = env.kill_edge();

    // The next call answers once the new edge serves (and has written its dev principal's key).
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match try_api(&env.url, &env.state, "GET", "/api/v1/sessions", None).await {
            Ok((200, body)) => {
                assert_eq!(body["sessions"][0]["handle"], handle.as_str(), "{body}");
                break;
            }
            other => {
                assert!(
                    Instant::now() < deadline,
                    "no answer within 20 s: {other:?}"
                );
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
    let edges = salsa_dev::bench::children_of(env.server.id(), "edge");
    assert!(
        edges.len() == 1 && edges[0] != edge,
        "another edge serves: {edges:?}"
    );
    // The new edge's first request waits while the adapter answers the dead edge's: it gets its
    // own answer.
    let (status, body) = api(
        &env,
        "POST",
        &jobs,
        Some(&run("sleep 7; echo second", 30_000)),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    assert_eq!(
        (body["status"].as_str(), body["head"].as_str()),
        (Some("exited"), Some("second\n")),
        "the dead edge's answer was taken for another: {body}"
    );
    let (status, body) = api(&env, "POST", &jobs, Some(&run("echo after", 5000))).await;
    assert_eq!(status, 201, "{body}");
    assert_eq!(body["head"], "after\n", "{body}");
    // The job that streamed across the kill ran to its end, and its output is whole.
    let (status, body) = api(
        &env,
        "POST",
        &format!("{jobs}/{lines}"),
        Some(r#"{"yield_ms":10000}"#),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["status"], "exited", "{body}");
    let want: String = (1..=40).map(|i| format!("line-{i}\n")).collect();
    assert_eq!(body["head"], want.as_str(), "{body}");
    assert_eq!(
        env.adapters(),
        [adapter],
        "the same adapter runs the session"
    );
    // It ends as any other: a close.
    let (status, _) = api(&env, "DELETE", &format!("/api/v1/sessions/{handle}"), None).await;
    assert_eq!(status, 204);
    adapters_become(&env, 0).await;
}

/// The highest `tick-N` the watcher's screen shows.
fn last_tick(term: &mut salsa_dev::term::Term) -> u64 {
    term.text()
        .lines()
        .filter_map(|l| l.trim().strip_prefix("tick-")?.parse().ok())
        .max()
        .unwrap_or(0)
}

/// Edge-restart survival (`hub::kept`, the lease in `agent::kept`): a person who watches an
/// agent's tty job (its watch session, joined by `HANDLE/JOB`) and took the session over before
/// kill -9 of the edge resumes the same watch session on the edge started in its place, as a
/// terminal page resumes its session: on the same adapter, from the last diff it applied, the
/// job's output going on reaching it. The take-over goes on too: the agent is still refused, and
/// the person's keys reach the job, whose end ends the watch; the hand-back gives the agent its
/// session back.
#[tokio::test(flavor = "multi_thread")]
async fn a_tty_job_s_watcher_resumes_its_watch_across_kill_9_of_the_edge() {
    use salsa_dev::term::Term;
    use salsa_proto::control::Role;
    let env = Env::start();
    let (status, body) = api(
        &env,
        "POST",
        "/api/v1/sessions",
        Some(r#"{"target":"dev-ssh"}"#),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    let handle = body["handle"].as_str().unwrap().to_owned();
    let jobs = format!("/api/v1/sessions/{handle}/jobs");
    // A tty job that ticks until a person types a line into it.
    let stop = format!(
        "/tmp/salsa-watch-kept-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let cmd = format!(
        "(i=0; while [ ! -e {stop} ]; do i=$((i+1)); echo tick-$i; sleep 0.2; done; echo ticked-out) & \
         read l; echo got-$l; touch {stop}; wait; rm -f {stop}"
    );
    let (status, body) = api(
        &env,
        "POST",
        &jobs,
        Some(&serde_json::json!({"cmd": cmd, "tty": true, "yield_ms": 200}).to_string()),
    )
    .await;
    assert_eq!(
        (status, body["status"].as_str()),
        (201, Some("running")),
        "{body}"
    );
    let job = body["job"].as_str().unwrap().to_owned();
    let watch = format!("{handle}/{job}");
    let mut watcher = Term::join(&env.swp, true, &watch).await.unwrap();
    assert_eq!(watcher.session_id, watch);
    watcher.wait_for(STEP, |t| last_tick(t) >= 3).await.unwrap();
    let viewer = watcher.viewer_id.clone();
    // The person takes the session over in the watch.
    let lease = format!("/me/agent-sessions/{handle}/lease");
    let take = serde_json::json!({"op": "take_over", "viewer": viewer});
    let (status, body) = as_dev(&env, "POST", &lease, Some(&take), &[])
        .await
        .unwrap();
    assert_eq!(
        (status, body["lease"]["state"].as_str()),
        (200, Some("person")),
        "{body}"
    );
    watcher
        .wait_for(STEP, |t| t.role == Role::Controller)
        .await
        .unwrap();
    // The agent's session's adapter, and the watch session's.
    let mut adapters = env.adapters();
    adapters.sort_unstable();
    assert_eq!(adapters.len(), 2, "{adapters:?}");
    let edge = env.kill_edge();
    let mut carried = Some(watcher.drop_connection());
    // The page's backoff: it resumes once the new edge serves.
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut watcher = loop {
        let (model, last_seq) = match carried.take() {
            Some((model, last_seq)) => (Some(model), last_seq),
            None => (None, 0),
        };
        match Term::resume(&env.swp, true, &watch, &viewer, last_seq, model).await {
            Ok(term) => break term,
            Err(e) => {
                assert!(Instant::now() < deadline, "no resume within 20 s: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    };
    let edges = salsa_dev::bench::children_of(env.server.id(), "edge");
    assert!(
        edges.len() == 1 && edges[0] != edge,
        "another edge serves: {edges:?}"
    );
    let mut now = env.adapters();
    now.sort_unstable();
    assert_eq!(now, adapters, "the same adapters run both sessions");
    assert_eq!(watcher.role, Role::Controller, "the take-over goes on");
    // The job goes on reaching the watcher.
    let seen = last_tick(&mut watcher);
    watcher
        .wait_for(STEP, |t| last_tick(t) >= seen + 5)
        .await
        .unwrap();
    // The agent is still refused while the person holds its session.
    let echo = serde_json::json!({"cmd": "echo after", "yield_ms": 5000}).to_string();
    let (status, body) = api(&env, "POST", &jobs, Some(&echo)).await;
    assert_eq!(
        (status, body["error"]["code"].as_str()),
        (403, Some("control_revoked")),
        "{body}"
    );
    // The person's keys reach the job; its end ends the watch.
    watcher.type_text("hello\r").await.unwrap();
    watcher.wait_text("got-hello", STEP).await.unwrap();
    watcher.wait_text("ticked-out", STEP).await.unwrap();
    watcher.wait_closed(STEP).await.unwrap();
    // The hand-back gives the agent its session.
    let back = serde_json::json!({"op": "hand_back"});
    let (status, body) = as_dev(&env, "POST", &lease, Some(&back), &[])
        .await
        .unwrap();
    assert_eq!(
        (status, body["lease"]["state"].as_str()),
        (200, Some("agent")),
        "{body}"
    );
    let (status, body) = api(&env, "POST", &jobs, Some(&echo)).await;
    assert_eq!(
        (status, body["head"].as_str()),
        (201, Some("after\n")),
        "{body}"
    );
    let (status, _) = api(&env, "DELETE", &format!("/api/v1/sessions/{handle}"), None).await;
    assert_eq!(status, 204);
    adapters_become(&env, 0).await;
}

/// `METHOD path` under `/api/v1` as `--dev`'s user, as the app's own page sends it (no sign-in):
/// the status and the JSON body, or why no answer came.
async fn as_dev(
    env: &Env,
    method: &str,
    path: &str,
    body: Option<&Value>,
    extra: &[(&str, &str)],
) -> Result<(u16, Value), String> {
    let mut headers = vec![
        ("sec-fetch-site", "same-origin"),
        ("content-type", "application/json"),
    ];
    headers.extend_from_slice(extra);
    let body = body.map(Value::to_string);
    let (status, bytes) = salsa_dev::client::http_request(
        &env.url,
        method,
        &format!("/api/v1{path}"),
        &headers,
        body.as_deref().map(str::as_bytes),
        true,
    )
    .await
    .map_err(|e| e.to_string())?;
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Ok((status, json))
}

/// A fake LLM provider on the Messages API: its answer to a request is the `n`th of `turns`, `n`
/// being how many answers of the model's the request's conversation holds already, so that the
/// same request sent again gets the same answer. The answer to the request whose turn is `hold`
/// waits until `release` says so. What it was asked: each request's body.
async fn fake_provider(
    turns: Vec<Value>,
    hold: usize,
    release: tokio::sync::watch::Receiver<bool>,
) -> (u16, std::sync::Arc<std::sync::Mutex<Vec<Value>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let kept = asked.clone();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            let (turns, kept, mut release) = (turns.clone(), kept.clone(), release.clone());
            tokio::spawn(async move {
                // The head, then the body its Content-Length says.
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
                let body: Value = serde_json::from_slice(&got[head_len..]).unwrap();
                let turn = body["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|m| m["role"] == "assistant")
                    .count();
                kept.lock().unwrap().push(body);
                if turn == hold {
                    let _ = release.wait_for(|go| *go).await;
                }
                let answer = turns[turn].to_string();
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

/// A run's events, once the server answers (it may be between edges).
async fn run_events(env: &Env, run: &str) -> Vec<Value> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match as_dev(env, "GET", &format!("/runs/{run}/events"), None, &[]).await {
            Ok((200, body)) => return body["events"].as_array().unwrap().clone(),
            other => {
                assert!(
                    Instant::now() < deadline,
                    "no events within 30 s: {other:?}"
                );
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
}

/// Waits until the run's events hold one that `found` finds: all of them, then.
async fn run_events_until(env: &Env, run: &str, found: impl Fn(&Value) -> bool) -> Vec<Value> {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let events = run_events(env, run).await;
        if events.iter().any(&found) {
            return events;
        }
        assert!(
            Instant::now() < deadline,
            "not within 60 s; the events: {events:#?}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Waits until the fake provider has been asked `n` requests: them, then.
async fn asked_until(asked: &std::sync::Mutex<Vec<Value>>, n: usize) -> Vec<Value> {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let got = asked.lock().unwrap().clone();
        if got.len() >= n {
            return got;
        }
        assert!(
            Instant::now() < deadline,
            "{} requests, want {n}",
            got.len()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// An agent run's runner survives an edge restart: a run on the fake provider goes on across two
/// kills -9 of its edge on the same runner, with no `resumed` event and no step twice (one
/// `open`, one session). Killed during a command's call, that call alone is answered interrupted;
/// killed while the model thinks, the provider is asked the same request again and nothing is
/// lost.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_run_goes_on_across_kill_9_of_its_edge_on_the_same_runner() {
    let env = Env::start();
    let answer = |content: Value, stop: &str| {
        serde_json::json!({"id": "msg", "type": "message", "role": "assistant",
            "content": content, "stop_reason": stop,
            "usage": {"input_tokens": 10, "output_tokens": 2}})
    };
    let shell = |id: &str, command: &str| serde_json::json!({"type": "tool_use", "id": id, "name": "shell", "input": {"command": command}});
    let turns = vec![
        answer(
            serde_json::json!([{"type": "text", "text": "I run them."}, shell("toolu_a", "sleep 8; echo A-DONE")]),
            "tool_use",
        ),
        answer(
            serde_json::json!([shell("toolu_b", "echo B-DONE")]),
            "tool_use",
        ),
        answer(
            serde_json::json!([{"type": "tool_use", "id": "toolu_d", "name": "task_done", "input": {"summary": "Both ran."}}]),
            "tool_use",
        ),
    ];
    let (release, held) = tokio::sync::watch::channel(false);
    let (port, asked) = fake_provider(turns, 1, held).await;
    let provider = serde_json::json!({"kind": "anthropic", "model": "claude-opus-5-5",
        "base_url": format!("http://127.0.0.1:{port}"), "roles": [], "run_tokens": 2_000_000,
        "key": "sk-fake"});
    let (status, body) = as_dev(
        &env,
        "PUT",
        "/admin/providers/fake",
        Some(&provider),
        &[("if-none-match", "*")],
    )
    .await
    .unwrap();
    assert!(matches!(status, 200 | 201), "{status} {body}");
    let start =
        serde_json::json!({"provider": "fake", "target": "dev-ssh", "task": "Print A, then B"});
    let (status, body) = as_dev(&env, "POST", "/runs", Some(&start), &[])
        .await
        .unwrap();
    assert_eq!(status, 201, "{body}");
    let run = body["id"].as_str().unwrap().to_owned();
    let runners = || salsa_dev::bench::children_of(env.server.id(), "agent-run");
    let runner = {
        let deadline = Instant::now() + STEP;
        loop {
            if let [pid] = runners()[..] {
                break pid;
            }
            assert!(Instant::now() < deadline, "no runner: {:?}", runners());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };

    // Killed while the command sleeps: its call is cut.
    run_events_until(&env, &run, |e| {
        e["kind"] == "action" && e["text"].as_str().is_some_and(|t| t.contains("sleep 8"))
    })
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    env.kill_edge();
    // The model is asked its next turn, and thinks: it heard the cut call interrupted.
    let got = asked_until(&asked, 2).await;
    let results = got[1]["messages"].as_array().unwrap().last().unwrap()["content"].clone();
    assert_eq!(results[0]["tool_use_id"], "toolu_a", "{results}");
    assert_eq!(results[0]["is_error"], true, "{results}");
    let said = results[0]["content"][0]["text"].as_str().unwrap();
    assert!(said.starts_with("Not known: Salsa restarted"), "{said}");
    assert_eq!(runners(), [runner], "the same runner asks");
    // Killed while it thinks: the same request again, from the edge started in its place.
    env.kill_edge();
    let got = asked_until(&asked, 3).await;
    assert_eq!(got[2], got[1], "the same request, in full");
    assert_eq!(runners(), [runner], "the same runner asks");
    release.send(true).unwrap();

    let events = run_events_until(&env, &run, |e| e["kind"] == "ended").await;
    let ended = events.last().unwrap();
    assert_eq!(ended["detail"]["state"], "done", "{events:#?}");
    let kinds: Vec<&str> = events.iter().filter_map(|e| e["kind"].as_str()).collect();
    assert!(!kinds.contains(&"resumed"), "{events:#?}");
    let count = |kind: &str| kinds.iter().filter(|k| **k == kind).count();
    assert_eq!(count("session"), 1, "one session: {events:#?}");
    let opens = events
        .iter()
        .filter(|e| {
            e["kind"] == "action" && e["text"].as_str().is_some_and(|t| t.starts_with("open"))
        })
        .count();
    assert_eq!(opens, 1, "one open: {events:#?}");
    // Each request but the one sent again was asked once; B ran once, and the model heard it.
    let got = asked.lock().unwrap().clone();
    assert_eq!(got.len(), 4, "{got:#?}");
    let last = got[3]["messages"].as_array().unwrap().last().unwrap()["content"][0].clone();
    assert_eq!(last["tool_use_id"], "toolu_b", "{last}");
    assert!(last.to_string().contains("B-DONE"), "{last}");
}
