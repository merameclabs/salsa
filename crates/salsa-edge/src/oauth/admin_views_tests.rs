//! Agents' access for admins, in process: hosted clients, every
//! person's connector tokens and the server's settings under `/api/v1/admin/`, as the app calls
//! them.

use std::sync::Arc;

use axum::Router;
use axum::http::StatusCode;
use serde_json::{Value, json};

use super::hosted_tests::{code_for, code_form, mcp, token, tool_result, user};
use super::tests::{Answer, LOGIN_HOST, login_state, send};
use crate::AppState;

const HC: &str = "https://app-c.example/cb";

/// Login mode, with `[admin] roles` as a config without the table has it.
async fn admins(dir: &std::path::Path) -> AppState {
    let (mut state, _, _) = login_state(dir).await;
    let mut config = (*state.config).clone();
    config.targets.admin_roles = vec!["admin".into()];
    state.config = Arc::new(config);
    state
}

/// A same-origin request of the app as the user with session `token`, with more headers.
async fn call(
    app: &Router,
    token: &str,
    method: &str,
    uri: &str,
    more: &[(&str, &str)],
    body: Option<Value>,
) -> Answer {
    let cookie = format!("__Host-salsa_session={token}");
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let mut headers = vec![
        ("host", LOGIN_HOST),
        ("sec-fetch-site", "same-origin"),
        ("cookie", cookie.as_str()),
        ("content-type", "application/json"),
    ];
    headers.extend_from_slice(more);
    send(app, method, uri, &headers, body.as_bytes()).await
}

/// A problem's status and code, and the pointers its `errors` name.
fn problem(a: &Answer, status: StatusCode, code: &str, pointers: &[&str]) {
    assert_eq!(a.status, status, "{}", a.body);
    let j = a.json();
    assert_eq!(j["code"], code, "{j}");
    let named: Vec<&str> = j["errors"]
        .as_array()
        .map(|errors| errors.iter().map(|e| e["name"].as_str().unwrap()).collect())
        .unwrap_or_default();
    assert_eq!(named, pointers, "{j}");
}

/// The audit entries with `action`, as (actor, subject, detail).
async fn audited(state: &AppState, action: &str) -> Vec<(String, String, Value)> {
    state.audit.written().await;
    state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.action == action)
        .map(|e| (e.actor, e.subject, e.detail))
        .collect()
}

fn seg(id: &str) -> String {
    url::form_urlencoded::byte_serialize(id.as_bytes()).collect()
}

#[tokio::test]
async fn an_admin_pre_registers_lists_and_removes_hosted_clients() {
    let dir = tempfile::tempdir().unwrap();
    let state = admins(dir.path()).await;
    let (dave, dave_id) = user(&state, "dave", &["admin"]).await;
    let (alice, alice_id) = user(&state, "alice", &["ops"]).await;
    let app = crate::http::router(state.clone());
    let clients = "/api/v1/admin/clients";
    let c = "/api/v1/admin/clients/app-c";
    let body = json!({"name": "App C", "redirect_uris": [HC]});

    // Someone who isn't an admin is refused, whatever the request, and nothing is made.
    for (method, uri, b) in [
        ("GET", clients, None),
        ("PUT", c, Some(body.clone())),
        ("DELETE", c, None),
    ] {
        let a = call(
            &app,
            &alice,
            method,
            uri,
            &[("if-none-match", "*"), ("if-match", "*")],
            b,
        )
        .await;
        problem(&a, StatusCode::FORBIDDEN, "forbidden", &[]);
    }

    // A pre-registration: its precondition, its name's rule, each bad member named.
    let a = call(&app, &dave, "PUT", c, &[], Some(body.clone())).await;
    problem(
        &a,
        StatusCode::PRECONDITION_REQUIRED,
        "precondition_required",
        &[],
    );
    let a = call(
        &app,
        &dave,
        "PUT",
        "/api/v1/admin/clients/App_C",
        &[("if-none-match", "*")],
        Some(body.clone()),
    )
    .await;
    problem(&a, StatusCode::BAD_REQUEST, "invalid_request", &["name"]);
    let a = call(
        &app,
        &dave,
        "PUT",
        c,
        &[("if-none-match", "*")],
        Some(json!({"name": "", "redirect_uris": ["http://example.com/cb", HC, HC], "x": 1})),
    )
    .await;
    problem(
        &a,
        StatusCode::BAD_REQUEST,
        "invalid_request",
        &["/x", "/name", "/redirect_uris/0", "/redirect_uris/2"],
    );
    let made = call(
        &app,
        &dave,
        "PUT",
        c,
        &[("if-none-match", "*")],
        Some(body.clone()),
    )
    .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let made = made.json();
    assert_eq!(made["client_id"], "app-c");
    assert_eq!(made["kind"], "registered");
    assert_eq!(made["settings"], body);
    assert_eq!(made["grants"], json!([]));
    let a = call(
        &app,
        &dave,
        "PUT",
        c,
        &[("if-none-match", "*")],
        Some(body.clone()),
    )
    .await;
    problem(&a, StatusCode::PRECONDITION_FAILED, "exists", &[]);

    // Alice consents to it: the list shows her grant, by her email, with its agent.
    let code = code_for(&app, &alice, "app-c", HC).await;
    let issued = token(&app, &code_form(&code, "app-c", HC), &[]).await;
    let bearer = format!("Bearer {}", issued.json()["access_token"].as_str().unwrap());
    let a = mcp(&app, &[&bearer], "tools/list", json!({})).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    let list = call(&app, &dave, "GET", clients, &[], None).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    let list = list.json();
    assert_eq!(list["next_cursor"], Value::Null);
    let item = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["client_id"] == "app-c")
        .unwrap()
        .clone();
    let grant = &item["grants"][0];
    assert_eq!(grant["user"], alice_id.as_str());
    assert_eq!(grant["who"], "alice@example.test");
    let agent = grant["agent"].as_str().unwrap().to_owned();
    assert_eq!(
        agent,
        format!("{}/for:{alice_id}", made["id"].as_str().unwrap())
    );
    assert_eq!(grant["killed"], Value::Null);

    // The admin kills that person's agent from the list: shown as killed, liftable, by dave.
    let kill = format!("/api/v1/admin/agents/{}/kill", seg(&agent));
    let a = call(&app, &dave, "POST", &kill, &[], None).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    let a = mcp(
        &app,
        &[&bearer],
        "tools/call",
        json!({"name": "session_open", "arguments": {"target": "ops-box"}}),
    )
    .await;
    let (error, sc) = tool_result(&a);
    assert!(error && sc["code"] == "agent_killed", "{sc}");
    let item = call(&app, &dave, "GET", clients, &[], None).await.json()["items"][0].clone();
    assert_eq!(item["grants"][0]["killed"]["by_who"], "dave@example.test");
    assert_eq!(item["grants"][0]["killed"]["liftable"], true);
    let lift = format!("/api/v1/admin/agents/{}/lift", seg(&agent));
    let a = call(&app, &dave, "POST", &lift, &[], None).await;
    assert_eq!(a.status, StatusCode::NO_CONTENT, "{}", a.body);

    // A replace by tag keeps the grants; an old tag is 412.
    let tag = item["etag"].as_str().unwrap().to_owned();
    let renamed = json!({"name": "App C two", "redirect_uris": [HC]});
    let a = call(
        &app,
        &dave,
        "PUT",
        c,
        &[("if-match", &tag)],
        Some(renamed.clone()),
    )
    .await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    let replaced = a.json();
    assert_eq!(replaced["settings"], renamed);
    assert_eq!(replaced["grants"][0]["user"], alice_id.as_str());
    let a = call(&app, &dave, "PUT", c, &[("if-match", &tag)], Some(body)).await;
    problem(&a, StatusCode::PRECONDITION_FAILED, "stale", &[]);

    // Removed by tag: its token is refused at its next call, and it is gone.
    let a = call(&app, &dave, "DELETE", c, &[], None).await;
    problem(
        &a,
        StatusCode::PRECONDITION_REQUIRED,
        "precondition_required",
        &[],
    );
    let a = call(&app, &dave, "DELETE", c, &[("if-match", &tag)], None).await;
    problem(&a, StatusCode::PRECONDITION_FAILED, "stale", &[]);
    let now = replaced["etag"].as_str().unwrap();
    let a = call(&app, &dave, "DELETE", c, &[("if-match", now)], None).await;
    assert_eq!(a.status, StatusCode::NO_CONTENT, "{}", a.body);
    let a = mcp(&app, &[&bearer], "tools/list", json!({})).await;
    assert_eq!(a.status, StatusCode::UNAUTHORIZED, "{}", a.body);
    let list = call(&app, &dave, "GET", clients, &[], None).await.json();
    assert!(
        !list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["client_id"] == "app-c"),
        "{list}"
    );
    let a = call(&app, &dave, "DELETE", c, &[("if-match", "*")], None).await;
    problem(&a, StatusCode::NOT_FOUND, "not_found", &[]);

    // Each change audited as dave.
    let id = made["id"].as_str().unwrap();
    for (action, detail) in [
        (
            "client.added",
            json!({"client_id": "app-c", "name": "App C", "redirect_uris": [HC]}),
        ),
        (
            "client.changed",
            json!({"client_id": "app-c", "name": "App C two", "redirect_uris": [HC]}),
        ),
        ("client.removed", json!({"client_id": "app-c", "grants": 1})),
    ] {
        assert_eq!(
            audited(&state, action).await,
            [(dave_id.clone(), id.to_owned(), detail)],
            "{action}"
        );
    }
}

#[tokio::test]
async fn an_admin_lists_and_revokes_every_person_s_connector_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let state = admins(dir.path()).await;
    let (dave, dave_id) = user(&state, "dave", &["admin"]).await;
    let (alice, alice_id) = user(&state, "alice", &["ops"]).await;
    let (bob, _) = user(&state, "bob", &["ops"]).await;
    let app = crate::http::router(state.clone());
    let mine = "/api/v1/me/connector-tokens";
    let all = "/api/v1/admin/connector-tokens";
    let mut made = Vec::new();
    for (who, name) in [(&alice, "nightly"), (&bob, "backup")] {
        let body =
            json!({"name": name, "tools": ["shell_run"], "targets": ["ops-box"], "ttl_s": 3600});
        let a = call(&app, who, "POST", mine, &[], Some(body)).await;
        assert_eq!(a.status, StatusCode::CREATED, "{}", a.body);
        made.push(a.json());
    }
    let alice_token = made[0]["token"].as_str().unwrap().to_owned();
    let bob_token = made[1]["token"].as_str().unwrap().to_owned();
    let alice_ct = made[0]["id"].as_str().unwrap().to_owned();

    // Not an admin: 403.
    let a = call(&app, &alice, "GET", all, &[], None).await;
    problem(&a, StatusCode::FORBIDDEN, "forbidden", &[]);
    let a = call(
        &app,
        &alice,
        "DELETE",
        &format!("{all}/{alice_ct}"),
        &[("if-match", "*")],
        None,
    )
    .await;
    problem(&a, StatusCode::FORBIDDEN, "forbidden", &[]);

    // Every person's, with its person, never the token.
    let list = call(&app, &dave, "GET", all, &[], None).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    let list = list.json();
    assert!(!list.to_string().contains(&alice_token), "{list}");
    assert!(!list.to_string().contains(&bob_token), "{list}");
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{list}");
    let item = items.iter().find(|i| i["id"] == alice_ct.as_str()).unwrap();
    assert_eq!(item["user"], alice_id.as_str());
    assert_eq!(item["who"], "alice@example.test");
    assert_eq!(item["name"], "nightly");
    assert_eq!(item["agent"], format!("{alice_ct}/for:{alice_id}"));
    assert_eq!(item["killed"], Value::Null);
    let tag = item["etag"].as_str().unwrap().to_owned();
    // Paged: one at a time.
    let one = call(&app, &dave, "GET", &format!("{all}?limit=1"), &[], None)
        .await
        .json();
    assert_eq!(one["items"].as_array().unwrap().len(), 1);
    assert!(one["next_cursor"].is_string(), "{one}");

    // Revoked by tag: none is 428, another 412; then alice's token is refused at /mcp, bob's not.
    let uri = format!("{all}/{alice_ct}");
    let a = call(&app, &dave, "DELETE", &uri, &[], None).await;
    problem(
        &a,
        StatusCode::PRECONDITION_REQUIRED,
        "precondition_required",
        &[],
    );
    let a = call(&app, &dave, "DELETE", &uri, &[("if-match", "\"0\"")], None).await;
    problem(&a, StatusCode::PRECONDITION_FAILED, "stale", &[]);
    let a = call(&app, &dave, "DELETE", &uri, &[("if-match", &tag)], None).await;
    assert_eq!(a.status, StatusCode::NO_CONTENT, "{}", a.body);
    let a = mcp(
        &app,
        &[&format!("Bearer {alice_token}")],
        "tools/list",
        json!({}),
    )
    .await;
    assert_eq!(a.status, StatusCode::UNAUTHORIZED, "{}", a.body);
    let a = mcp(
        &app,
        &[&format!("Bearer {bob_token}")],
        "tools/list",
        json!({}),
    )
    .await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    let a = call(&app, &dave, "DELETE", &uri, &[("if-match", "*")], None).await;
    problem(&a, StatusCode::NOT_FOUND, "not_found", &[]);
    let left = call(&app, &dave, "GET", all, &[], None).await.json();
    assert_eq!(left["items"].as_array().unwrap().len(), 1, "{left}");

    // Audited as dave, the admin, not as alice.
    assert_eq!(
        audited(&state, "connector_token.revoked")
            .await
            .into_iter()
            .map(|(actor, subject, _)| (actor, subject))
            .collect::<Vec<_>>(),
        [(dave_id, alice_ct)]
    );
}

#[tokio::test]
async fn the_settings_show_the_budgets_and_never_a_secret() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = admins(dir.path()).await;
    // A secret in each place the configuration has one: [oidc]'s client secret, [tls]'s key (a
    // file, whose contents the edge never reads here), and a webhook witness's URL's userinfo,
    // path (as many webhooks keep theirs), query and fragment.
    let mut config = (*state.config).clone();
    config.targets.oidc = Some(crate::config::Oidc(Arc::new(
        salsa_control::oidc::Settings {
            issuer: "https://127.0.0.1:9/dex".into(),
            client_id: "salsa".into(),
            client_secret: salsa_control::oidc::ClientSecret::new(b"oidc-secret-value-1".to_vec()),
            scopes: vec!["openid".into()],
            extra_roots: Vec::new(),
        },
    )));
    config.targets.tls = Some(crate::config::TlsFiles {
        cert_file: "/etc/salsa/salsa.crt".into(),
        key_file: "/etc/salsa/salsa.key".into(),
    });
    config.targets.witnesses = vec![crate::config::Witness {
        name: "siem".into(),
        kind: crate::config::WitnessKind::Webhook {
            url: url::Url::parse(
                "https://anchors:webhook-password-2@siem.example/hooks/path-secret-5?token=query-secret-3#frag-secret-4",
            )
            .unwrap(),
            ca_file: None,
        },
    }];
    config.targets.limits.calls_per_minute = 600;
    // [budget]'s defaults are the host's as the config was read, not as the sandboxed edge sees it.
    config.targets.budget_defaults = crate::config::Budget {
        desktops: 12,
        encode_units: 34,
        lean_launch: true,
    };
    state.config = Arc::new(config);
    let (dave, _) = user(&state, "dave", &["admin"]).await;
    let (alice, _) = user(&state, "alice", &["ops"]).await;
    let app = crate::http::router(state.clone());
    let uri = "/api/v1/admin/settings";

    let a = call(&app, &alice, "GET", uri, &[], None).await;
    problem(&a, StatusCode::FORBIDDEN, "forbidden", &[]);
    let a = call(&app, &dave, "GET", &format!("{uri}?x=1"), &[], None).await;
    problem(&a, StatusCode::BAD_REQUEST, "invalid_request", &["x"]);

    let a = call(&app, &dave, "GET", uri, &[], None).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    for secret in [
        "oidc-secret-value-1",
        "webhook-password-2",
        "query-secret-3",
        "frag-secret-4",
        "path-secret-5",
        "anchors:",
    ] {
        assert!(!a.body.contains(secret), "{secret} in {}", a.body);
    }
    let doc = a.json();
    assert_eq!(doc["mode"], "login");
    let section = |table: &str| {
        doc["sections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["table"] == table)
            .unwrap_or_else(|| panic!("no {table} in {doc}"))
            .clone()
    };
    let keyed = |table: &str, key: &str| {
        section(table)["keys"]
            .as_array()
            .unwrap()
            .iter()
            .find(|k| k["key"] == key)
            .unwrap_or_else(|| panic!("no {table}.{key}"))
            .clone()
    };
    // The budgets, each with its default and range.
    assert_eq!(
        keyed("limits", "calls_per_minute"),
        json!({"key": "calls_per_minute", "value": 600, "default": 1200, "min": 1, "max": 100000, "redacted": false})
    );
    assert_eq!(keyed("limits", "sessions")["value"], 40);
    assert_eq!(keyed("limits", "jobs")["default"], 64);
    assert!(keyed("budget", "desktops")["value"].is_u64());
    assert_eq!(keyed("budget", "desktops")["default"], 12);
    assert_eq!(keyed("budget", "encode_units")["default"], 34);
    assert_eq!(
        keyed("budget", "lean_launch"),
        json!({"key": "lean_launch", "value": true, "default": true, "min": null, "max": null, "redacted": false})
    );
    // A secret is named, never shown.
    assert_eq!(keyed("oidc", "client_secret")["value"], Value::Null);
    assert_eq!(keyed("oidc", "client_secret")["redacted"], true);
    assert_eq!(keyed("oidc", "client_id")["value"], "salsa");
    assert_eq!(keyed("tls", "key_file")["value"], "/etc/salsa/salsa.key");
    let witness = section("witness");
    assert_eq!(witness["name"], "siem");
    let url = &witness["keys"][1];
    assert_eq!(url["value"], "https://siem.example/");
    assert_eq!(url["redacted"], true);
}

/// An admin's operations page (`admin_operations_get`): the confirmations waiting by approver, from
/// the store; the certificate the edge serves; an admin and a sysadmin read it, anyone else is 403.
#[tokio::test]
async fn the_operations_page_shows_what_needs_an_admin() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = admins(dir.path()).await;
    let mut config = (*state.config).clone();
    config.targets.sysadmin_roles = vec!["sys".into()];
    state.config = Arc::new(config);
    let (dave, _) = user(&state, "dave", &["admin"]).await;
    let (sam, _) = user(&state, "sam", &["sys"]).await;
    let (alice, alice_id) = user(&state, "alice", &["ops"]).await;
    let uri = "/api/v1/admin/operations";
    let app = crate::http::router(state.clone());

    // Plain HTTP so far, and nothing waits.
    let a = call(&app, &dave, "GET", uri, &[], None).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    let doc = a.json();
    assert_eq!(doc["node"], state.db.node());
    assert_eq!(doc["confirmations"], json!([]));
    assert_eq!(doc["certificate"], Value::Null);
    let disk = |member: &str| doc["disk"][member].as_u64().unwrap();
    assert!(disk("total_bytes") > 0 && disk("free_bytes") <= disk("total_bytes"));
    assert!(doc["disk"]["low"].is_boolean(), "{doc}");
    // No pace yet: a server just started.
    assert_eq!(doc["disk"]["full_in_hours"], Value::Null);
    assert!(
        doc["disk"]
            .as_object()
            .unwrap()
            .contains_key("full_in_hours")
    );

    // Two of alice's agent's calls held for her, one decided, one expired.
    let now = i64::try_from(salsa_control::store::now_ms()).unwrap();
    let row = |id: &str, created_ms: i64| salsa_control::approvals::ApprovalRow {
        seq: 0,
        id: id.into(),
        approver: alice_id.clone(),
        principal: format!("ct-0123456789abcdef01234567/for:{alice_id}"),
        run: String::new(),
        handle: String::new(),
        tool: "shell_run".into(),
        args: id.into(),
        node: String::new(),
        status: "pending".into(),
        created_ms,
        expires_ms: created_ms + 300_000,
        decided_ms: None,
        body: b"sealed".to_vec(),
        screen: None,
    };
    // And one held for an approver (approver role): any approver's.
    let for_approvers = salsa_control::approvals::ApprovalRow {
        approver: salsa_control::approvals::for_approvers(&alice_id),
        ..row("ap-e", now - 1000)
    };
    let rows = [
        row("ap-a", now - 5000),
        row("ap-b", now),
        row("ap-c", now),
        row("ap-d", now - 400_000),
        for_approvers,
    ];
    state
        .db
        .run(move |s| {
            for r in &rows {
                s.approval_insert(r, 16, now)?;
            }
            let decided = salsa_control::approvals::Move {
                from: "pending",
                to: "declined",
                live: true,
            };
            s.approval_move("ap-c", decided, now)?;
            Ok(())
        })
        .await
        .unwrap();
    let pin = crate::tls::test_served(dir.path(), &state);

    for token in [&dave, &sam] {
        let a = call(&app, token, "GET", uri, &[], None).await;
        assert_eq!(a.status, StatusCode::OK, "{}", a.body);
        let doc = a.json();
        assert_eq!(
            doc["confirmations"],
            json!([{
                "approver": "approvers:",
                "name": "any approver",
                "pending": 1,
                "oldest_at": salsa_control::store::rfc3339((now - 1000) / 1000),
            }, {
                "approver": alice_id,
                "name": "alice@example.test",
                "pending": 2,
                "oldest_at": salsa_control::store::rfc3339((now - 5000) / 1000),
            }])
        );
        let cert = &doc["certificate"];
        assert_eq!(
            (&cert["kind"], &cert["sha256"], &cert["due"]),
            (&json!("self_signed"), &json!(pin), &json!(false)),
            "{doc}"
        );
        assert_eq!(cert["days_left"], 396, "{doc}");
    }

    let a = call(&app, &alice, "GET", uri, &[], None).await;
    problem(&a, StatusCode::FORBIDDEN, "forbidden", &[]);
    let a = call(&app, &dave, "GET", &format!("{uri}?x=1"), &[], None).await;
    problem(&a, StatusCode::BAD_REQUEST, "invalid_request", &["x"]);
}
