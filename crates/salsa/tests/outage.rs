//! The outage model (`docs/design/reliability-and-scale.md` §2) against a real `salsa serve
//! --dev`: the store's kill log lost, with T compressed to 5 s.

mod common;

use std::time::{Duration, Instant};

use common::{Env, STEP, gone_within, refused};
use salsa_dev::term::{Received, Term};
use salsa_proto::control::CloseReason;
use salsa_proto::terminal::NoticeAction;
use serde_json::Value;

/// T, in seconds: the least `[outage] stale_after_s` takes.
const T: u64 = 5;

/// `METHOD path` as `--dev`'s dev principal: the status and the JSON body (null if empty).
async fn api(env: &Env, method: &str, path: &str, body: Option<&str>) -> (u16, Value) {
    let url = format!("{}{path}", env.url.trim_end_matches('/'));
    let auth = salsa_dev::agent::auth_headers(&env.state.join("dev-agent.json"), method, &url)
        .await
        .unwrap();
    let mut headers: Vec<(&str, &str)> =
        auth.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
    headers.push(("Content-Type", "application/json"));
    let (status, bytes) = salsa_dev::client::http_request(
        &env.url,
        method,
        path,
        &headers,
        body.map(str::as_bytes),
        true,
    )
    .await
    .unwrap();
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, json)
}

/// Runs `sql` on the server's store behind its back, as someone with the file would.
fn store(env: &Env, sql: &str) {
    let conn = rusqlite::Connection::open(env.state.join("salsa.db")).unwrap();
    conn.busy_timeout(Duration::from_secs(5)).unwrap();
    conn.execute_batch(sql).unwrap();
}

/// Waits up to `limit` for the outage model's state to satisfy `want`: the state.
async fn outage(env: &Env, what: &str, limit: Duration, want: impl Fn(&Value) -> bool) -> Value {
    let start = Instant::now();
    loop {
        let state = env.get_json("/api/dev/outage").await;
        if want(&state) {
            return state;
        }
        assert!(
            start.elapsed() < limit,
            "{what}: not within {limit:?}: {state}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Runs `work` while `term` goes on reading its connection, as a page does: a connection that
/// answers no `Ping` for seconds is closed by the server. Neither is cancelled part-way.
async fn during<T>(term: &mut Term, work: impl Future<Output = T>) -> T {
    let mut work = Box::pin(work);
    loop {
        if let Ok(out) = tokio::time::timeout(Duration::from_millis(20), &mut work).await {
            return out;
        }
        term.pump(Duration::from_millis(10)).await.unwrap();
    }
}

/// Whether `term` has been told its input is frozen, and not since that it resumed.
fn locked(term: &Term) -> bool {
    term.received
        .iter()
        .rev()
        .find_map(|r| match r {
            Received::Notice(n) if n.kind == "locking" => Some(n.action == NoticeAction::Blocked),
            _ => None,
        })
        .unwrap_or(false)
}

/// The store's kill log lost, with T compressed (the card's gate highlight, "control killed", in
/// the terms of a node that is its own control: what it loses is its reading of the store). While
/// the log can't be read, the node's view of its revocations ages. Before T everything goes on:
/// launches, joins, resumes, an agent's calls. At T the node is fenced (no launch, resume or
/// join), and `locking: fail_closed` freezes a person's input and refuses an agent's calls. At 2T
/// every session ends, `store_lost`. When the log is read again, the fence lifts.
#[tokio::test]
async fn a_node_that_loses_the_kill_log_is_fenced_freezes_and_ends() {
    let env = Env::start_with_config(&format!(
        "[outage]\nlocking = \"fail_closed\"\nstale_after_s = {T}\nlease_s = 600\n\n"
    ));
    let state = env.get_json("/api/dev/outage").await;
    assert_eq!(state["locking"], "fail_closed", "{state}");
    assert_eq!(state["stale_after_s"], T, "{state}");
    assert_eq!(state["lease_s"], 600, "{state}");
    assert_eq!(state["fenced"], false, "{state}");
    assert!(state["stale_ms"].as_u64().unwrap() < 1000, "{state}");

    // A person's session with a second viewer, and an agent's.
    let mut a = env.shell().await;
    let session = a.session_id.clone();
    let adapter = env.adapter();
    let mut b = Term::join(&env.swp, true, &session).await.unwrap();
    b.pump(Duration::from_millis(100)).await.unwrap();
    let viewer_b = b.viewer_id.clone();
    let open = r#"{"target":"dev-ssh"}"#;
    let (status, body) = api(&env, "POST", "/api/v1/sessions", Some(open)).await;
    assert_eq!(status, 201, "{body}");
    let handle = body["handle"].as_str().unwrap().to_owned();
    let job = format!("/api/v1/sessions/{handle}/jobs");

    // 1. The kill log goes: no reading of it succeeds, and the view ages.
    store(&env, "ALTER TABLE kills RENAME TO kills_gone");
    let lost = Instant::now();
    let ageing = outage(&env, "the view ages", STEP, |s| {
        s["stale_ms"].as_u64().unwrap() >= 1000
    });
    during(&mut a, ageing).await;
    // Before T everything goes on: a join, a resume, a launch, an agent's call.
    let c = Term::join(&env.swp, true, &session).await;
    let (_, b_seq) = b.drop_connection();
    let b = Term::resume(&env.swp, true, &session, &viewer_b, b_seq, None).await;
    let d = Term::open(&env.swp, true, "dev-ssh", 80, 24).await;
    let call = api(&env, "POST", &job, Some(r#"{"cmd":"echo before"}"#)).await;
    let state = env.get_json("/api/dev/outage").await;
    let (c, b, d) = if state["fenced"] == false {
        assert_eq!(call.0, 201, "an agent's call before T: {}", call.1);
        (
            Some(c.expect("a join before T")),
            Some(b.expect("a resume before T")),
            Some(d.expect("a launch before T").0),
        )
    } else {
        // The machine stopped for seconds between the loss and here (its host does): T passed,
        // and the half of the test before T has nothing to say. What was let in before the
        // fence is kept, and the rest of the test goes on with it.
        eprintln!("fenced before the join was tried: {state}");
        (c.ok(), b.ok(), d.ok().map(|d| d.0))
    };
    let adapters = 2 + usize::from(d.is_some());
    assert_eq!(env.adapters().len(), adapters, "a's, the agent's and d's");
    // The viewer whose resume is refused at T: c's, or b's where c never joined (b's page is
    // gone then, and its resume was refused).
    let (viewer, seq) = match (c, &b) {
        (Some(mut c), _) => {
            c.pump(Duration::from_millis(100)).await.unwrap();
            let viewer = c.viewer_id.clone();
            (viewer, c.drop_connection().1)
        }
        (None, None) => (viewer_b, b_seq),
        (None, Some(_)) => panic!("a join was refused and a resume let in: {state}"),
    };

    // 2. At T: fenced. Nothing opens, joins or resumes; input is frozen; the agent acts on nothing.
    let fenced = outage(&env, "fenced", STEP, |s| s["fenced"] == true);
    let state = during(&mut a, fenced).await;
    assert!(
        lost.elapsed() >= Duration::from_secs(T - 1),
        "fenced {:?} after the log was lost, with T = {T} s: {state}",
        lost.elapsed()
    );
    assert_eq!(state["frozen"], true, "{state}");
    assert_eq!(
        refused(Term::join(&env.swp, true, &session).await),
        "gateway_fenced"
    );
    assert_eq!(
        refused(Term::resume(&env.swp, true, &session, &viewer, seq, None).await),
        "gateway_fenced"
    );
    assert_eq!(
        refused(Term::open(&env.swp, true, "dev-ssh", 80, 24).await),
        "gateway_fenced"
    );
    let (status, body) = api(&env, "POST", "/api/v1/sessions", Some(open)).await;
    assert_eq!(status, 503, "{body}");
    assert_eq!(body["error"]["code"], "target_unavailable", "{body}");
    assert_eq!(body["error"]["retryable"], true, "{body}");
    assert_eq!(
        env.adapters().len(),
        adapters,
        "a refused launch started an adapter"
    );
    a.wait_for(STEP, |t| locked(t)).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("typed");
    a.type_text(&format!("touch {}\r", marker.display()))
        .await
        .unwrap();
    a.pump(Duration::from_millis(400)).await.unwrap();
    assert!(!marker.exists(), "frozen input reached the shell");
    let (status, body) = api(&env, "POST", &job, Some(r#"{"cmd":"true"}"#)).await;
    assert_eq!(status, 503, "{body}");
    assert_eq!(body["error"]["code"], "target_unavailable", "{body}");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("revocations (the store's kill log)"),
        "{message}"
    );

    // 3. At 2T: every session ends, store_lost, and their adapters go.
    let closed = a.wait_closed(Duration::from_secs(2 * T + 5)).await.unwrap();
    assert_eq!(closed.reason, CloseReason::StoreLost);
    assert!(
        lost.elapsed() >= Duration::from_secs(2 * T - 1),
        "ended {:?} after the log was lost, with T = {T} s",
        lost.elapsed()
    );
    assert!(gone_within(adapter, STEP), "the adapter outlived the end");
    let start = Instant::now();
    while !env.adapters().is_empty() {
        assert!(
            start.elapsed() < STEP,
            "adapters left: {:?}",
            env.adapters()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!marker.exists(), "frozen input was written later");
    drop((b, d));

    // 4. The log is read again: the fence lifts, and a session opens and types.
    store(&env, "ALTER TABLE kills_gone RENAME TO kills");
    let state = outage(&env, "the fence lifted", STEP, |s| s["fenced"] == false).await;
    assert_eq!(state["frozen"], false, "{state}");
    let mut again = env.shell().await;
    again.type_text("echo back-$((40+2))\r").await.unwrap();
    again.wait_text("\nback-42\n", STEP).await.unwrap();
    assert!(!locked(&again));
    let (status, body) = api(&env, "POST", "/api/v1/sessions", Some(open)).await;
    assert_eq!(status, 201, "{body}");
}

/// The dev fault (`POST /api/dev/outage`): the node's view of the kill log is `stale_s` old and
/// no reading refreshes it, or with `None` readings count again. The state it answers.
async fn cut(env: &Env, stale_s: Option<u64>) -> Value {
    let body = serde_json::json!({ "stale_s": stale_s }).to_string();
    let (status, state) = api(env, "POST", "/api/dev/outage", Some(&body)).await;
    assert_eq!(status, 200, "{state}");
    state
}

/// `locking: lease`, the default, with the default T and lease (the view aged by the dev fault):
/// at T the node is fenced, and refuses launches and joins, but nothing is frozen: a person
/// types and an agent's call on its open session runs. At the lease every session ends,
/// `store_lost`. When readings count again, the fence lifts.
#[tokio::test]
async fn a_lease_node_s_sessions_run_on_while_it_is_fenced_and_end_at_the_lease() {
    let env = Env::start();
    let state = env.get_json("/api/dev/outage").await;
    assert_eq!(state["locking"], "lease", "{state}");
    assert_eq!(state["stale_after_s"], 300, "{state}");
    assert_eq!(state["lease_s"], 4 * 3600, "{state}");
    let mut a = env.shell().await;
    let session = a.session_id.clone();
    let open = r#"{"target":"dev-ssh"}"#;
    let (status, body) = api(&env, "POST", "/api/v1/sessions", Some(open)).await;
    assert_eq!(status, 201, "{body}");
    let handle = body["handle"].as_str().unwrap().to_owned();
    let job = format!("/api/v1/sessions/{handle}/jobs");

    // At T: fenced, with nothing frozen and nothing ending.
    let state = cut(&env, Some(300)).await;
    assert_eq!(
        (&state["fenced"], &state["frozen"], &state["ending"]),
        (&true.into(), &false.into(), &false.into()),
        "{state}"
    );
    assert_eq!(
        refused(Term::join(&env.swp, true, &session).await),
        "gateway_fenced"
    );
    assert_eq!(
        refused(Term::open(&env.swp, true, "dev-ssh", 80, 24).await),
        "gateway_fenced"
    );
    let (status, body) = api(&env, "POST", "/api/v1/sessions", Some(open)).await;
    assert_eq!(status, 503, "{body}");
    assert_eq!(body["error"]["code"], "target_unavailable", "{body}");
    // The sessions run on: a person types, and the agent's call on its open session runs.
    a.type_text("echo on-$((40+2))\r").await.unwrap();
    a.wait_text("\non-42\n", STEP).await.unwrap();
    assert!(!locked(&a), "`lease` froze a person's input");
    let (status, body) = api(&env, "POST", &job, Some(r#"{"cmd":"true"}"#)).await;
    assert_eq!(
        status, 201,
        "an agent's call while fenced under `lease`: {body}"
    );
    // A second short of the lease, still.
    let state = cut(&env, Some(4 * 3600 - 60)).await;
    assert_eq!(state["ending"], false, "{state}");
    a.type_text("echo still-$((40+2))\r").await.unwrap();
    a.wait_text("\nstill-42\n", STEP).await.unwrap();

    // At the lease: every session ends, store_lost.
    let state = cut(&env, Some(4 * 3600)).await;
    assert_eq!(state["ending"], true, "{state}");
    let closed = a.wait_closed(STEP).await.unwrap();
    assert_eq!(closed.reason, CloseReason::StoreLost);
    let start = Instant::now();
    while !env.adapters().is_empty() {
        assert!(
            start.elapsed() < STEP,
            "adapters left: {:?}",
            env.adapters()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (status, body) = api(&env, "POST", &job, Some(r#"{"cmd":"true"}"#)).await;
    assert_eq!(
        status, 410,
        "the agent's session went with the lease: {body}"
    );
    assert_eq!(body["error"]["code"], "session_expired", "{body}");

    // Readings count again: the fence lifts, and sessions open.
    cut(&env, None).await;
    let state = outage(&env, "the fence lifted", STEP, |s| s["fenced"] == false).await;
    assert_eq!(state["ending"], false, "{state}");
    let mut again = env.shell().await;
    again.type_text("echo back-$((40+2))\r").await.unwrap();
    again.wait_text("\nback-42\n", STEP).await.unwrap();
}

/// An edge that dies while `locking: fail_closed` holds its sessions' input leaves the lock with
/// their adapters, which outlive it. The edge that takes them over read the kill log at its
/// start, so it isn't fenced, and it lets go: a person who resumes types again.
#[tokio::test]
async fn a_session_frozen_by_an_edge_that_died_types_again_under_the_next() {
    let env = Env::start_with_config("[outage]\nlocking = \"fail_closed\"\n\n");
    let mut a = env.shell().await;
    let (session, viewer) = (a.session_id.clone(), a.viewer_id.clone());
    let state = cut(&env, Some(300)).await;
    assert_eq!(state["frozen"], true, "{state}");
    a.wait_for(STEP, |t| locked(t)).await.unwrap();
    a.type_text("echo never-$((1+1))\r").await.unwrap();
    a.pump(Duration::from_millis(300)).await.unwrap();
    env.wait_acked(&session, a.last_seq).await;

    let edges = salsa_dev::bench::children_of(env.server.id(), "edge");
    let [edge] = edges[..] else {
        panic!("expected one edge, found {edges:?}")
    };
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(edge as i32),
        nix::sys::signal::Signal::SIGKILL,
    )
    .unwrap();
    let mut carried = Some(a.drop_connection());
    // The page's backoff: it resumes once the new edge serves.
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut a = loop {
        let (model, last_seq) = match carried.take() {
            Some((model, last_seq)) => (Some(model), last_seq),
            None => (None, 0),
        };
        match Term::resume(&env.swp, true, &session, &viewer, last_seq, model).await {
            Ok(term) => break term,
            Err(e) => {
                assert!(Instant::now() < deadline, "no resume within 20 s: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    };
    let state = env.get_json("/api/dev/outage").await;
    assert_eq!(state["fenced"], false, "the new edge read the log: {state}");
    a.type_text("echo after-$((40+2))\r").await.unwrap();
    a.wait_text("\nafter-42\n", STEP).await.unwrap();
    assert!(!a.text().contains("never-2"), "frozen input was written");
}
