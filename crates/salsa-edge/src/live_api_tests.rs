// The required tests of the live sessions and the audit log, included in the router tests
// (`http.rs`), with the API's helpers (`app_api::tests`).

use salsa_proto::control::{CloseReason, Role};
use serde_json::Value;

use super::*;
use salsa_control::nodes::SEEDED_NODE;
use crate::app_api::tests::{Answer, LOGIN_HOST, SO, call, h, login_state, ok, problem, signed_in, with};
use crate::hub::{Cmd, Hub};

const A: &str = "s-00000000000000000000000a";
const B: &str = "s-00000000000000000000000b";

/// Login mode, with `[admin] roles` as a config without the table has it.
async fn login() -> (AppState, tempfile::TempDir, String) {
    let (mut state, root, sp) = login_state().await;
    let mut config = (*state.config).clone();
    config.targets.admin_roles = vec!["admin".into()];
    state.config = std::sync::Arc::new(config);
    (state, root, sp)
}

/// Login mode's browser headers with a sign-in cookie.
fn browser(cookie: &(&'static str, String)) -> Vec<(&'static str, String)> {
    with(&h(&[("host", LOGIN_HOST), SO]), std::slice::from_ref(cookie))
}

async fn get(app: &Router, uri: &str, cookie: &(&'static str, String)) -> Answer {
    call(app, "GET", uri, &browser(cookie), None).await
}

/// A field of each item of a list, in order.
fn field(v: &Value, name: &str) -> Vec<String> {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| match &i[name] {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .collect()
}

/// Every audit entry written so far, oldest first.
async fn entries(state: &AppState) -> Vec<salsa_control::audit::Entry> {
    state.audit.written().await;
    state.db.run(|s| s.audit_entries(0)).await.unwrap()
}

#[tokio::test]
async fn live_sessions_list_newest_first_to_admins_and_auditors() {
    let (state, _root, _) = login().await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (bob, bob_id) = signed_in(&state, "bob", &["lab"]).await;
    let (dave, _) = signed_in(&state, "dave", &["admin"]).await;
    let (quinn, _) = signed_in(&state, "quinn", &["auditor"]).await;
    let _a = Hub::register_live(
        &state.sessions,
        A,
        &alice_id,
        "dev-ssh",
        1_000,
        vec![
            (Role::Controller, "alice name".into()),
            (Role::Viewer, "dave name".into()),
        ],
    );
    let _b = Hub::register_live(
        &state.sessions,
        B,
        &bob_id,
        "lab-ssh",
        2_000,
        vec![(Role::Controller, "bob name".into())],
    );
    let app = crate::http::router(state.clone());
    for reader in [&dave, &quinn] {
        let a = get(&app, "/api/v1/live-sessions", reader).await;
        let list = ok(&a);
        assert_eq!(field(list, "id"), [B, A], "newest first: {list}");
        assert_eq!(
            field(list, "who"),
            ["bob@example.test", "alice@example.test"]
        );
        assert_eq!(field(list, "target"), ["lab-ssh", "dev-ssh"]);
        assert_eq!(field(list, "kind"), ["terminal", "terminal"]);
        assert_eq!(field(list, "started_at")[1], "1970-01-01T00:16:40Z");
        assert_eq!(list["items"][1]["principal"], alice_id.as_str());
        assert_eq!(list["items"][1]["handle"], Value::Null);
        assert_eq!(
            list["items"][1]["participants"],
            serde_json::json!([
                {"name": "alice name", "role": "controller"},
                {"name": "dave name", "role": "viewer"},
            ])
        );
        assert_eq!(list["next_cursor"], Value::Null);
    }
    // Paged by the cursor.
    let first = get(&app, "/api/v1/live-sessions?limit=1", &dave).await;
    let first = ok(&first).clone();
    assert_eq!(field(&first, "id"), [B]);
    let cursor = first["next_cursor"].as_str().unwrap().to_owned();
    let second = get(&app, &format!("/api/v1/live-sessions?limit=1&cursor={cursor}"), &dave).await;
    let second = ok(&second);
    assert_eq!(field(second, "id"), [A]);
    assert_eq!(second["next_cursor"], Value::Null);
    // A bad query is 400 naming it; a person who reads only their own is 403, whatever it is.
    let a = get(&app, "/api/v1/live-sessions?limit=0&bogus=1", &dave).await;
    problem(&a, 400, "invalid_request", &[("query", "limit"), ("query", "bogus")]);
    for who in [&alice, &bob] {
        let a = get(&app, "/api/v1/live-sessions", who).await;
        problem(&a, 403, "forbidden", &[]);
        let a = get(&app, "/api/v1/live-sessions?bogus=1", who).await;
        problem(&a, 403, "forbidden", &[]);
    }
    // An ended hub isn't listed.
    drop(_b);
    state.sessions.lock().unwrap().remove(B);
    let a = get(&app, "/api/v1/live-sessions", &dave).await;
    assert_eq!(field(ok(&a), "id"), [A]);
}

/// Seeds `n` sessions on [`SEEDED_NODE`] in the store of `root`'s state directory, as `salsa-dev
/// seed` does: session `i` is `u-seed-i`'s, of `zz-(i % 10)`, an agent's (`sh-seed-i`) each tenth,
/// opened `i` seconds after 10,000.
fn seed(root: &tempfile::TempDir, n: usize) {
    use salsa_control::audit::Event;
    let mut store = salsa_control::store::Store::open(&root.path().join("state"))
        .unwrap()
        .on_node(SEEDED_NODE.into());
    let entries: Vec<_> = (0..n)
        .map(|i| {
            let agent = i % 10 == 3;
            let event = Event::SessionOpened {
                kind: if agent { "agent" } else { "terminal" },
                target: format!("zz-{}", i % 10),
                ssh_user: "seed".into(),
                handle: agent.then(|| format!("sh-seed-{i}")),
                user: None,
            };
            (format!("u-seed-{i}"), format!("s-5eed{i:020x}"), event, 10_000 + i as i64)
        })
        .collect();
    store.audit_append_all(&entries).unwrap();
}

/// With 2,000 seeded sessions in the store and one of this node's, a page reads
/// the names of its own principals alone and says how many the filter admits; each filter narrows
/// the list, and a cursor walks it whole, each once.
#[tokio::test]
async fn a_page_of_thousands_of_live_sessions_reads_only_its_own_names() {
    use std::sync::atomic::Ordering;
    let (state, root, _) = login().await;
    let (dave, _) = signed_in(&state, "dave", &["admin"]).await;
    let (_, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    seed(&root, 2_000);
    let _a = Hub::register_live(&state.sessions, A, &alice_id, "dev-ssh", 5_000, vec![]);
    let app = crate::http::router(state.clone());
    let read = || crate::recording::NAMES_READ.load(Ordering::Relaxed);

    let before = read();
    let a = get(&app, "/api/v1/live-sessions?limit=50", &dave).await;
    let page = ok(&a);
    assert_eq!(page["items"].as_array().unwrap().len(), 50);
    assert_eq!(page["total"], 2_001);
    assert_eq!(read() - before, 50, "the page's 50 principals' names, no more");
    // Newest first: the seeded ones (opened after 10,000) before alice's; nothing reaches them.
    let first = &page["items"][0];
    assert_eq!(first["id"], format!("s-5eed{:020x}", 1_999));
    assert_eq!(first["participants"], serde_json::json!([]));
    assert_eq!(first["watch"], Value::Null);

    // Each filter narrows it, with its count.
    let count = |v: &Value| v["total"].as_u64().unwrap();
    for (query, want) in [
        ("node=seed.invalid", 2_000),
        (&format!("node={}", state.identity.name), 1),
        ("target=zz-3", 200),
        ("agent=true", 200),
        ("agent=false&target=zz-3", 0),
        ("kind=desktop", 0),
        ("kind=terminal", 2_001),
        ("person=u-seed-7", 1),
        (&format!("id={A}"), 1),
        ("id=s-000000000000000000000fff", 0),
        ("q=ALICE", 1),
        ("q=seed-19", 111),
        // A session's code, in either case: the ids it starts.
        ("q=s-5eed000000000", 2_000),
        ("q=S-5EED000000000000000007C", 16),
        ("q=s-5eed000000001", 0),
        ("needs_person=true", 0),
        ("needs_person=false", 2_001),
    ] {
        let a = get(&app, &format!("/api/v1/live-sessions?{query}"), &dave).await;
        assert_eq!(count(ok(&a)), want, "{query}");
    }
    let a = get(&app, &format!("/api/v1/live-sessions?id={A}"), &dave).await;
    assert_eq!(field(ok(&a), "who"), ["alice@example.test"]);

    // A held call makes its agent's session one that needs a person.
    let now = i64::try_from(salsa_control::store::now_ms()).unwrap();
    let row = salsa_control::approvals::ApprovalRow {
        seq: 0,
        id: "ap-000000000000000000000001".into(),
        approver: alice_id.clone(),
        principal: "u-seed-13".into(),
        run: String::new(),
        handle: "sh-seed-13".into(),
        tool: "type_text".into(),
        args: "h".into(),
        node: String::new(),
        status: "pending".into(),
        created_ms: now,
        expires_ms: now + 600_000,
        decided_ms: None,
        body: Vec::new(),
        screen: None,
    };
    state
        .db
        .run(move |s| s.approval_insert(&row, 10, now))
        .await
        .unwrap();
    let a = get(&app, "/api/v1/live-sessions?needs_person=true", &dave).await;
    assert_eq!(field(ok(&a), "handle"), ["sh-seed-13"]);

    // The whole list, a page at a time, each once; a cursor holds to its filters.
    let mut seen = std::collections::HashSet::new();
    let mut cursor: Option<String> = None;
    loop {
        let uri = match &cursor {
            None => "/api/v1/live-sessions?limit=200".to_owned(),
            Some(c) => format!("/api/v1/live-sessions?limit=200&cursor={c}"),
        };
        let a = get(&app, &uri, &dave).await;
        let page = ok(&a).clone();
        for id in field(&page, "id") {
            assert!(seen.insert(id.clone()), "{id} twice");
        }
        match page["next_cursor"].as_str() {
            Some(c) => cursor = Some(c.to_owned()),
            None => break,
        }
    }
    assert_eq!(seen.len(), 2_001);
    let a = get(&app, "/api/v1/live-sessions?limit=1", &dave).await;
    let c = ok(&a)["next_cursor"].as_str().unwrap().to_owned();
    let a = get(&app, &format!("/api/v1/live-sessions?agent=true&cursor={c}"), &dave).await;
    problem(&a, 400, "invalid_request", &[("query", "cursor")]);
    let a = get(&app, "/api/v1/live-sessions?kind=agent&agent=yes&q=", &dave).await;
    problem(
        &a,
        400,
        "invalid_request",
        &[("query", "q"), ("query", "kind"), ("query", "agent")],
    );
}

#[tokio::test]
async fn an_admin_ends_a_live_session_and_it_is_audited() {
    let (state, _root, _) = login().await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (dave, dave_id) = signed_in(&state, "dave", &["admin"]).await;
    let (quinn, _) = signed_in(&state, "quinn", &["auditor"]).await;
    let mut rx = Hub::register_live(&state.sessions, A, &alice_id, "dev-ssh", 1_000, vec![]);
    let app = crate::http::router(state.clone());
    let end = format!("/api/v1/admin/live-sessions/{A}/end");
    let before = entries(&state).await.len();
    // Neither its owner nor an auditor ends it, and nothing is written.
    for who in [&alice, &quinn] {
        let a = call(&app, "POST", &end, &browser(who), Some("{}".into())).await;
        problem(&a, 403, "forbidden", &[]);
    }
    assert!(rx.try_recv().is_err(), "a refusal sent the hub something");
    assert_eq!(entries(&state).await.len(), before);
    // A query, an unknown id; then the admin's end.
    let a = call(&app, "POST", &format!("{end}?x=1"), &browser(&dave), None).await;
    problem(&a, 400, "invalid_request", &[("query", "x")]);
    let a = call(
        &app,
        "POST",
        &format!("/api/v1/admin/live-sessions/{B}/end"),
        &browser(&dave),
        None,
    )
    .await;
    problem(&a, 404, "not_found", &[]);
    let a = call(&app, "POST", &end, &browser(&dave), None).await;
    assert_eq!(a.status, StatusCode::NO_CONTENT, "{a:?}");
    match rx.recv().await {
        Some(Cmd::End(reason)) => assert_eq!(reason, CloseReason::EndedByAdmin),
        other => panic!("the hub got {other:?}, not End(ended_by_admin)"),
    }
    let written = entries(&state).await;
    let ended: Vec<_> = written
        .iter()
        .filter(|e| e.action == "session.ended")
        .collect();
    assert_eq!(ended.len(), 1, "{written:?}");
    assert_eq!(ended[0].actor, dave_id);
    assert_eq!(ended[0].subject, A);
    assert_eq!(
        ended[0].detail,
        serde_json::json!({"owner": alice_id, "target": "dev-ssh"})
    );
    // The list says who the detail's owner is, as `who` says who the actor is: by `names`.
    let a = get(&app, "/api/v1/audit?action=session.ended", &quinn).await;
    let item = &ok(&a)["items"][0];
    assert_eq!(item["who"], "dave@example.test");
    assert_eq!(item["detail"]["owner"], alice_id.as_str());
    assert_eq!(
        item["names"],
        serde_json::json!({alice_id.as_str(): "alice@example.test"})
    );
    // A GET of its path is no operation of the conventions: it falls to the agent API.
    let a = call(&app, "GET", &end, &browser(&dave), None).await;
    assert!(!a.status.is_success(), "{a:?}");
}

#[tokio::test]
async fn the_audit_list_names_only_an_owner_it_knows() {
    let (state, _root, _) = login().await;
    let (dave, dave_id) = signed_in(&state, "dave", &["admin"]).await;
    // An owner who is gone (no such user), and an entry whose detail has no owner.
    for (subject, event) in [
        (
            A,
            salsa_control::audit::Event::SessionWatched {
                owner: "u-0000000000000000".into(),
                target: "dev-ssh".into(),
            },
        ),
        (
            B,
            salsa_control::audit::Event::SessionClosed {
                kind: "terminal",
                reason: "exit".into(),
            },
        ),
    ] {
        let actor = dave_id.clone();
        state
            .db
            .run(move |s| s.audit_append(&actor, subject, &event, 1_795_000_000))
            .await
            .unwrap();
    }
    let app = crate::http::router(state);
    for subject in [A, B] {
        let a = get(&app, &format!("/api/v1/audit?subject={subject}"), &dave).await;
        let items = ok(&a)["items"].as_array().unwrap();
        assert_eq!(items.len(), 1, "{a:?}");
        assert_eq!(items[0]["names"], serde_json::json!({}), "{a:?}");
    }
}

#[tokio::test]
async fn an_agent_runs_actor_is_named_by_whom_it_is_for() {
    // An agent run's principal (`ru-…/for:USER`) named no one, so the Who columns
    // showed the id; it is its person's run, by their email (`--dev`'s: `dev`'s).
    let (state, _root, _) = login().await;
    let (dave, dave_id) = signed_in(&state, "dave", &["admin"]).await;
    let run = format!("ru-0123456789abcdef01234567/for:{dave_id}");
    append(&state, &run, A, "session.opened", 1_795_000_000).await;
    append(
        &state,
        "ru-0123456789abcdef01234567/for:dev",
        B,
        "session.opened",
        1_795_000_001,
    )
    .await;
    let app = crate::http::router(state);
    for (subject, who) in [
        (A, "Agent run for dave@example.test"),
        (B, "Agent run for dev"),
    ] {
        let a = get(&app, &format!("/api/v1/audit?subject={subject}"), &dave).await;
        let items = ok(&a)["items"].as_array().unwrap();
        assert_eq!(items[0]["who"], who, "{a:?}");
    }
}

#[tokio::test]
async fn an_admin_may_launch_a_watch_of_anothers_session() {
    let (state, _root, _) = login().await;
    let (_alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (bob, _) = signed_in(&state, "bob", &["ops"]).await;
    let (dave, _) = signed_in(&state, "dave", &["admin"]).await;
    let (quinn, _) = signed_in(&state, "quinn", &["auditor"]).await;
    let _rx = Hub::register_live(&state.sessions, A, &alice_id, "dev-ssh", 1_000, vec![]);
    let app = crate::http::router(state);
    let join = Some(format!(r#"{{"join":"{A}"}}"#));
    let a = call(&app, "POST", "/api/v1/launches", &browser(&dave), join.clone()).await;
    assert!(ok(&a)["code"].is_string(), "{a:?}");
    // Another person, and an auditor (who changes nothing, and watches no one), find nothing.
    for who in [&bob, &quinn] {
        let a = call(&app, "POST", "/api/v1/launches", &browser(who), join.clone()).await;
        problem(&a, 404, "not_found", &[]);
    }
}

/// Appends `event` by `actor` about `subject` at Unix seconds `at`.
#[tokio::test]
async fn a_runs_steps_name_who_else_decided_to_its_person() {
    let (state, _root, sp) = login().await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (carol, _) = signed_in(&state, "carol", &["ops"]).await;
    let (_, bob_id) = signed_in(&state, "bob", &["approve"]).await;
    let run = |id: &str, owner: &str| salsa_control::runs::RunRow {
        id: id.into(),
        owner: owner.into(),
        spec: "{}".into(),
        state: "done".into(),
        tokens: 0,
        created_at: 1_000,
        ended_at: Some(2_000),
        stopped_by: None,
        unread: "[]".into(),
        wait: None,
        card: Some(serde_json::json!({"id": id, "task": "t", "state": "done"}).to_string()),
    };
    // Who decided each: bob, alice herself, alice through her agent's client, and nobody whom
    // the log names.
    let client = format!("cl-0123456789abcdef01234567/for:{alice_id}");
    let deciders = [Some(bob_id), Some(alice_id.clone()), Some(client), None];
    let events: Vec<(u64, String)> = (0..deciders.len() as u64)
        .map(|n| {
            let event = serde_json::json!({
                "seq": n, "at": "2026-12-01T00:00:00.000Z", "kind": "decided", "text": "declined",
                "detail": {"approval": format!("ap-{n}"), "decision": "declined"},
            });
            (n, event.to_string())
        })
        .collect();
    let rows = [run("ru-a", &alice_id), run("ru-s", &sp)];
    state
        .db
        .run(move |s| {
            for row in &rows {
                s.put_run(row, &events, 0)?;
            }
            for (n, by) in deciders.iter().enumerate() {
                let Some(by) = by else { continue };
                let event = salsa_control::audit::Event::ApprovalDecided {
                    decision: "declined",
                    via: "page",
                    action: "shell.run",
                    target: "dev-ssh".into(),
                    policy: "second-person".into(),
                };
                s.audit_append(by, &format!("ap-{n}"), &event, 1_500)?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let app = crate::http::router(state.clone());
    let a = get(&app, "/api/v1/runs/ru-a/events", &alice).await;
    let by: Vec<Value> = ok(&a)["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["detail"]["by_who"].clone())
        .collect();
    assert_eq!(
        by,
        ["bob@example.test".into(), Value::Null, Value::Null, Value::Null]
    );
    // Its card, kept before Salsa said which step failed, says none did.
    assert_eq!(ok(&a)["run"]["failed_step"], Value::Null);
    assert!(ok(&a)["run"].as_object().unwrap().contains_key("failed_step"));
    // Another person reads no run of hers.
    let a = get(&app, "/api/v1/runs/ru-a/events", &carol).await;
    assert_eq!(a.status, 404, "{a:?}");
    // A service principal is given no one's name.
    let mut events = vec![serde_json::json!({"kind": "decided", "detail": {"approval": "ap-0"}})];
    crate::runs_api::name_deciders(&state, &sp, &mut events)
        .await
        .unwrap();
    assert_eq!(events[0]["detail"], serde_json::json!({"approval": "ap-0"}));
}

async fn append(state: &AppState, actor: &str, subject: &str, action: &'static str, at: i64) {
    let (actor, subject) = (actor.to_owned(), subject.to_owned());
    let event = match action {
        "session.opened" => salsa_control::audit::Event::SessionOpened {
            kind: "terminal",
            target: "dev-ssh".into(),
            ssh_user: "u".into(),
            handle: None,
            user: None,
        },
        "session.closed" => salsa_control::audit::Event::SessionClosed {
            kind: "terminal",
            reason: "exit".into(),
        },
        _ => salsa_control::audit::Event::RecordingPlayed { format: "cast" },
    };
    state
        .db
        .run(move |s| s.audit_append(&actor, &subject, &event, at))
        .await
        .unwrap();
}

#[tokio::test]
async fn the_audit_log_filters_by_who_what_and_when_and_exports_json_lines() {
    let (state, _root, _) = login().await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (dave, dave_id) = signed_in(&state, "dave", &["admin"]).await;
    let (quinn, _) = signed_in(&state, "quinn", &["auditor"]).await;
    let token = format!("ct-0123456789abcdef/for:{alice_id}");
    let day = 1_795_000_000; // 2026-11-18T…Z
    append(&state, &alice_id, A, "session.opened", day).await;
    append(&state, &alice_id, A, "session.closed", day + 60).await;
    append(&state, &token, B, "session.opened", day + 3600).await;
    append(&state, &dave_id, A, "recording.played", day + 7200).await;
    let app = crate::http::router(state.clone());
    let seqs = |a: &Answer| field(ok(a), "seq");
    let all = get(&app, "/api/v1/audit?limit=200", &quinn).await;
    let all_seqs = seqs(&all);
    assert!(all_seqs.len() >= 4);
    let n: Vec<u64> = all_seqs.iter().map(|s| s.parse().unwrap()).collect();
    assert!(n.windows(2).all(|w| w[0] > w[1]), "newest first: {n:?}");
    let newest = &ok(&all)["items"][0];
    assert_eq!(newest["action"], "recording.played");
    assert_eq!(newest["who"], "dave@example.test");
    assert_eq!(newest["actor"], dave_id.as_str());
    // What: an action exactly, or a family.
    let a = get(&app, "/api/v1/audit?action=session.opened", &dave).await;
    assert_eq!(field(ok(&a), "subject"), [B, A]);
    let a = get(&app, "/api/v1/audit?action=session.&subject=", &dave).await;
    problem(&a, 400, "invalid_request", &[("query", "subject")]);
    let a = get(&app, &format!("/api/v1/audit?action=session.&subject={A}"), &dave).await;
    assert_eq!(field(ok(&a), "action"), ["session.closed", "session.opened"]);
    // A family by its name alone, or with `.*`, as the app's hint and the admin's guide say; a
    // name's prefix isn't a family (`sess`), and an action's name isn't one either.
    for family in ["session", "session.*"] {
        let a = get(&app, &format!("/api/v1/audit?action={family}&subject={A}"), &dave).await;
        assert_eq!(field(ok(&a), "action"), ["session.closed", "session.opened"], "{family}");
    }
    for none in ["sess", "sess.", "session.open", "session.opened."] {
        let a = get(&app, &format!("/api/v1/audit?action={none}&subject={A}"), &dave).await;
        assert!(field(ok(&a), "action").is_empty(), "{none}");
    }
    // Who: an id finds the user's own and their connector token's; an email finds the same.
    for actor in [alice_id.as_str(), "ALICE@example.test"] {
        let a = get(&app, &format!("/api/v1/audit?actor={actor}&action=session."), &dave).await;
        assert_eq!(
            field(ok(&a), "actor"),
            [token.as_str(), alice_id.as_str(), alice_id.as_str()],
            "actor={actor}"
        );
    }
    // When: since inclusive, until exclusive, in whole seconds.
    let at = |s: i64| salsa_control::store::rfc3339(s);
    let a = get(
        &app,
        &format!(
            "/api/v1/audit?since={}&until={}",
            at(day + 60),
            at(day + 7200)
        ),
        &dave,
    )
    .await;
    assert_eq!(field(ok(&a), "action"), ["session.opened", "session.closed"]);
    // Paged by a cursor that belongs to its filters.
    let a = get(&app, "/api/v1/audit?action=session.&limit=2", &dave).await;
    let page = ok(&a).clone();
    let cursor = page["next_cursor"].as_str().unwrap().to_owned();
    let a = get(
        &app,
        &format!("/api/v1/audit?action=session.&limit=2&cursor={cursor}"),
        &dave,
    )
    .await;
    assert_eq!(field(ok(&a), "subject"), [A]);
    let a = get(&app, &format!("/api/v1/audit?cursor={cursor}"), &dave).await;
    problem(&a, 400, "invalid_request", &[("query", "cursor")]);
    // Bad filters are 400 naming each.
    let a = get(
        &app,
        "/api/v1/audit?since=yesterday&until=2026-01-01T00:00:00Z&bogus=1",
        &dave,
    )
    .await;
    problem(
        &a,
        400,
        "invalid_request",
        &[("query", "since"), ("query", "bogus")],
    );
    let a = get(
        &app,
        "/api/v1/audit?since=2026-01-02T00:00:00Z&until=2026-01-01T00:00:00Z",
        &dave,
    )
    .await;
    problem(&a, 400, "invalid_request", &[("query", "until")]);
    // A person who reads only their own reads none of it.
    for uri in ["/api/v1/audit", "/api/v1/audit/export"] {
        let a = get(&app, uri, &alice).await;
        problem(&a, 403, "forbidden", &[]);
    }
    // The export: what the filters find, oldest first, as JSON Lines, and audited.
    let request = axum::http::Request::builder()
        .method("GET")
        .uri(format!("/api/v1/audit/export?subject={A}"));
    let mut request = request;
    for (k, v) in browser(&quinn) {
        request = request.header(k, v);
    }
    let response = tower::ServiceExt::oneshot(
        app.clone(),
        request.body(axum::body::Body::empty()).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "application/jsonl");
    assert_eq!(
        response.headers()["content-disposition"],
        "attachment; filename=\"audit.jsonl\""
    );
    let body = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes();
    let text = String::from_utf8(body.to_vec()).unwrap();
    assert!(text.ends_with('\n'), "{text}");
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    // Each line is the entry as stored: the list's `who` and `names` are read now, and not in it.
    assert!(
        lines
            .iter()
            .all(|l| l.get("who").is_none() && l.get("names").is_none()),
        "{text}"
    );
    let actions: Vec<&str> = lines
        .iter()
        .map(|l| l["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        ["session.opened", "session.closed", "recording.played"]
    );
    let keys: Vec<&String> = lines[0].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["seq", "at", "actor", "action", "subject", "detail"]);
    let written = entries(&state).await;
    let exported: Vec<_> = written
        .iter()
        .filter(|e| e.action == "audit.exported")
        .collect();
    assert_eq!(exported.len(), 1, "{written:?}");
    assert_eq!(exported[0].subject, "audit");
    assert_eq!(exported[0].detail["entries"], 3);
    assert_eq!(exported[0].detail["subject"], A);
    assert_eq!(exported[0].detail["action"], Value::Null);
    // The export takes no page.
    let a = get(&app, "/api/v1/audit/export?limit=1", &dave).await;
    problem(&a, 400, "invalid_request", &[("query", "limit")]);
}

/// A person who watches their hosted app's desktop over SWP isn't an admin watching another's
/// session: its hub's owner is the agent, not them, and still no `session.watched` is written.
#[tokio::test]
async fn watching_ones_own_agents_desktop_is_not_audited_as_a_watch() {
    use salsa_control::ticket::Attachment;
    use salsa_devkit::ticket::PopKey;
    use salsa_proto::control::{ControlMessage, Egress};

    let edge = crate::live_tests::Running::start(false).await;
    let state = &edge.state;
    let now = salsa_control::store::now();
    let mut store = salsa_control::Store::open(&state.config.state_dir).unwrap();
    let alice = store
        .upsert_user(
            &salsa_control::users::Identity {
                issuer: "https://127.0.0.1:9/dex".into(),
                subject: "alice".into(),
                email: Some("alice@example.test".into()),
                email_verified: true,
                name: None,
            },
            now,
        )
        .unwrap();
    let client = store
        .add_client("app-w", "App W", &["https://app-w.example/cb".to_owned()], now)
        .unwrap();
    let (grant, _) = store
        .consent(
            &alice,
            &client,
            salsa_control::oauth::clients::Assurance::Registered,
            None,
            now,
        )
        .unwrap();
    drop(store);
    let (agent, _played) = state.agents.insert_watched_desk(&grant.principal(), "desk");
    let alice = Principal::User(alice);
    assert!(
        crate::watch::find(state, &alice, &agent.handle).await.is_some(),
        "alice watches her app's desktop"
    );

    let key = PopKey::generate();
    let join = Attachment::Join {
        session: agent.handle.clone(),
    };
    let ticket = edge.mint(&alice, join, &key);
    let origin = format!("https://{}", edge.authority);
    let (mut client, outcome) = crate::live_tests::handshake(
        &edge.url("/swp"),
        Some(&origin),
        &ticket,
        state.tickets.edge(),
        &key,
    )
    .await;
    assert_eq!(outcome, crate::live_tests::Outcome::Welcome);
    crate::live_tests::join(&mut client, &agent.handle, Egress::Rects).await;
    loop {
        match crate::live_tests::next_control(&mut client).await {
            ControlMessage::Joined { .. } => break,
            ControlMessage::Lease { .. } | ControlMessage::Watchers(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    let watched: Vec<_> = entries(state)
        .await
        .into_iter()
        .filter(|e| e.action == "session.watched")
        .collect();
    assert_eq!(watched, [], "a person's watch of their own agent isn't an admin's");
}

/// A raw GET: its status, `Content-Type`, `Salsa-Age-Ms` and body.
async fn get_raw(
    app: &Router,
    uri: &str,
    cookie: &(&'static str, String),
) -> (axum::http::StatusCode, String, Option<String>, Vec<u8>) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let mut request = axum::http::Request::builder().method("GET").uri(uri);
    for (k, v) in browser(cookie) {
        request = request.header(k, v);
    }
    let response = app
        .clone()
        .oneshot(request.body(axum::body::Body::empty()).unwrap())
        .await
        .unwrap();
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .map(|v| v.to_str().unwrap().to_owned())
    };
    let ctype = header("content-type").unwrap_or_default();
    let age = header("salsa-age-ms");
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, ctype, age, body.to_vec())
}

#[tokio::test]
async fn thumbnails_are_a_desktops_still_or_a_terminals_text() {
    let (state, _root, _) = login().await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (dave, _) = signed_in(&state, "dave", &["admin"]).await;
    let (quinn, _) = signed_in(&state, "quinn", &["auditor"]).await;
    let mut terminal = Hub::register_live(&state.sessions, A, &alice_id, "dev-ssh", 1_000, Vec::new());
    let mut desktop = Hub::register_live_desktop(&state.sessions, B, &alice_id, "dev-vnc", 2_000);
    // The terminal's adapter answers its snapshot; the desktop's hub its kept still, 250 ms old.
    tokio::spawn(async move {
        while let Some(cmd) = terminal.recv().await {
            if let Cmd::Query { query: salsa_ipc::Query::Snapshot, reply } = cmd {
                let snapshot = serde_json::json!({
                    "epoch": 1, "cols": 10, "rows": 3, "alt_screen": false,
                    "cursor": {"x": 0, "y": 0, "visible": true},
                    "lines": ["$ uptime  ", " up 3 days", ""],
                });
                let _ = reply.send(Some(snapshot.to_string()));
            }
        }
    });
    tokio::spawn(async move {
        while let Some(cmd) = desktop.recv().await {
            if let Cmd::Thumbnail { reply } = cmd {
                let _ = reply.send(Some(crate::hub::Thumbnail {
                    jpeg: std::sync::Arc::new(vec![0xFF, 0xD8, 7, 0xFF, 0xD9]),
                    age: std::time::Duration::from_millis(250),
                }));
            }
        }
    });
    let app = crate::http::router(state.clone());
    let before = entries(&state).await.len();
    for reader in [&dave, &quinn] {
        let (status, ctype, age, body) =
            get_raw(&app, &format!("/api/v1/live-sessions/{B}/thumbnail"), reader).await;
        assert_eq!(status, 200);
        assert_eq!(ctype, "image/jpeg");
        assert_eq!(age.as_deref(), Some("250"));
        assert_eq!(body, [0xFF, 0xD8, 7, 0xFF, 0xD9]);
        let (status, ctype, age, body) =
            get_raw(&app, &format!("/api/v1/live-sessions/{A}/thumbnail"), reader).await;
        assert_eq!(status, 200);
        assert_eq!(ctype, "text/plain; charset=utf-8");
        assert_eq!(age.as_deref(), Some("0"));
        assert_eq!(String::from_utf8(body).unwrap(), "$ uptime\n up 3 days\n\n");
    }
    // An agent's desktop is read as a desktop (its desk hub's `Info` doesn't say so); its shell
    // session has no screen.
    let (desk, _played) = state.agents.insert_desk(&alice_id, "", "dev-vnc", false);
    let (status, ctype, _, body) =
        get_raw(&app, &format!("/api/v1/live-sessions/{}/thumbnail", desk.session_id()), &quinn).await;
    assert_eq!((status.as_u16(), ctype.as_str()), (200, "image/jpeg"));
    assert_eq!(body, [0xFF, 0xD8, 9, 0xFF, 0xD9]);
    let (shell, _) = state.agents.insert_fake(&alice_id, "", "dev-ssh");
    let a = get(&app, &format!("/api/v1/live-sessions/{}/thumbnail", shell.session_id()), &quinn).await;
    problem(&a, 404, "not_found", &[]);
    // A read isn't audited.
    assert_eq!(entries(&state).await.len(), before, "no audit entry per read");
    // A query is 400; an unknown id 404; a person who isn't a reader 403, whatever the id.
    let a = get(&app, &format!("/api/v1/live-sessions/{A}/thumbnail?x=1"), &dave).await;
    problem(&a, 400, "invalid_request", &[("query", "x")]);
    let unknown = "s-0000000000000000000000ff";
    let a = get(&app, &format!("/api/v1/live-sessions/{unknown}/thumbnail"), &dave).await;
    problem(&a, 404, "not_found", &[]);
    for id in [A, B, unknown] {
        let a = get(&app, &format!("/api/v1/live-sessions/{id}/thumbnail"), &alice).await;
        problem(&a, 403, "forbidden", &[]);
    }
}

#[test]
fn a_screens_text_is_its_rows_without_trailing_blanks() {
    let text = crate::live_api::screen_text(r#"{"lines": ["a  ", "", " b"]}"#);
    assert_eq!(text.as_deref(), Some("a\n\n b\n"));
    assert_eq!(crate::live_api::screen_text("null"), None);
    assert_eq!(crate::live_api::screen_text(r#"{"lines": [1]}"#), None);
}

/// Invisible monitoring: an unlisted watch is an admin's choice, of another's session, on a
/// server that allows it (`[admin] unlisted_watch`). Off, no launch makes one, and the list
/// doesn't offer it; on, an admin's launch of another's session does, and no one else's.
#[tokio::test]
async fn an_unlisted_watch_is_launched_only_by_an_admin_where_the_server_allows_it() {
    for allowed in [false, true] {
        let (mut state, _root, _) = login().await;
        let mut config = (*state.config).clone();
        config.targets.unlisted_watch = allowed;
        state.config = std::sync::Arc::new(config);
        let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
        let (bob, _) = signed_in(&state, "bob", &["ops"]).await;
        let (dave, dave_id) = signed_in(&state, "dave", &["admin"]).await;
        let (quinn, _) = signed_in(&state, "quinn", &["auditor"]).await;
        let _a = Hub::register_live(&state.sessions, A, &alice_id, "dev-ssh", 1_000, vec![]);
        let _b = Hub::register_live(&state.sessions, B, &dave_id, "dev-ssh", 1_000, vec![]);
        let app = crate::http::router(state);
        let launch = |who: &(&'static str, String), body: String| {
            let app = app.clone();
            let headers = browser(who);
            async move { call(&app, "POST", "/api/v1/launches", &headers, Some(body)).await }
        };
        let unlisted = |id: &str| format!(r#"{{"join":"{id}","unlisted":true}}"#);

        // The list tells the admin whether the server allows it, and no one else that it does.
        for (who, offered) in [(&dave, allowed), (&quinn, false)] {
            let a = get(&app, "/api/v1/live-sessions", who).await;
            assert_eq!(ok(&a)["unlisted_watch"], offered, "{a:?}");
        }
        // Dave's unlisted watch of alice's session: only where the server allows it.
        let a = launch(&dave, unlisted(A)).await;
        if allowed {
            assert!(ok(&a)["code"].is_string(), "{a:?}");
        } else {
            problem(&a, 403, "forbidden", &[]);
        }
        // Never of his own session; and alice (whose it is), bob and an auditor may not.
        problem(&launch(&dave, unlisted(B)).await, 403, "forbidden", &[]);
        problem(&launch(&alice, unlisted(A)).await, 403, "forbidden", &[]);
        for who in [&bob, &quinn] {
            problem(&launch(who, unlisted(A)).await, 404, "not_found", &[]);
        }
        // A false one is an ordinary join; `unlisted` goes with a join alone, and is a boolean.
        let a = launch(&dave, format!(r#"{{"join":"{A}","unlisted":false}}"#)).await;
        assert!(ok(&a)["code"].is_string(), "{a:?}");
        let a = launch(&dave, r#"{"target":"dev-ssh","unlisted":true}"#.into()).await;
        problem(&a, 400, "invalid_request", &[("body", "/unlisted")]);
        assert_eq!(a.json["errors"][0]["detail"], "goes only with join");
        let a = launch(&dave, format!(r#"{{"join":"{A}","unlisted":"yes"}}"#)).await;
        problem(&a, 400, "invalid_request", &[("body", "/unlisted")]);
        assert_eq!(a.json["errors"][0]["detail"], "must be true or false");
    }
}

/// Invisible monitoring: an admin's unlisted watch of a person's session is audited as
/// `session.watched_unlisted`, and its recording gets the watch's mark; a listed watch's is
/// `session.watched`, with no mark.
#[tokio::test]
async fn an_unlisted_watch_of_a_persons_session_is_audited_and_marked() {
    let (state, _root, _) = login().await;
    let (_, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (_, dave_id) = signed_in(&state, "dave", &["admin"]).await;
    let mut rx = Hub::register_live(&state.sessions, A, &alice_id, "dev-ssh", 1_000, vec![]);
    let hub = crate::hub::lookup(&state.sessions, A).unwrap();
    let dave = Principal::User(dave_id.clone());
    crate::live_api::audit_watch(&state, &dave, A, &hub, true).await;
    match rx.recv().await {
        Some(Cmd::Record { kind, payload }) => {
            assert_eq!(kind, salsa_rec::kind::EVENT);
            let mark: Value = serde_json::from_slice(&payload).unwrap();
            assert_eq!(
                mark,
                serde_json::json!({"event": "watched", "by": dave_id, "unlisted": true})
            );
        }
        other => panic!("the hub got {other:?}, not the watch's mark"),
    }
    crate::live_api::audit_watch(&state, &dave, A, &hub, false).await;
    assert!(rx.try_recv().is_err(), "a listed watch isn't marked");
    let written: Vec<_> = entries(&state)
        .await
        .into_iter()
        .filter(|e| e.action.starts_with("session.watched"))
        .map(|e| (e.action, e.actor, e.subject, e.detail))
        .collect();
    let detail = serde_json::json!({"owner": alice_id, "target": "dev-ssh"});
    assert_eq!(
        written,
        [
            (
                "session.watched_unlisted".to_owned(),
                dave_id.clone(),
                A.to_owned(),
                detail.clone()
            ),
            ("session.watched".to_owned(), dave_id, A.to_owned(), detail),
        ]
    );
}

/// Invisible monitoring, over SWP: where the server allows it, an admin's unlisted join of an
/// agent's desktop attaches, isn't in the participant list its other watcher gets (so no toast),
/// and is in the audit log as `session.watched_unlisted`. Where it doesn't, the same ticket's
/// join is refused as if the session didn't exist.
#[tokio::test]
async fn an_admins_unlisted_watch_is_audited_and_listed_to_no_one() {
    use salsa_control::ticket::{Attachment, Jwk, Launch};
    use salsa_devkit::ticket::PopKey;
    use salsa_proto::control::{ControlMessage, Egress};

    for allowed in [true, false] {
        let edge = crate::live_tests::Running::start_with(false, |config| {
            config.targets.admin_roles = vec!["admin".into()];
            config.targets.unlisted_watch = allowed;
        })
        .await;
        let state = &edge.state;
        let (_, dave_id) = signed_in(state, "dave", &["admin"]).await;
        let dave = Principal::User(dave_id.clone());
        let owner = "sp-000000000000000000000000";
        let (agent, played) = state.agents.insert_watched_desk(owner, "desk");
        // Ann watches as anyone does.
        let (mut ann, link) = crate::hub::testing::Conn::named("Ann");
        played
            .hub
            .join("jkt-ann".into(), link, Egress::V)
            .await
            .unwrap();
        crate::hub::testing::settle(&played.hub).await;
        ann.take();

        let key = PopKey::generate();
        let launch = Launch {
            principal: dave.clone(),
            attachment: Attachment::Join {
                session: agent.handle.clone(),
            },
            login: None,
            unlisted: true,
        };
        let jwk = Jwk::from_value(&key.jwk()).unwrap();
        let ticket = state.tickets.mint_launched(&launch, &jwk).ticket.to_string();
        let origin = format!("https://{}", edge.authority);
        let (mut client, outcome) = crate::live_tests::handshake(
            &edge.url("/swp"),
            Some(&origin),
            &ticket,
            state.tickets.edge(),
            &key,
        )
        .await;
        assert_eq!(outcome, crate::live_tests::Outcome::Welcome);
        crate::live_tests::join(&mut client, &agent.handle, Egress::Rects).await;
        let mut seen = None;
        loop {
            match crate::live_tests::next_control(&mut client).await {
                ControlMessage::Joined { .. } => {}
                ControlMessage::Lease { .. } => {}
                ControlMessage::Watchers(w) => {
                    seen = Some(w);
                    break;
                }
                ControlMessage::Error { code, .. } if !allowed => {
                    assert_eq!(code, "unknown_session");
                    break;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        crate::hub::testing::settle(&played.hub).await;
        let watched: Vec<_> = entries(state)
            .await
            .into_iter()
            .filter(|e| e.action.starts_with("session.watched"))
            .map(|e| (e.action, e.actor, e.subject, e.detail))
            .collect();
        let told: Vec<_> = ann
            .take()
            .into_iter()
            .filter(|e| matches!(e, crate::hub::ConnEvent::Watchers(_)))
            .collect();
        assert!(told.is_empty(), "Ann is told of no one: {told:?}");
        if !allowed {
            assert_eq!(watched, [], "no watch was made");
            continue;
        }
        // Dave sees Ann and himself.
        let seen = seen.expect("dave's Watchers");
        assert_eq!((seen.count, seen.you), (2, 2), "{seen:?}");
        assert_eq!(seen.names[0], "Ann");
        assert_eq!(
            watched,
            [(
                "session.watched_unlisted".to_owned(),
                dave_id.clone(),
                agent.session_id(),
                serde_json::json!({"owner": owner, "target": "desk"})
            )]
        );
        let names: Vec<String> = played
            .hub
            .info
            .participants()
            .into_iter()
            .map(|(_, name)| name)
            .collect();
        assert_eq!(names, ["Ann"], "Live sessions doesn't list dave");
    }
}

/// Sharing a session: a person shares their own running session (`live_session_share`, audited
/// `session.shared` once), and then another user who may use its target may launch a join or a
/// resume of it; one who may not, an auditor among them, is refused as if it didn't exist, as
/// everyone was before the share. Only its owner shares it: not another person, an admin, or
/// anyone's embed session. A shared session is never watched unlisted by one it was shared with.
#[tokio::test]
async fn a_shared_session_is_watched_by_who_may_use_its_target() {
    let (mut state, _root, _) = login().await;
    let mut config = (*state.config).clone();
    config.targets.unlisted_watch = true;
    state.config = std::sync::Arc::new(config);
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (erin, erin_id) = signed_in(&state, "erin", &["ops"]).await;
    let (bob, _) = signed_in(&state, "bob", &["lab"]).await;
    let (dave, _) = signed_in(&state, "dave", &["admin"]).await;
    let (quinn, _) = signed_in(&state, "quinn", &["auditor"]).await;
    let _a = Hub::register_live(&state.sessions, A, &alice_id, "dev-ssh", 1_000, vec![]);
    let _b = Hub::register_embed(&state.sessions, B, &alice_id, Some("someone"));
    let app = crate::http::router(state.clone());
    let post = |who: &(&'static str, String), uri: String, body: Option<String>| {
        let app = app.clone();
        let headers = browser(who);
        async move { call(&app, "POST", &uri, &headers, body).await }
    };
    let share = |who, id: &str| post(who, format!("/api/v1/live-sessions/{id}/share"), None);
    let launch = |who, body: String| post(who, "/api/v1/launches".into(), Some(body));
    let join = format!(r#"{{"join":"{A}"}}"#);
    let resume = format!(r#"{{"resume":"{A}","viewer":"v-1"}}"#);

    // Before alice shares it, erin may not join it, though she may use its target.
    problem(&launch(&erin, join.clone()).await, 404, "not_found", &[]);
    // Only alice shares it: not erin, bob or dave (an admin); never an embed session, not even
    // its owner's; nor with a query, or by an id no session has.
    for who in [&erin, &bob, &dave] {
        problem(&share(who, A).await, 404, "not_found", &[]);
    }
    problem(&share(&alice, B).await, 404, "not_found", &[]);
    problem(&share(&alice, "s-000000000000000000000fff").await, 404, "not_found", &[]);
    let a = post(&alice, format!("/api/v1/live-sessions/{A}/share?x=1"), None).await;
    problem(&a, 400, "invalid_request", &[("query", "x")]);
    let shared = || async { entries(&state).await.into_iter().filter(|e| e.action == "session.shared").count() };
    assert_eq!(shared().await, 0, "nothing was shared yet");
    for _ in 0..2 {
        let a = share(&alice, A).await;
        assert_eq!(a.status, 204, "{a:?}");
    }
    let written: Vec<_> = entries(&state)
        .await
        .into_iter()
        .filter(|e| e.action == "session.shared")
        .map(|e| (e.actor, e.subject, e.detail))
        .collect();
    assert_eq!(
        written,
        [(
            alice_id.clone(),
            A.to_owned(),
            serde_json::json!({"owner": alice_id, "target": "dev-ssh"})
        )],
        "audited once"
    );

    // Now erin (ops) joins and resumes it; bob (lab) and quinn (no target) are refused as for no
    // session, and alice herself and dave still join it.
    for body in [&join, &resume] {
        assert!(ok(&launch(&erin, body.clone()).await)["code"].is_string());
        for who in [&bob, &quinn] {
            problem(&launch(who, body.clone()).await, 404, "not_found", &[]);
        }
    }
    for who in [&alice, &dave] {
        assert!(ok(&launch(who, join.clone()).await)["code"].is_string());
    }
    // erin's watch of it is never unlisted: that is an admin's.
    let unlisted = format!(r#"{{"join":"{A}","unlisted":true}}"#);
    problem(&launch(&erin, unlisted).await, 403, "forbidden", &[]);
    let erin = Principal::User(erin_id);
    assert!(crate::live_api::shared_watch(&state, &erin, A).await.is_some());
    assert!(!crate::watch::watches_as_admin(&state, &erin, A).await);
}
