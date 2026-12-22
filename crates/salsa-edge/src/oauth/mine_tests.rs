//! A person's own agents' access through the API, in process: connected
//! apps, connector tokens and the kill switch under `/api/v1/me/`, as the app calls them.

use axum::Router;
use axum::http::StatusCode;
use serde_json::{Value, json};

use super::hosted_tests::{client, code_for, mcp, tool_result, user};
use super::tests::{Answer, LOGIN_HOST, login_state, send};
use crate::AppState;

const HB: &str = "https://app-b.example/cb";

/// A same-origin request of the app as the user with session `token`.
async fn me(app: &Router, token: &str, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let cookie = format!("__Host-salsa_session={token}");
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    send(
        app,
        method,
        uri,
        &[
            ("host", LOGIN_HOST),
            ("sec-fetch-site", "same-origin"),
            ("cookie", &cookie),
            ("content-type", "application/json"),
        ],
        body.as_bytes(),
    )
    .await
}

/// A revoke as the user with session `token`, with `If-Match: tag`.
pub(super) async fn revoke(app: &Router, token: &str, uri: &str, tag: &str) -> Answer {
    let cookie = format!("__Host-salsa_session={token}");
    send(
        app,
        "DELETE",
        uri,
        &[
            ("host", LOGIN_HOST),
            ("sec-fetch-site", "same-origin"),
            ("cookie", &cookie),
            ("if-match", tag),
        ],
        b"",
    )
    .await
}

/// A problem's status and code, and the pointers its `errors` name.
pub(super) fn problem(a: &Answer, status: StatusCode, code: &str, pointers: &[&str]) {
    assert_eq!(a.status, status, "{}", a.body);
    let ctype = a.headers["content-type"].to_str().unwrap();
    assert!(ctype.starts_with("application/problem+json"), "{ctype}");
    let j = a.json();
    assert_eq!(j["code"], code, "{j}");
    let named: Vec<&str> = j["errors"]
        .as_array()
        .map(|errors| errors.iter().map(|e| e["name"].as_str().unwrap()).collect())
        .unwrap_or_default();
    assert_eq!(named, pointers, "{j}");
}

/// The audit entries with `action`, as (actor, subject).
async fn audited(state: &AppState, action: &str) -> Vec<(String, String)> {
    state.audit.written().await;
    state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.action == action)
        .map(|e| (e.actor, e.subject))
        .collect()
}

/// An agent id as a path segment.
fn seg(id: &str) -> String {
    url::form_urlencoded::byte_serialize(id.as_bytes()).collect()
}

#[tokio::test]
async fn a_person_makes_lists_and_revokes_connector_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _, _) = login_state(dir.path()).await;
    let (alice, alice_id) = user(&state, "alice", &["ops"]).await;
    let (bob, _) = user(&state, "bob", &["ops"]).await;
    let app = crate::http::router(state.clone());
    let tokens = "/api/v1/me/connector-tokens";

    // Each member that breaks its rule is named; a target alice may not use, by the store.
    let a = me(
        &app,
        &alice,
        "POST",
        tokens,
        Some(json!({"name": "", "tools": ["sudo"], "targets": [], "ttl_s": 5, "x": 1})),
    )
    .await;
    problem(
        &a,
        StatusCode::BAD_REQUEST,
        "invalid_request",
        &["/x", "/name", "/tools", "/targets", "/ttl_s"],
    );
    let body = json!({"name": "nightly", "tools": ["fs_read", "shell_run"], "targets": ["ops-box"], "ttl_s": 3600});
    let a = me(
        &app,
        &alice,
        "POST",
        tokens,
        Some(json!({"name": "n", "tools": ["shell_run"], "targets": ["lab-box"], "ttl_s": 3600})),
    )
    .await;
    problem(
        &a,
        StatusCode::BAD_REQUEST,
        "invalid_request",
        &["/targets"],
    );

    // Made: the token, this once, its tools in the tools' order.
    let made = me(&app, &alice, "POST", tokens, Some(body)).await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let made = made.json();
    let token = made["token"].as_str().unwrap().to_owned();
    assert!(
        token.starts_with("salsa_ct_") && token.len() == 52,
        "{made}"
    );
    let id = made["id"].as_str().unwrap().to_owned();
    let agent = format!("{id}/for:{alice_id}");
    assert_eq!(made["agent"], agent.as_str());
    assert_eq!(made["tools"], json!(["shell_run", "fs_read"]));

    // Listed, without the token, with its agent; bob's list is his own.
    let list = me(&app, &alice, "GET", tokens, None).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    let list = list.json();
    assert!(!list.to_string().contains(&token));
    assert_eq!(list["next_cursor"], Value::Null);
    let item = &list["items"][0];
    assert_eq!(item["id"], id.as_str());
    assert_eq!(item["agent"], agent.as_str());
    assert_eq!(item["sessions"], 0);
    assert_eq!(item["killed"], Value::Null);
    assert_eq!(item["last_used_at"], Value::Null);
    let etag = item["etag"].as_str().unwrap().to_owned();
    assert!(etag.starts_with('"') && etag.len() == 34, "{etag}");
    let theirs = me(&app, &bob, "GET", tokens, None).await.json();
    assert_eq!(theirs["items"], json!([]));

    // It works at /mcp; bob can't revoke it (404, as a token that doesn't exist).
    let bearer = format!("Bearer {token}");
    let a = mcp(&app, &[&bearer], "tools/list", json!({})).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    let a = revoke(&app, &bob, &format!("{tokens}/{id}"), "*").await;
    problem(&a, StatusCode::NOT_FOUND, "not_found", &[]);
    // A revoke is by its tag: none is 428, another 412.
    let a = me(&app, &alice, "DELETE", &format!("{tokens}/{id}"), None).await;
    problem(
        &a,
        StatusCode::PRECONDITION_REQUIRED,
        "precondition_required",
        &[],
    );
    let a = revoke(&app, &alice, &format!("{tokens}/{id}"), "\"0\"").await;
    problem(&a, StatusCode::PRECONDITION_FAILED, "stale", &[]);

    // An Authorization header is never the person: 401.
    let a = send(
        &app,
        "GET",
        tokens,
        &[("host", LOGIN_HOST), ("authorization", &bearer)],
        b"",
    )
    .await;
    problem(&a, StatusCode::UNAUTHORIZED, "unauthenticated", &[]);

    // Revoked: its next call is refused, and it is gone from the list.
    let a = revoke(&app, &alice, &format!("{tokens}/{id}"), &etag).await;
    assert_eq!(a.status, StatusCode::NO_CONTENT, "{}", a.body);
    let a = mcp(&app, &[&bearer], "tools/list", json!({})).await;
    assert_eq!(a.status, StatusCode::UNAUTHORIZED, "{}", a.body);
    let list = me(&app, &alice, "GET", tokens, None).await.json();
    assert_eq!(list["items"], json!([]));
    let a = revoke(&app, &alice, &format!("{tokens}/{id}"), "*").await;
    problem(&a, StatusCode::NOT_FOUND, "not_found", &[]);

    // Audited as alice.
    assert_eq!(
        audited(&state, "connector_token.created").await,
        [(alice_id.clone(), id.clone())]
    );
    assert_eq!(
        audited(&state, "connector_token.revoked").await,
        [(alice_id, id)]
    );
}

#[tokio::test]
async fn a_person_kills_lifts_and_revokes_their_apps() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _, _) = login_state(dir.path()).await;
    let (alice, alice_id) = user(&state, "alice", &["ops"]).await;
    let (bob, bob_id) = user(&state, "bob", &["ops"]).await;
    client(&state, "app-b", "App B", &[HB]).await;
    let app = crate::http::router(state.clone());
    let apps = "/api/v1/me/apps";

    // A consent: the app is listed with its agent; bob has none.
    let code = code_for(&app, &alice, "app-b", HB).await;
    assert!(!code.is_empty());
    let list = me(&app, &alice, "GET", apps, None).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    let item = list.json()["items"][0].clone();
    assert_eq!(item["name"], "App B");
    assert_eq!(item["client_id"], "app-b");
    assert_eq!(item["kind"], "registered");
    assert_eq!(item["targets"], Value::Null);
    assert_eq!(item["killed"], Value::Null);
    let grant = item["id"].as_str().unwrap().to_owned();
    let agent = item["agent"].as_str().unwrap().to_owned();
    assert!(agent.starts_with("mc-") && agent.ends_with(&format!("/for:{alice_id}")));
    assert_eq!(
        me(&app, &bob, "GET", apps, None).await.json()["items"],
        json!([])
    );

    // Kill: another's agent is 404; alice's answers the kill, enforced, named as she is.
    let kill = format!("/api/v1/me/agents/{}/kill", seg(&agent));
    let lift = format!("/api/v1/me/agents/{}/lift", seg(&agent));
    let a = me(&app, &bob, "POST", &kill, None).await;
    problem(&a, StatusCode::NOT_FOUND, "not_found", &[]);
    let a = me(
        &app,
        &alice,
        "POST",
        &kill,
        Some(json!({"reason": "lunch"})),
    )
    .await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    let killed = a.json();
    assert_eq!(killed["agent"], agent.as_str());
    assert_eq!(killed["kind"], "client");
    assert_eq!(killed["by"], alice_id.as_str());
    assert_eq!(killed["by_who"], "alice@example.test");
    assert_eq!(killed["reason"], "lunch");
    assert!(killed["done_at"].is_string(), "{killed}");
    let item = me(&app, &alice, "GET", apps, None).await.json()["items"][0].clone();
    assert_eq!(item["killed"]["liftable"], true, "{item}");
    assert_eq!(item["killed"]["by_who"], "alice@example.test");

    // Its calls are refused: a client token's tool call is agent_killed.
    let form = super::hosted_tests::code_form(&code, "app-b", HB);
    let issued = super::hosted_tests::token(&app, &form, &[]).await;
    let bearer = format!("Bearer {}", issued.json()["access_token"].as_str().unwrap());
    let a = mcp(
        &app,
        &[&bearer],
        "tools/call",
        json!({"name": "session_open", "arguments": {"target": "ops-box"}}),
    )
    .await;
    let (error, sc) = tool_result(&a);
    assert!(error && sc["code"] == "agent_killed", "{sc}");

    // Lift: 204, and again 204 (not killed); the item is active again.
    for _ in 0..2 {
        let a = me(&app, &alice, "POST", &lift, None).await;
        assert_eq!(a.status, StatusCode::NO_CONTENT, "{}", a.body);
    }
    let item = me(&app, &alice, "GET", apps, None).await.json()["items"][0].clone();
    assert_eq!(item["killed"], Value::Null);

    // An admin's kill is listed, not liftable, and lifting it is 403.
    crate::kills::kill_as(&state, &agent, &bob_id, "")
        .await
        .unwrap();
    let item = me(&app, &alice, "GET", apps, None).await.json()["items"][0].clone();
    assert_eq!(item["killed"]["liftable"], false, "{item}");
    assert_eq!(item["killed"]["by_who"], "bob@example.test");
    let a = me(&app, &alice, "POST", &lift, None).await;
    problem(&a, StatusCode::FORBIDDEN, "forbidden", &[]);
    assert!(state.kills.in_force(&agent).is_some());

    // Revoke: bob can't; alice's is gone, and the client's tokens with it.
    let uri = format!("{apps}/{grant}");
    let tag = me(&app, &alice, "GET", apps, None).await.json()["items"][0]["etag"]
        .as_str()
        .unwrap()
        .to_owned();
    let a = revoke(&app, &bob, &uri, &tag).await;
    problem(&a, StatusCode::NOT_FOUND, "not_found", &[]);
    let a = revoke(&app, &alice, &uri, "\"0\"").await;
    problem(&a, StatusCode::PRECONDITION_FAILED, "stale", &[]);
    let a = revoke(&app, &alice, &uri, &tag).await;
    assert_eq!(a.status, StatusCode::NO_CONTENT, "{}", a.body);
    assert_eq!(
        me(&app, &alice, "GET", apps, None).await.json()["items"],
        json!([])
    );

    // Audited as alice: her kill and lift, and the revoke.
    let mine = |rows: Vec<(String, String)>| rows.iter().filter(|(a, _)| *a == alice_id).count();
    assert_eq!(mine(audited(&state, "agent.killed").await), 1);
    assert_eq!(mine(audited(&state, "agent.lifted").await), 1);
    assert_eq!(mine(audited(&state, "consent.revoked").await), 1);
}

#[tokio::test]
async fn a_person_s_operations_take_a_sign_in_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _, _) = login_state(dir.path()).await;
    let app = crate::http::router(state.clone());
    for (method, uri) in [
        ("GET", "/api/v1/me/apps"),
        ("DELETE", "/api/v1/me/apps/g-000000000000000000000000"),
        ("GET", "/api/v1/me/connector-tokens"),
        ("POST", "/api/v1/me/connector-tokens"),
        (
            "DELETE",
            "/api/v1/me/connector-tokens/ct-000000000000000000000000",
        ),
        ("POST", "/api/v1/me/agents/dev/kill"),
        ("POST", "/api/v1/me/agents/dev/lift"),
        (
            "POST",
            "/api/v1/me/agent-sessions/sh-000000000000000000000000/lease",
        ),
        ("GET", "/api/v1/me/approvals"),
        ("GET", "/api/v1/me/approvals/ap-000000000000000000000000"),
        ("POST", "/api/v1/me/approvals/ap-000000000000000000000000"),
        (
            "GET",
            "/api/v1/me/approvals/ap-000000000000000000000000/screen",
        ),
        ("GET", "/api/v1/me/agent-sessions"),
    ] {
        // No sign-in: 401; a cross-site page: 403.
        let a = send(
            &app,
            method,
            uri,
            &[("host", LOGIN_HOST), ("sec-fetch-site", "same-origin")],
            b"",
        )
        .await;
        problem(&a, StatusCode::UNAUTHORIZED, "unauthenticated", &[]);
        let a = send(
            &app,
            method,
            uri,
            &[("host", LOGIN_HOST), ("sec-fetch-site", "cross-site")],
            b"",
        )
        .await;
        problem(&a, StatusCode::FORBIDDEN, "forbidden", &[]);
    }
}

#[tokio::test]
async fn a_list_s_cursor_holds_when_a_token_is_made_between_pages() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _, _) = login_state(dir.path()).await;
    let (alice, _) = user(&state, "alice", &["ops"]).await;
    let app = crate::http::router(state.clone());
    let tokens = "/api/v1/me/connector-tokens";
    let mint = |name: &str| json!({"name": name, "tools": ["shell_run"], "targets": ["ops-box"], "ttl_s": 3600});
    let mut made = Vec::new();
    for name in ["first", "second"] {
        let a = me(&app, &alice, "POST", tokens, Some(mint(name))).await;
        assert_eq!(a.status, StatusCode::CREATED, "{}", a.body);
        made.push(a.json()["id"].as_str().unwrap().to_owned());
    }

    // A page of one, then a newer token, then the rest: each of the two is read once, neither
    // repeated nor skipped (the newer one may come after the cursor, made in the same second).
    let first = me(&app, &alice, "GET", &format!("{tokens}?limit=1"), None)
        .await
        .json();
    let cursor = first["next_cursor"].as_str().unwrap().to_owned();
    let a = me(&app, &alice, "POST", tokens, Some(mint("third"))).await;
    assert_eq!(a.status, StatusCode::CREATED, "{}", a.body);
    let rest = me(
        &app,
        &alice,
        "GET",
        &format!("{tokens}?cursor={cursor}"),
        None,
    )
    .await
    .json();
    let read: Vec<String> = [&first, &rest]
        .iter()
        .flat_map(|page| page["items"].as_array().unwrap().clone())
        .map(|item| item["id"].as_str().unwrap().to_owned())
        .filter(|id| made.contains(id))
        .collect();
    let mut sorted = read.clone();
    sorted.sort();
    let mut want = made.clone();
    want.sort();
    assert_eq!(sorted, want, "read {read:?} of {made:?}");
}

/// The order `app_list` and the token lists have: the newer second first, and within one second
/// by id, whatever order the store gave them in. A check that makes two items within a second
/// reads the order as this rule, never as the order it made them in (19.oauth.flow did, and
/// failed whenever both of its grants were made in one second and the older one's id was lower).
#[test]
fn a_newest_first_list_orders_one_second_s_items_by_id() {
    let ids = |items: Vec<(i64, &str)>| -> Vec<String> {
        crate::me_agents_api::keyed(items, |(at, id)| (*at, (*id).to_owned()))
            .into_iter()
            .map(|(_, (_, id))| id.to_owned())
            .collect()
    };
    // The store's order within a second is the order they were made in, newest first: the list's
    // is by id, either way round.
    assert_eq!(ids(vec![(7, "g-c3"), (7, "g-67")]), ["g-67", "g-c3"]);
    assert_eq!(ids(vec![(7, "g-67"), (7, "g-c3")]), ["g-67", "g-c3"]);
    // A newer second comes first, whatever the ids.
    assert_eq!(ids(vec![(7, "g-67"), (8, "g-c3")]), ["g-c3", "g-67"]);
    assert_eq!(ids(vec![(8, "g-67"), (7, "g-c3")]), ["g-67", "g-c3"]);
    assert_eq!(
        ids(vec![(7, "g-b"), (9, "g-z"), (7, "g-a"), (8, "g-m")]),
        ["g-z", "g-m", "g-a", "g-b"]
    );
}
