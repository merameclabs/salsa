//! Connector tokens and consent narrowing in process: the connector token API, `/mcp`
//! with connector tokens, and a consent's targets.

use std::sync::atomic::Ordering;

use axum::Router;
use axum::http::StatusCode;
use serde_json::{Value, json};

use super::hosted_tests::token as token_request;
use super::hosted_tests::{
    allow, api_error, client, closes, code_for, code_form, consent_api, mcp, query, request_id,
    tool_result, user, www,
};
use super::mine_tests::problem;
use super::tests::{Answer, LOGIN_HOST, dev_state, login_state, now, send};
use crate::AppState;

const PUBLIC: &str = "https://localhost:8444";
const HB: &str = "https://app-b.example/cb";
/// The contract's `connector_token_list` and `connector_token_create`.
const TOKENS: &str = "/api/v1/me/connector-tokens";

/// A same-origin page request as the user with session `token`.
async fn page(app: &Router, token: &str, method: &str, uri: &str, body: &[u8]) -> Answer {
    let cookie = format!("__Host-salsa_session={token}");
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
        body,
    )
    .await
}

/// Mints a token as `cookie`'s user: the answer.
async fn mint(app: &Router, cookie: &str, body: Value) -> Answer {
    page(app, cookie, "POST", TOKENS, body.to_string().as_bytes()).await
}

/// A token for `tools` on `targets`: the token and its id.
pub(super) async fn minted(
    app: &Router,
    cookie: &str,
    name: &str,
    tools: &[&str],
    targets: &[&str],
) -> (String, String) {
    let answer = mint(
        app,
        cookie,
        json!({"name": name, "tools": tools, "targets": targets, "ttl_s": 3600}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    let body = answer.json();
    (
        body["token"].as_str().unwrap().to_owned(),
        body["id"].as_str().unwrap().to_owned(),
    )
}

/// How many unexpired tokens `users` have.
async fn rows(state: &AppState, users: &[&str]) -> usize {
    let users: Vec<String> = users.iter().map(|u| (*u).to_owned()).collect();
    state
        .db
        .run(move |s| {
            let mut n = 0;
            for u in &users {
                n += s.connector_tokens(u, now())?.len();
            }
            Ok(n)
        })
        .await
        .unwrap()
}

async fn audit(state: &AppState) -> Vec<salsa_control::audit::Entry> {
    state.audit.written().await;
    state.db.run(|s| s.audit_entries(0)).await.unwrap()
}

/// `connector_token_revoke` of `id` as the user with session `token`, with `If-Match: tag`.
async fn revoke(app: &Router, token: &str, id: &str, tag: &str) -> Answer {
    super::mine_tests::revoke(app, token, &format!("{TOKENS}/{id}"), tag).await
}

#[tokio::test]
async fn connector_token_api_follows_the_rules() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _, _) = login_state(dir.path()).await;
    let (alice, alice_id) = user(&state, "alice", &["ops", "lab"]).await;
    let (bob, bob_id) = user(&state, "bob", &["lab"]).await;
    let app = crate::http::router(state.clone());
    let (logs, _guard) = crate::testlog::Logs::capture();
    let ids = [alice_id.as_str(), bob_id.as_str()];

    // Every refusal: 400 invalid_request (413 for a big body), naming the member by its JSON
    // Pointer, nothing stored. A target the user may not use is the store's, with its reason.
    let good = json!({"name": "x", "tools": ["shell_run"], "targets": ["ops-box"], "ttl_s": 3600});
    let with = |name: &str, value: Value| {
        let mut b = good.clone();
        b[name] = value;
        b
    };
    let without = |name: &str| {
        let mut b = good.clone();
        b.as_object_mut().unwrap().remove(name);
        b
    };
    let cases: Vec<(String, &str)> = vec![
        ("[]".into(), ""),
        ("not json".into(), ""),
        (with("x", json!(1)).to_string(), "/x"),
        (without("name").to_string(), "/name"),
        (without("tools").to_string(), "/tools"),
        (without("targets").to_string(), "/targets"),
        (without("ttl_s").to_string(), "/ttl_s"),
        (with("name", json!("")).to_string(), "/name"),
        (with("name", json!("n".repeat(65))).to_string(), "/name"),
        (with("name", json!("a\nb")).to_string(), "/name"),
        (with("name", json!(5)).to_string(), "/name"),
        (with("tools", json!([])).to_string(), "/tools"),
        (with("tools", json!("shell_run")).to_string(), "/tools"),
        (with("tools", json!(["session_open"])).to_string(), "/tools"),
        (
            with("tools", json!(["shell_run", "shell_run"])).to_string(),
            "/tools",
        ),
        (with("tools", json!([1])).to_string(), "/tools"),
        (with("targets", json!([])).to_string(), "/targets"),
        (
            with("targets", json!(["ops-box", "ops-box"])).to_string(),
            "/targets",
        ),
        (
            with(
                "targets",
                json!((0..33).map(|i| format!("t{i}")).collect::<Vec<_>>()),
            )
            .to_string(),
            "/targets",
        ),
        (with("targets", json!(["nope-box"])).to_string(), "/targets"),
        (with("ttl_s", json!(299)).to_string(), "/ttl_s"),
        (with("ttl_s", json!(86_401)).to_string(), "/ttl_s"),
        (with("ttl_s", json!("3600")).to_string(), "/ttl_s"),
        (with("ttl_s", json!(3600.5)).to_string(), "/ttl_s"),
    ];
    for (body, pointer) in &cases {
        let answer = page(&app, &alice, "POST", TOKENS, body.as_bytes()).await;
        problem(
            &answer,
            StatusCode::BAD_REQUEST,
            "invalid_request",
            &[pointer],
        );
    }
    let answer = mint(&app, &alice, with("targets", json!(["nope-box"]))).await;
    assert!(
        answer.body.contains("you may not use target nope-box"),
        "{}",
        answer.body
    );
    // bob may not use ops-box, whether or not it exists.
    let answer = mint(&app, &bob, good.clone()).await;
    problem(
        &answer,
        StatusCode::BAD_REQUEST,
        "invalid_request",
        &["/targets"],
    );
    assert!(
        answer.body.contains("you may not use target ops-box"),
        "{}",
        answer.body
    );
    let big = with("name", json!("x".repeat(5000)));
    let answer = mint(&app, &alice, big).await;
    problem(
        &answer,
        StatusCode::PAYLOAD_TOO_LARGE,
        "invalid_request",
        &[""],
    );
    assert_eq!(rows(&state, &ids).await, 0, "nothing stored");

    // A mint's answer: exactly its members, in order; the tools in the file's order, the targets
    // sorted, and expires_at − created_at exactly ttl_s.
    let answer = mint(
        &app,
        &alice,
        json!({"name": "nightly", "tools": ["fs_read", "shell_run"], "targets": ["ops-box", "lab-box"], "ttl_s": 3600}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    let body = answer.json();
    let keys: Vec<&str> = body
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "id",
            "agent",
            "token",
            "name",
            "tools",
            "targets",
            "created_at",
            "expires_at"
        ]
    );
    let token = body["token"].as_str().unwrap().to_owned();
    let id = body["id"].as_str().unwrap().to_owned();
    assert!(salsa_control::oauth::connector::well_formed(&token));
    assert_eq!(body["agent"], format!("{id}/for:{alice_id}"));
    assert_eq!(body["tools"], json!(["shell_run", "fs_read"]));
    assert_eq!(body["targets"], json!(["lab-box", "ops-box"]));
    let at = |v: &Value| salsa_control::store::parse_rfc3339(v.as_str().unwrap()).unwrap();
    assert_eq!(at(&body["expires_at"]) - at(&body["created_at"]), 3600);

    // The list: alice's, never the token; bob's empty.
    let answer = page(&app, &alice, "GET", TOKENS, b"").await;
    assert_eq!(answer.status, StatusCode::OK);
    let list = answer.json();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["next_cursor"], Value::Null);
    let item = &list["items"][0];
    let keys: Vec<&str> = item
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "id",
            "name",
            "tools",
            "targets",
            "created_at",
            "expires_at",
            "last_used_at",
            "agent",
            "sessions",
            "jobs",
            "killed",
            "etag"
        ]
    );
    assert_eq!(
        (item["id"].as_str(), item["last_used_at"].clone()),
        (Some(id.as_str()), Value::Null)
    );
    let tag = item["etag"].as_str().unwrap().to_owned();
    assert!(!answer.body.contains(&token));
    assert_eq!(
        page(&app, &bob, "GET", TOKENS, b"").await.json(),
        json!({"items": [], "next_cursor": null})
    );

    // The audit entry, without the token.
    let entries = audit(&state).await;
    let created = entries.last().unwrap();
    assert_eq!(
        (
            created.action.as_str(),
            created.actor.as_str(),
            created.subject.as_str()
        ),
        ("connector_token.created", alice_id.as_str(), id.as_str())
    );
    assert_eq!(created.detail["tools"], json!(["shell_run", "fs_read"]));
    assert_eq!(created.detail["targets"], json!(["lab-box", "ops-box"]));

    // Revoking: no If-Match (428), another tag (412) or a query (400) revokes nothing; another
    // user's or an unknown token's is 404; then 204, its sessions closed and their count
    // audited.
    let mine = format!("{TOKENS}/{id}");
    let answer = page(&app, &alice, "DELETE", &mine, b"").await;
    problem(
        &answer,
        StatusCode::PRECONDITION_REQUIRED,
        "precondition_required",
        &[],
    );
    let answer = revoke(&app, &alice, &id, "\"0\"").await;
    problem(&answer, StatusCode::PRECONDITION_FAILED, "stale", &[]);
    let answer = super::mine_tests::revoke(&app, &alice, &format!("{mine}?id={id}"), "*").await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.body);
    assert_eq!(answer.json()["code"], "invalid_request", "{}", answer.body);
    let answer = revoke(&app, &bob, &id, "*").await;
    problem(&answer, StatusCode::NOT_FOUND, "not_found", &[]);
    let answer = revoke(&app, &alice, "ct-000000000000000000000000", "*").await;
    problem(&answer, StatusCode::NOT_FOUND, "not_found", &[]);
    assert_eq!(rows(&state, &ids).await, 1, "nothing revoked");
    let owner = format!("{id}/for:{alice_id}");
    let (s1, c1) = state.agents.insert_for_test(&owner, "ops-box");
    let (s2, c2) = state.agents.insert_for_test(&owner, "lab-box");
    let (other, c3) = state.agents.insert_for_test(&alice_id, "ops-box");
    let answer = revoke(&app, &alice, &id, &tag).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.body);
    assert!(
        closes(&c1).await && closes(&c2).await,
        "its sessions were closed"
    );
    assert!(!c3.load(Ordering::SeqCst), "the user's own session stays");
    let revoked = audit(&state).await.pop().unwrap();
    assert_eq!(
        (
            revoked.action.as_str(),
            revoked.actor.as_str(),
            revoked.subject.as_str()
        ),
        ("connector_token.revoked", alice_id.as_str(), id.as_str())
    );
    assert_eq!(revoked.detail, json!({"name": "nightly", "sessions": 2}));
    assert_eq!(
        page(&app, &alice, "GET", TOKENS, b"").await.json(),
        json!({"items": [], "next_cursor": null})
    );
    let answer = revoke(&app, &alice, &id, "*").await;
    problem(&answer, StatusCode::NOT_FOUND, "not_found", &[]);

    // The cap: 50 unexpired tokens, then the 51st is refused, storing nothing.
    for i in 0..50 {
        minted(
            &app,
            &alice,
            &format!("cap-{i}"),
            &["shell_run"],
            &["ops-box"],
        )
        .await;
    }
    let before = rows(&state, &ids).await;
    let answer = mint(&app, &alice, good.clone()).await;
    problem(&answer, StatusCode::BAD_REQUEST, "invalid_request", &[""]);
    assert_eq!(rows(&state, &ids).await, before);
    // bob's cap is his own.
    minted(&app, &bob, "bobs", &["shell_run"], &["lab-box"]).await;

    // The logs name the token's id, never the token.
    let text = logs.text();
    assert!(text.contains("connector token created"), "{text}");
    assert!(text.contains("connector token revoked"), "{text}");
    assert!(!text.contains(&token), "a log line holds the token");
    drop((s1, s2, other));

    // The old page's routes are gone: 404 from the router, signed in or not.
    let old = [
        ("GET", "/api/oauth/connector-tokens"),
        ("POST", "/api/oauth/connector-tokens"),
        ("POST", "/api/oauth/connector-tokens/revoke"),
    ];
    for (method, uri) in old {
        for token in [alice.as_str(), ""] {
            let answer = page(&app, token, method, uri, b"{}").await;
            assert_eq!(
                answer.status,
                StatusCode::NOT_FOUND,
                "{method} {uri}: {}",
                answer.body
            );
        }
    }

    // --dev has none of the old routes, and its browser, no person, has no tokens (403).
    let dev = tempfile::tempdir().unwrap();
    let (dev_state, _) = dev_state(dev.path()).await;
    let dev_app = crate::http::router(dev_state);
    let dev_headers = [
        ("host", "localhost:8443"),
        ("sec-fetch-site", "same-origin"),
    ];
    for (method, uri) in old {
        let answer = send(&dev_app, method, uri, &dev_headers, b"{}").await;
        assert_eq!(
            answer.status,
            StatusCode::NOT_FOUND,
            "{method} {uri}: {}",
            answer.body
        );
    }
    for (method, uri, body) in [
        ("GET", TOKENS.to_owned(), String::new()),
        ("POST", TOKENS.to_owned(), good.to_string()),
        (
            "DELETE",
            format!("{TOKENS}/ct-000000000000000000000000"),
            String::new(),
        ),
    ] {
        let mut h = dev_headers.to_vec();
        h.extend([("if-match", "*"), ("content-type", "application/json")]);
        let answer = send(&dev_app, method, &uri, &h, body.as_bytes()).await;
        problem(&answer, StatusCode::FORBIDDEN, "forbidden", &[]);
    }
}

#[tokio::test]
async fn mcp_takes_connector_tokens_within_their_scope() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _, _) = login_state(dir.path()).await;
    let (alice, alice_id) = user(&state, "alice", &["ops", "lab"]).await;
    let (bob, _) = user(&state, "bob", &["lab"]).await;
    client(&state, "app-b", "App B", &[HB]).await;
    let app = crate::http::router(state.clone());
    let (token, id) = minted(
        &app,
        &alice,
        "nightly",
        &["shell_run", "fs_read"],
        &["ops-box"],
    )
    .await;
    let bearer = format!("Bearer {token}");

    // tools/list: exactly its tools, in the file's order, with session_open and session_close.
    let names = |answer: &Answer| -> Vec<String> {
        answer.json()["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let answer = mcp(&app, &[&bearer], "tools/list", json!({})).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    assert_eq!(
        names(&answer),
        ["session_open", "session_close", "shell_run", "fs_read"]
    );
    assert_eq!(answer.json()["result"]["cacheScope"], "private");
    // The scheme in any case, and RFC 6750's spaces.
    for auth in [format!("bearer {token}"), format!("BEARER  {token}")] {
        let answer = mcp(&app, &[&auth], "tools/list", json!({})).await;
        assert_eq!(answer.status, StatusCode::OK, "{auth}: {}", answer.body);
    }
    // A client token's list is whole, and so is a service principal's.
    let code = code_for(&app, &alice, "app-b", HB).await;
    let ct = token_request(&app, &code_form(&code, "app-b", HB), &[]).await;
    let client_bearer = format!("Bearer {}", ct.json()["access_token"].as_str().unwrap());
    let answer = mcp(&app, &[&client_bearer], "tools/list", json!({})).await;
    // Observe and act; request_human; annotate, eleven in all.
    assert_eq!(names(&answer).len(), 11);

    // The dispatch: a client token is never checked as a connector token, nor a connector token
    // as a client token (its prefix sends it to its own checks, whatever follows).
    let answer = mcp(&app, &[&client_bearer], "server/discover", json!({})).await;
    assert_eq!(answer.status, StatusCode::OK);
    let prm = format!("{PUBLIC}/.well-known/oauth-protected-resource/mcp");
    let bt = vec![format!(
        "Bearer error=\"invalid_token\", resource_metadata=\"{prm}\""
    )];
    let as_connector = format!("Bearer salsa_ct_{}", &client_bearer[7..]);
    let unknown = format!("Bearer salsa_ct_{}", "A".repeat(43));
    let (logs, _guard) = crate::testlog::Logs::capture();
    for (auth, what, reason) in [
        (
            as_connector.as_str(),
            "a client token with the prefix",
            "malformed",
        ),
        ("Bearer salsa_ct_short", "short", "malformed"),
        (unknown.as_str(), "unknown", "unknown"),
    ] {
        let answer = mcp(&app, &[auth], "server/discover", json!({})).await;
        assert_eq!(
            answer.status,
            StatusCode::UNAUTHORIZED,
            "{what}: {}",
            answer.body
        );
        assert_eq!(www(&answer), bt, "{what}");
        assert!(
            logs.text().contains(&format!("reason=\"{reason}\""))
                || logs.text().contains(&format!("reason={reason}")),
            "{what}"
        );
    }
    // Expired, then another audience: each names the token's id.
    let (expiring, expiring_id) =
        minted(&app, &alice, "expiring", &["shell_run"], &["ops-box"]).await;
    let eid = expiring_id.clone();
    state
        .db
        .run(move |s| {
            s.execute_batch(&format!(
                "UPDATE connector_tokens SET expires_at = {} WHERE id = '{eid}'",
                now() - 1
            ))
        })
        .await
        .unwrap();
    let answer = mcp(
        &app,
        &[&format!("Bearer {expiring}")],
        "server/discover",
        json!({}),
    )
    .await;
    assert_eq!(
        (answer.status, www(&answer)),
        (StatusCode::UNAUTHORIZED, bt.clone())
    );
    let text = logs.text();
    assert!(
        text.contains("expired") && text.contains(&expiring_id),
        "{text}"
    );
    let (other, other_id) = minted(&app, &alice, "other", &["shell_run"], &["ops-box"]).await;
    let oid = other_id.clone();
    state
        .db
        .run(move |s| {
            s.execute_batch(&format!(
                "UPDATE connector_tokens SET audience = 'https://other.example/mcp' WHERE id = '{oid}'"
            ))
        })
        .await
        .unwrap();
    let answer = mcp(
        &app,
        &[&format!("Bearer {other}")],
        "server/discover",
        json!({}),
    )
    .await;
    assert_eq!(
        (answer.status, www(&answer)),
        (StatusCode::UNAUTHORIZED, bt.clone())
    );
    assert!(logs.text().contains("audience") && logs.text().contains(&other_id));
    // Sent as DPoP, it fails DPoP's checks.
    let answer = mcp(
        &app,
        &[&format!("DPoP {token}")],
        "server/discover",
        json!({}),
    )
    .await;
    assert_eq!(
        www(&answer),
        ["DPoP error=\"invalid_token\", algs=\"ES256\""]
    );

    // A tool outside its tools: forbidden, before its arguments are read.
    for (tool, args) in [
        (
            "fs_write",
            json!({"handle": "sh-000000000000000000000000", "path": "/tmp/x", "if_match": "absent", "content": "x"}),
        ),
        ("fs_write", json!({"nonsense": 1})),
        (
            "shell_write",
            json!({"handle": "sh-000000000000000000000000", "job": "j-000000000000000000000000", "chars": "x"}),
        ),
        ("wait_event", json!({})),
    ] {
        let (error, sc) = tool_result(
            &mcp(
                &app,
                &[&bearer],
                "tools/call",
                json!({"name": tool, "arguments": args}),
            )
            .await,
        );
        assert!(error, "{tool}");
        assert_eq!(sc["code"], "forbidden", "{tool}");
        assert_eq!(
            sc["message"],
            format!("this connector token may not call {tool}")
        );
    }
    // Its tools reach their checks.
    let (error, sc) = tool_result(
        &mcp(
            &app,
            &[&bearer],
            "tools/call",
            json!({"name": "shell_run", "arguments": {"cmd": "true"}}),
        )
        .await,
    );
    assert!(error);
    assert_eq!(sc["code"], "invalid_request", "{sc}");

    // Targets: the user's ∩ the token's. lab-box is alice's but not the token's.
    let (error, sc) = tool_result(
        &mcp(
            &app,
            &[&bearer],
            "tools/call",
            json!({"name": "session_open", "arguments": {"target": "lab-box", "open_key": "k"}}),
        )
        .await,
    );
    assert!(error);
    assert_eq!(sc["code"], "not_found");
    // It names the targets the token may open, and nothing of alice's others.
    assert_eq!(
        sc["message"],
        "no target is named \"lab-box\". You may open: ops-box (ssh)"
    );

    // The principal ct-…/for:u-… owns its sessions; nobody else finds them.
    let owner = format!("{id}/for:{alice_id}");
    let (agent, closed) = state.agents.insert_for_test(&owner, "ops-box");
    let close = json!({"name": "session_close", "arguments": {"handle": agent.handle}});
    let (error, _) = tool_result(&mcp(&app, &[&client_bearer], "tools/call", close.clone()).await);
    assert!(error, "the client isn't the token");
    // The cap: sudo_secret_ref is forbidden.
    let sudo = json!({"name": "shell_run", "arguments": {"handle": agent.handle, "cmd": "true",
        "sudo": true, "sudo_secret_ref": "dev-sudo"}});
    let (error, sc) = tool_result(&mcp(&app, &[&bearer], "tools/call", sudo).await);
    assert!(error);
    assert_eq!(
        (sc["code"].as_str(), sc["message"].as_str()),
        (
            Some("forbidden"),
            Some("sudo_secret_ref isn't available to hosted MCP clients")
        )
    );
    // on_behalf_of names nobody: it is an argument no tool has.
    let obo = json!({"name": "shell_run", "arguments": {"handle": agent.handle, "cmd": "true",
        "on_behalf_of": alice_id}});
    let (error, sc) = tool_result(&mcp(&app, &[&bearer], "tools/call", obo).await);
    assert!(error);
    assert_eq!(sc["code"], "invalid_request");
    let (error, sc) = tool_result(&mcp(&app, &[&bearer], "tools/call", close).await);
    assert!(!error, "{sc}");
    assert!(closes(&closed).await);

    // /api/v1 refuses it as any Bearer token: the scheme refusal.
    let answer = send(
        &app,
        "GET",
        "/api/v1/sessions",
        &[("host", LOGIN_HOST), ("authorization", &bearer)],
        b"",
    )
    .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.headers["www-authenticate"], "DPoP algs=\"ES256\"");

    // bob's token isn't alice's: his list holds only his.
    let (bob_token, _) = minted(&app, &bob, "bobs", &["wait_event"], &["lab-box"]).await;
    let answer = mcp(
        &app,
        &[&format!("Bearer {bob_token}")],
        "tools/list",
        json!({}),
    )
    .await;
    assert_eq!(
        names(&answer),
        ["session_open", "session_close", "wait_event"]
    );
    // Revoked: the next request is refused (unknown).
    let answer = revoke(&app, &alice, &id, "*").await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    let answer = mcp(&app, &[&bearer], "tools/list", json!({})).await;
    assert_eq!(
        (answer.status, www(&answer)),
        (StatusCode::UNAUTHORIZED, bt)
    );
    assert!(!logs.text().contains(&token), "a log line holds the token");
}

#[tokio::test]
async fn consent_may_narrow_targets() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _, _) = login_state(dir.path()).await;
    let (alice, _) = user(&state, "alice", &["ops", "lab"]).await;
    let (bob, _) = user(&state, "bob", &["lab"]).await;
    client(&state, "app-b", "App B", &[HB]).await;
    let app = crate::http::router(state.clone());

    // The decision bodies: each refused one is 400, and the request still waits for a decision.
    let id = request_id(&super::hosted_tests::authorize(&app, &query("app-b", HB, &[])).await);
    let answer = consent_api(&app, &alice, &id, None).await;
    assert_eq!(answer.json()["targets"], json!(["lab-box", "ops-box"]));
    let consent_answer = answer.json();
    for raw in [
        r#"{"decision": "allow", "targets": []}"#,
        r#"{"decision": "allow", "targets": ["nope-box"]}"#,
        r#"{"decision": "allow", "targets": ["ops-box", "ops-box"]}"#,
        r#"{"decision": "allow", "targets": "ops-box"}"#,
        r#"{"decision": "allow", "targets": [1]}"#,
        r#"{"decision": "deny", "targets": ["ops-box"]}"#,
        r#"{"decision": "allow", "targets": ["ops-box"], "x": 1}"#,
        r#"{"decision": "allow", "x": 1}"#,
        r#"{"targets": ["ops-box"]}"#,
    ] {
        let answer = consent_api(&app, &alice, &id, Some(raw)).await;
        api_error(&answer, StatusCode::BAD_REQUEST, "invalid_request");
        let again = consent_api(&app, &alice, &id, None).await;
        assert_eq!(
            again.json(),
            consent_answer,
            "{raw}: the request still waits"
        );
    }
    let too_many = json!({"decision": "allow", "targets": (0..33).map(|i| format!("t{i}")).collect::<Vec<_>>()});
    let answer = consent_api(&app, &alice, &id, Some(&too_many.to_string())).await;
    api_error(&answer, StatusCode::BAD_REQUEST, "invalid_request");

    // A new grant narrowed to ops-box.
    let answer = consent_api(
        &app,
        &alice,
        &id,
        Some(r#"{"decision": "allow", "targets": ["ops-box"]}"#),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let location = answer.json()["location"].as_str().unwrap().to_owned();
    let code = url::Url::parse(&location)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == "code")
        .unwrap()
        .1
        .into_owned();
    let issued = token_request(&app, &code_form(&code, "app-b", HB), &[]).await;
    let bearer = format!("Bearer {}", issued.json()["access_token"].as_str().unwrap());
    let open = |target: &str, key: &str| json!({"name": "session_open", "arguments": {"target": target, "open_key": key}});
    let (error, sc) =
        tool_result(&mcp(&app, &[&bearer], "tools/call", open("lab-box", "k1")).await);
    assert!(error);
    assert_eq!(sc["code"], "not_found");
    // The grant's targets in `app_list`, after its last use.
    let grants = |cookie: String| {
        let app = app.clone();
        async move {
            let list = page(&app, &cookie, "GET", "/api/v1/me/apps", b"")
                .await
                .json();
            assert_eq!(list["next_cursor"], Value::Null, "{list}");
            list["items"].clone()
        }
    };
    let g = grants(alice.clone()).await;
    let keys: Vec<&str> = g[0]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "id",
            "client_id",
            "name",
            "kind",
            "assurance",
            "created_at",
            "last_used_at",
            "targets",
            "agent",
            "sessions",
            "jobs",
            "killed",
            "etag"
        ]
    );
    assert_eq!(g[0]["targets"], json!(["ops-box"]));

    // A remembered consent keeps them.
    let id = request_id(&super::hosted_tests::authorize(&app, &query("app-b", HB, &[])).await);
    let answer = consent_api(&app, &alice, &id, None).await;
    assert_eq!(answer.json()["state"], "redirect", "{}", answer.body);
    assert_eq!(
        grants(alice.clone()).await[0]["targets"],
        json!(["ops-box"])
    );

    // A re-consent without targets widens them: the older token's next session_open follows.
    let id = request_id(
        &super::hosted_tests::authorize(&app, &query("app-b", HB, &[("prompt", Some("consent"))]))
            .await,
    );
    consent_api(&app, &alice, &id, None).await;
    let answer = consent_api(&app, &alice, &id, allow()).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(grants(alice.clone()).await[0]["targets"], Value::Null);
    let (error, sc) =
        tool_result(&mcp(&app, &[&bearer], "tools/call", open("lab-box", "k2")).await);
    // The target exists and is now allowed: the adapter never starts in these tests, so the
    // open fails past the rights check, never as not_found.
    assert!(error);
    assert_ne!(sc["code"], "not_found", "{sc}");
    // Narrowed again to lab-box: ops-box goes at the next request.
    let id = request_id(
        &super::hosted_tests::authorize(&app, &query("app-b", HB, &[("prompt", Some("consent"))]))
            .await,
    );
    consent_api(&app, &alice, &id, None).await;
    let answer = consent_api(
        &app,
        &alice,
        &id,
        Some(r#"{"decision": "allow", "targets": ["lab-box"]}"#),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    let (error, sc) =
        tool_result(&mcp(&app, &[&bearer], "tools/call", open("ops-box", "k3")).await);
    assert!(error);
    assert_eq!(sc["code"], "not_found");
    // Still one grant, and consent.granted only once.
    assert_eq!(grants(alice.clone()).await.as_array().unwrap().len(), 1);
    let granted = audit(&state)
        .await
        .iter()
        .filter(|e| e.action == "consent.granted")
        .count();
    assert_eq!(granted, 1);

    // bob: only his targets; one he may not use is refused; his grant apart from alice's.
    let id = request_id(&super::hosted_tests::authorize(&app, &query("app-b", HB, &[])).await);
    let answer = consent_api(&app, &bob, &id, None).await;
    assert_eq!(answer.json()["targets"], json!(["lab-box"]));
    let answer = consent_api(
        &app,
        &bob,
        &id,
        Some(r#"{"decision": "allow", "targets": ["ops-box"]}"#),
    )
    .await;
    api_error(&answer, StatusCode::BAD_REQUEST, "invalid_request");
    let answer = consent_api(&app, &bob, &id, allow()).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(grants(bob.clone()).await[0]["targets"], Value::Null);
    assert_eq!(
        grants(alice.clone()).await[0]["targets"],
        json!(["lab-box"])
    );
}
