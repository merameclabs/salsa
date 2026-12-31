// The required tests of agents' access for admins (Agents' access): service principals, the policy and
// the kill switch under /api/v1/admin/, included in the router tests (`http.rs`), with the app
// API's helpers (`app_api::tests`).

use serde_json::{Value, json};

use super::*;
use crate::app_api::tests::{
    Answer, LOGIN_HOST, SO, call, h, login_state, ok, problem, signed_in, with,
};

/// Login mode, with `[admin] roles` as a config without the table has it.
async fn login() -> (AppState, tempfile::TempDir, String) {
    let (mut state, root, sp) = login_state().await;
    let mut config = (*state.config).clone();
    config.targets.admin_roles = vec!["admin".into()];
    state.config = std::sync::Arc::new(config);
    (state, root, sp)
}

/// Login mode's browser headers with a sign-in cookie, and more.
fn browser(
    cookie: &(&'static str, String),
    more: &[(&'static str, &str)],
) -> Vec<(&'static str, String)> {
    let mut base = h(&[("host", LOGIN_HOST), SO]);
    base.extend(h(more));
    with(&base, std::slice::from_ref(cookie))
}

async fn send(
    app: &Router,
    method: &str,
    uri: &str,
    cookie: &(&'static str, String),
    more: &[(&'static str, &str)],
    body: Option<Value>,
) -> Answer {
    let mut headers = browser(cookie, more);
    if body.is_some() {
        headers.push(("content-type", "application/json".to_owned()));
    }
    call(app, method, uri, &headers, body.map(|b| b.to_string())).await
}

/// A new P-256 public key, as the app's browser makes one.
fn new_jwk() -> Value {
    salsa_control::oauth::client::ClientKey::from_pkcs8(
        &salsa_control::oauth::client::ClientKey::generate_pkcs8(),
    )
    .unwrap()
    .jwk()
    .to_value()
}

/// Every audit entry written so far, oldest first.
async fn entries(state: &AppState) -> Vec<salsa_control::audit::Entry> {
    state.audit.written().await;
    state.db.run(|s| s.audit_entries(0)).await.unwrap()
}

/// The entries with `action`, as (actor, subject, detail).
async fn audited(state: &AppState, action: &str) -> Vec<(String, String, Value)> {
    entries(state)
        .await
        .into_iter()
        .filter(|e| e.action == action)
        .map(|e| (e.actor, e.subject, e.detail))
        .collect()
}

#[tokio::test]
async fn an_admin_makes_changes_and_removes_service_principals_by_tag() {
    let (state, _root, _) = login().await;
    let (dave, dave_id) = signed_in(&state, "dave", &["admin"]).await;
    let (alice, _) = signed_in(&state, "alice", &["ops"]).await;
    let app = crate::http::router(state.clone());
    let p = "/api/v1/admin/principals/build-bot";
    let jwk = new_jwk();
    let body = json!({"jwk": jwk, "roles": ["ops", "lab"]});

    // Someone who isn't an admin is refused, whatever the request, and nothing is made.
    for (method, b) in [("GET", None), ("PUT", Some(body.clone())), ("DELETE", None)] {
        let a = send(
            &app,
            method,
            p,
            &alice,
            &[("if-none-match", "*"), ("if-match", "*")],
            b,
        )
        .await;
        problem(&a, 403, "forbidden", &[]);
    }
    let a = send(&app, "GET", "/api/v1/admin/principals", &alice, &[], None).await;
    problem(&a, 403, "forbidden", &[]);

    // A create needs its precondition; then 201, with the key and the roles sorted.
    let a = send(&app, "PUT", p, &dave, &[], Some(body.clone())).await;
    problem(&a, 428, "precondition_required", &[]);
    let a = send(
        &app,
        "PUT",
        p,
        &dave,
        &[("if-match", "*")],
        Some(body.clone()),
    )
    .await;
    problem(&a, 404, "not_found", &[]);
    let made = send(
        &app,
        "PUT",
        p,
        &dave,
        &[("if-none-match", "*")],
        Some(body.clone()),
    )
    .await;
    assert_eq!(made.status.as_u16(), 201, "{made:?}");
    let id = made.json["id"].as_str().unwrap().to_owned();
    assert!(id.starts_with("sp-"), "{made:?}");
    assert_eq!(made.json["name"], "build-bot");
    assert_eq!(
        made.json["settings"],
        json!({"jwk": jwk, "roles": ["lab", "ops"]})
    );
    assert_eq!(made.json["killed"], Value::Null);
    let tag = made.json["etag"].as_str().unwrap().to_owned();
    assert_eq!(made.etag.as_deref(), Some(tag.as_str()));
    // The CLI's store sees it: the token endpoint reads it at its next request.
    let found = state
        .db
        .run(|s| s.principal_named("build-bot"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.id, id);
    assert_eq!(found.roles, ["lab", "ops"]);

    // A second create of the name, or of the key under another name, is refused.
    let a = send(
        &app,
        "PUT",
        p,
        &dave,
        &[("if-none-match", "*")],
        Some(body.clone()),
    )
    .await;
    problem(&a, 412, "exists", &[]);
    let a = send(
        &app,
        "PUT",
        "/api/v1/admin/principals/other-bot",
        &dave,
        &[("if-none-match", "*")],
        Some(body.clone()),
    )
    .await;
    problem(&a, 400, "invalid_request", &[("body", "/jwk")]);
    // A private key, a bad name and bad roles are 400 naming them; a big body 413.
    let mut private = jwk.clone();
    private["d"] = json!("AAAA");
    let a = send(
        &app,
        "PUT",
        "/api/v1/admin/principals/Bad_Name",
        &dave,
        &[("if-none-match", "*")],
        Some(body.clone()),
    )
    .await;
    problem(&a, 400, "invalid_request", &[("path", "name")]);
    let a = send(
        &app,
        "PUT",
        "/api/v1/admin/principals/new-bot",
        &dave,
        &[("if-none-match", "*")],
        Some(json!({"jwk": private, "roles": ["Ops", "ops", "ops"], "extra": 1})),
    )
    .await;
    problem(
        &a,
        400,
        "invalid_request",
        &[
            ("body", "/jwk"),
            ("body", "/roles/0"),
            ("body", "/roles/2"),
            ("body", "/extra"),
        ],
    );
    let a = send(
        &app,
        "PUT",
        p,
        &dave,
        &[("if-match", "*")],
        Some(json!({"pad": "a".repeat(5000)})),
    )
    .await;
    problem(&a, 413, "invalid_request", &[]);

    // A replace changes the roles by the tag; an old tag is 412, another key 400.
    let a = send(&app, "GET", p, &dave, &[], None).await;
    assert_eq!(ok(&a)["etag"], tag.as_str());
    let changed = send(
        &app,
        "PUT",
        p,
        &dave,
        &[("if-match", &tag)],
        Some(json!({"jwk": jwk, "roles": ["ops"]})),
    )
    .await;
    let changed_json = ok(&changed).clone();
    assert_eq!(changed_json["id"], id.as_str());
    assert_eq!(changed_json["settings"]["roles"], json!(["ops"]));
    let new_tag = changed_json["etag"].as_str().unwrap().to_owned();
    assert_ne!(new_tag, tag);
    let a = send(
        &app,
        "PUT",
        p,
        &dave,
        &[("if-match", &tag)],
        Some(body.clone()),
    )
    .await;
    problem(&a, 412, "stale", &[]);
    let a = send(
        &app,
        "PUT",
        p,
        &dave,
        &[("if-match", &new_tag)],
        Some(json!({"jwk": new_jwk(), "roles": []})),
    )
    .await;
    problem(&a, 400, "invalid_request", &[("body", "/jwk")]);

    // Listed by name with ci (login_state's), paged.
    let a = send(
        &app,
        "GET",
        "/api/v1/admin/principals?limit=1",
        &dave,
        &[],
        None,
    )
    .await;
    let first = ok(&a).clone();
    assert_eq!(first["items"][0]["name"], "build-bot");
    let cursor = first["next_cursor"].as_str().unwrap().to_owned();
    let a = send(
        &app,
        "GET",
        &format!("/api/v1/admin/principals?limit=1&cursor={cursor}"),
        &dave,
        &[],
        None,
    )
    .await;
    assert_eq!(ok(&a)["items"][0]["name"], "ci");
    let a = send(
        &app,
        "GET",
        "/api/v1/admin/principals?bogus=1",
        &dave,
        &[],
        None,
    )
    .await;
    problem(&a, 400, "invalid_request", &[("query", "bogus")]);

    // A delete needs the current tag.
    let a = send(&app, "DELETE", p, &dave, &[], None).await;
    problem(&a, 428, "precondition_required", &[]);
    let a = send(&app, "DELETE", p, &dave, &[("if-match", &tag)], None).await;
    problem(&a, 412, "stale", &[]);
    let a = send(&app, "DELETE", p, &dave, &[("if-match", &new_tag)], None).await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
    let a = send(&app, "GET", p, &dave, &[], None).await;
    problem(&a, 404, "not_found", &[]);
    let a = send(&app, "DELETE", p, &dave, &[("if-match", "*")], None).await;
    problem(&a, 404, "not_found", &[]);
    assert!(
        state
            .db
            .run(|s| s.principal_named("build-bot"))
            .await
            .unwrap()
            .is_none()
    );

    // Each change audited as dave, subject the principal's id.
    assert_eq!(
        audited(&state, "principal.added").await.last().unwrap(),
        &(
            dave_id.clone(),
            id.clone(),
            json!({"name": "build-bot", "roles": ["lab", "ops"], "jkt": found.jkt})
        )
    );
    assert_eq!(
        audited(&state, "principal.changed").await,
        [(
            dave_id.clone(),
            id.clone(),
            json!({"name": "build-bot", "roles": ["ops"]})
        )]
    );
    assert_eq!(
        audited(&state, "principal.removed").await,
        [(dave_id.clone(), id.clone(), json!({"name": "build-bot"}))]
    );
}

#[tokio::test]
async fn an_admin_reads_checks_and_sets_the_policy_by_tag() {
    let (state, _root, _) = login().await;
    let (dave, dave_id) = signed_in(&state, "dave", &["admin"]).await;
    let (alice, _) = signed_in(&state, "alice", &["ops"]).await;
    let app = crate::http::router(state.clone());
    let p = "/api/v1/admin/policy";
    let builtin = salsa_control::policy::BUILT_IN;

    for (method, uri) in [
        ("GET", p),
        ("PUT", p),
        ("POST", "/api/v1/admin/policy/check"),
    ] {
        let a = send(
            &app,
            method,
            uri,
            &alice,
            &[("if-match", "*")],
            Some(json!({"text": builtin})),
        )
        .await;
        problem(&a, 403, "forbidden", &[]);
    }

    // The built-in, version 0, with its ids and the schema.
    let a = send(&app, "GET", p, &dave, &[], None).await;
    let got = ok(&a).clone();
    assert_eq!(got["version"], 0);
    assert_eq!(got["built_in"], true);
    assert_eq!(got["text"], builtin);
    assert_eq!(
        got["ids"],
        json!([
            "allow",
            "confirm-prod",
            "confirm-prod-input",
            "confirm-message",
            "confirm-secret-type"
        ])
    );
    assert_eq!(got["schema"], salsa_control::policy::SCHEMA);
    assert_eq!(got["set_by"], Value::Null);
    assert_eq!(got["set_by_who"], Value::Null);
    let tag = got["etag"].as_str().unwrap().to_owned();
    assert_eq!(a.etag.as_deref(), Some(tag.as_str()));

    // A check: the problems of a bad policy, the ids of a good one; nothing stored.
    let held = format!(
        "{builtin}\n@id(\"confirm-lab\")\n@hold(\"confirm\")\npermit (principal, action == Salsa::Action::\"shell.run\", resource)\nwhen {{ resource.tags.contains(\"lab\") }};\n"
    );
    let a = send(
        &app,
        "POST",
        "/api/v1/admin/policy/check",
        &dave,
        &[],
        Some(json!({"text": "permit (principal, action, resource) when { resource.nope };"})),
    )
    .await;
    let checked = ok(&a).clone();
    assert_eq!(checked["valid"], false);
    assert!(
        !checked["problems"].as_array().unwrap().is_empty(),
        "{checked}"
    );
    let a = send(
        &app,
        "POST",
        "/api/v1/admin/policy/check",
        &dave,
        &[],
        Some(json!({"text": held})),
    )
    .await;
    let checked = ok(&a).clone();
    assert_eq!(checked["valid"], true, "{checked}");
    assert_eq!(
        checked["ids"],
        json!([
            "allow",
            "confirm-prod",
            "confirm-prod-input",
            "confirm-message",
            "confirm-secret-type",
            "confirm-lab"
        ])
    );
    let a = send(
        &app,
        "POST",
        "/api/v1/admin/policy/check",
        &dave,
        &[],
        Some(json!({"txt": ""})),
    )
    .await;
    problem(
        &a,
        400,
        "invalid_request",
        &[("body", "/text"), ("body", "/txt")],
    );
    assert!(state.db.run(|s| s.policy()).await.unwrap().is_none());

    // A new version: a bad text is 400 at /text; the precondition; then version 1 by the tag.
    let a = send(
        &app,
        "PUT",
        p,
        &dave,
        &[("if-match", &tag)],
        Some(json!({"text": "forbid"})),
    )
    .await;
    problem(&a, 400, "invalid_request", &[("body", "/text")]);
    let a = send(&app, "PUT", p, &dave, &[], Some(json!({"text": held}))).await;
    problem(&a, 428, "precondition_required", &[]);
    let a = send(
        &app,
        "PUT",
        p,
        &dave,
        &[("if-none-match", "*")],
        Some(json!({"text": held})),
    )
    .await;
    problem(&a, 412, "exists", &[]);
    let a = send(
        &app,
        "PUT",
        p,
        &dave,
        &[("if-match", &tag)],
        Some(json!({"text": held})),
    )
    .await;
    let set = ok(&a).clone();
    assert_eq!(set["version"], 1);
    assert_eq!(set["built_in"], false);
    assert_eq!(set["text"], held.as_str());
    assert_eq!(set["set_by"], dave_id.as_str());
    // Who set it, as people know them: the email, not the id.
    assert_eq!(set["set_by_who"], "dave@example.test");
    assert_eq!(set["ids"][5], "confirm-lab");
    let a = send(
        &app,
        "PUT",
        p,
        &dave,
        &[("if-match", &tag)],
        Some(json!({"text": builtin})),
    )
    .await;
    problem(&a, 412, "stale", &[]);
    let a = send(&app, "GET", p, &dave, &[], None).await;
    assert_eq!(ok(&a)["etag"], set["etag"]);
    assert_eq!(ok(&a)["set_by_who"], "dave@example.test");
    // The store's policy in force is it, for the next decision.
    let stored = state.db.run(|s| s.policy()).await.unwrap().unwrap();
    assert_eq!((stored.version, stored.text.as_str()), (1, held.as_str()));
    assert_eq!(
        audited(&state, "policy.set").await,
        [(
            dave_id.clone(),
            "policy".to_owned(),
            json!({"version": 1, "sha256": salsa_control::policy::sha256_hex(held.as_bytes()), "previous": salsa_control::policy::built_in_sha256()})
        )]
    );
}

#[tokio::test]
async fn an_admin_kills_and_lifts_any_agent() {
    let (state, _root, sp) = login().await;
    let (dave, dave_id) = signed_in(&state, "dave", &["admin"]).await;
    let (alice, _) = signed_in(&state, "alice", &["ops"]).await;
    let app = crate::http::router(state.clone());
    let kill = format!("/api/v1/admin/agents/{sp}/kill");
    let lift = format!("/api/v1/admin/agents/{sp}/lift");

    for uri in [&kill, &lift] {
        let a = send(&app, "POST", uri, &alice, &[], None).await;
        problem(&a, 403, "forbidden", &[]);
    }
    let a = send(&app, "GET", "/api/v1/admin/kills", &alice, &[], None).await;
    problem(&a, 403, "forbidden", &[]);

    // A kill of the service principal ci: enforced before the answer, with its reason.
    let a = send(
        &app,
        "POST",
        &kill,
        &dave,
        &[],
        Some(json!({"reason": "rotating its key"})),
    )
    .await;
    let killed = ok(&a).clone();
    assert_eq!(killed["agent"], sp.as_str());
    assert_eq!(killed["kind"], "service");
    assert_eq!(killed["name"], "ci");
    assert_eq!(killed["by"], dave_id.as_str());
    // Who killed it, as people know them: the email, not the id.
    assert_eq!(killed["by_who"], "dave@example.test");
    assert_eq!(killed["reason"], "rotating its key");
    assert!(killed["done_at"].is_string(), "{killed}");
    assert!(state.kills.in_force(&sp).is_some());
    // Again: the kill in force, nothing new.
    let a = send(&app, "POST", &kill, &dave, &[], None).await;
    assert_eq!(ok(&a)["kill"], killed["kill"]);
    // Listed in the kills in force, and in its principal's item.
    let a = send(&app, "GET", "/api/v1/admin/kills", &dave, &[], None).await;
    let list = ok(&a).clone();
    assert_eq!(list["items"].as_array().unwrap().len(), 1, "{list}");
    assert_eq!(list["items"][0]["agent"], sp.as_str());
    assert_eq!(list["items"][0]["name"], "ci");
    assert_eq!(list["items"][0]["by_who"], "dave@example.test");
    let a = send(&app, "GET", "/api/v1/admin/principals/ci", &dave, &[], None).await;
    assert_eq!(ok(&a)["killed"]["kill"], killed["kill"]);

    // Bad requests: an id that names no agent (the answer names it as it was meant, unless it is
    // too long to say), a bad reason, a query.
    let long = "x".repeat(crate::app_api::MAX_NAME + 1);
    for (id, named) in [
        ("sp-000000000000000000000000", "sp-000000000000000000000000"),
        ("nobody", "nobody"),
        ("mc-x%2Ffor%3Au-y", "mc-x/for:u-y"),
        (long.as_str(), "of that id"),
    ] {
        let a = send(
            &app,
            "POST",
            &format!("/api/v1/admin/agents/{id}/kill"),
            &dave,
            &[],
            None,
        )
        .await;
        problem(&a, 404, "not_found", &[]);
        assert_eq!(a.json["detail"], format!("no agent {named}"));
    }
    let a = send(
        &app,
        "POST",
        &kill,
        &dave,
        &[],
        Some(json!({"reason": "a\nb", "why": 1})),
    )
    .await;
    problem(
        &a,
        400,
        "invalid_request",
        &[("body", "/reason"), ("body", "/why")],
    );
    let a = send(&app, "POST", &format!("{lift}?now=1"), &dave, &[], None).await;
    problem(&a, 400, "invalid_request", &[("query", "now")]);

    // A lift, by an admin, of any kill: none in force after; a second lift changes nothing.
    let a = send(&app, "POST", &lift, &dave, &[], None).await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
    assert!(state.kills.in_force(&sp).is_none());
    let a = send(&app, "POST", &lift, &dave, &[], None).await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
    let a = send(&app, "GET", "/api/v1/admin/kills", &dave, &[], None).await;
    assert_eq!(ok(&a)["items"], json!([]));

    // A connector token's agent, by its composite id percent-encoded; a person's own kill (the
    // page's) is lifted by the admin too.
    let (_, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let owner = alice_id.clone();
    let connectors = salsa_control::oauth::connector::ConnectorTokens::new(
        std::sync::Arc::new(salsa_control::oidc::SystemClock),
        "https://localhost:8444/mcp",
    );
    let mint = salsa_control::oauth::connector::Mint {
        name: "e2e-token".into(),
        tools: vec!["shell_run".into()],
        targets: vec!["dev-ssh".into()],
        ttl_s: 3600,
    };
    let ct = state
        .db
        .run(move |s| {
            let minted = connectors
                .mint(s, &owner, &mint)?
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            Ok(minted.row.principal())
        })
        .await
        .unwrap();
    crate::kills::kill_as(&state, &ct, &alice_id, "")
        .await
        .unwrap();
    let a = send(&app, "GET", "/api/v1/admin/kills", &dave, &[], None).await;
    let list = ok(&a).clone();
    assert_eq!(list["items"][0]["kind"], "connector");
    assert_eq!(list["items"][0]["name"], "e2e-token for alice@example.test");
    let encoded = ct.replace('/', "%2F").replace(':', "%3A");
    let a = send(
        &app,
        "POST",
        &format!("/api/v1/admin/agents/{encoded}/lift"),
        &dave,
        &[],
        None,
    )
    .await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
    assert!(state.kills.in_force(&ct).is_none());

    // An agent run: one the edge has is killed and lifted; a
    // well-formed id that names no run of that person's is no agent.
    let run = state.runs.keep_for_test(
        &alice_id,
        crate::runs::Spec {
            task: "t".into(),
            target: "dev-ssh".into(),
            desktop: false,
            about: String::new(),
            also: Vec::new(),
            provider: "claude".into(),
            kind: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            budget: 1000,
            skill: None,
            guide: None,
        },
    );
    let run_id = run.principal.id().to_owned();
    let other = format!("ru-0000000000000000000000ff/for:{alice_id}");
    let not_hers = format!("{}/for:{dave_id}", run.id);
    // Nor is her run named as a service principal's (an embedder's run, `ru-…/for:sp-…`).
    let not_its = format!("{}/for:{sp}", run.id);
    for id in [&other, &not_hers, &not_its] {
        let encoded = id.replace('/', "%2F").replace(':', "%3A");
        let a = send(
            &app,
            "POST",
            &format!("/api/v1/admin/agents/{encoded}/kill"),
            &dave,
            &[],
            None,
        )
        .await;
        problem(&a, 404, "not_found", &[]);
        assert!(state.kills.in_force(id).is_none(), "{id}");
    }
    let encoded = run_id.replace('/', "%2F").replace(':', "%3A");
    let a = send(
        &app,
        "POST",
        &format!("/api/v1/admin/agents/{encoded}/kill"),
        &dave,
        &[],
        None,
    )
    .await;
    assert_eq!(ok(&a)["kind"], "run");
    assert!(state.kills.in_force(&run_id).is_some());
    let a = send(
        &app,
        "POST",
        &format!("/api/v1/admin/agents/{encoded}/lift"),
        &dave,
        &[],
        None,
    )
    .await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");

    // An embedder's run (the embed kit), `ru-…/for:sp-…`: killed alone, named for its service
    // principal; the principal's other run goes on, and the principal isn't killed.
    let embed_spec = run.spec.clone();
    let one = state.runs.keep_for_test(&sp, embed_spec.clone());
    let other = state.runs.keep_for_test(&sp, embed_spec);
    let one_id = one.principal.id().to_owned();
    assert_eq!(one_id, format!("{}/for:{sp}", one.id));
    let encoded = one_id.replace('/', "%2F").replace(':', "%3A");
    let a = send(
        &app,
        "POST",
        &format!("/api/v1/admin/agents/{encoded}/kill"),
        &dave,
        &[],
        Some(json!({"reason": "looping"})),
    )
    .await;
    let killed_run = ok(&a).clone();
    assert_eq!(killed_run["agent"], one_id.as_str());
    assert_eq!(killed_run["kind"], "run");
    assert_eq!(killed_run["name"], format!("agent run {} for ci", one.id));
    assert!(state.kills.in_force(&one_id).is_some());
    assert!(state.kills.in_force(other.principal.id()).is_none());
    assert!(state.kills.in_force(&sp).is_none());
    assert_eq!(other.stop_asked_by(), None);
    let a = send(&app, "GET", "/api/v1/admin/kills", &dave, &[], None).await;
    let list = ok(&a).clone();
    assert_eq!(list["items"].as_array().unwrap().len(), 1, "{list}");
    assert_eq!(list["items"][0]["name"], killed_run["name"], "{list}");
    let a = send(
        &app,
        "POST",
        &format!("/api/v1/admin/agents/{encoded}/lift"),
        &dave,
        &[],
        None,
    )
    .await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
    assert!(state.kills.in_force(&one_id).is_none());

    // A removed principal's kill stays in force, listed with no name, and an admin lifts it (as
    // the CLI's `salsa agent lift` does); once lifted, the id names no agent.
    let a = send(&app, "POST", &kill, &dave, &[], None).await;
    let again = ok(&a).clone();
    let removed = state
        .db
        .run(|s| s.remove_principal("ci"))
        .await
        .unwrap();
    assert!(removed);
    let a = send(&app, "GET", "/api/v1/admin/kills", &dave, &[], None).await;
    let list = ok(&a).clone();
    assert_eq!(list["items"][0]["agent"], sp.as_str(), "{list}");
    assert_eq!(list["items"][0]["name"], Value::Null, "{list}");
    let a = send(&app, "POST", &lift, &dave, &[], None).await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
    assert!(state.kills.in_force(&sp).is_none());
    let a = send(&app, "POST", &lift, &dave, &[], None).await;
    problem(&a, 404, "not_found", &[]);
    let a = send(&app, "POST", &kill, &dave, &[], None).await;
    problem(&a, 404, "not_found", &[]);

    let kills = audited(&state, "agent.killed").await;
    let last = kills.last().unwrap();
    assert_eq!(
        (last.0.as_str(), last.1.as_str(), &last.2["kill"]),
        (dave_id.as_str(), sp.as_str(), &again["kill"])
    );
    assert_eq!(
        kills[0],
        (
            dave_id.clone(),
            sp.clone(),
            json!({"kill": killed["kill"], "reason": "rotating its key"})
        )
    );
    let lifts = audited(&state, "agent.lifted").await;
    assert_eq!(lifts.len(), 5, "{lifts:?}");
    assert_eq!(
        (lifts[2].0.as_str(), lifts[2].1.as_str()),
        (dave_id.as_str(), run_id.as_str())
    );
    assert_eq!(
        (lifts[3].0.as_str(), lifts[3].1.as_str()),
        (dave_id.as_str(), one_id.as_str())
    );
    assert_eq!(
        (lifts[4].0.as_str(), lifts[4].1.as_str()),
        (dave_id.as_str(), sp.as_str())
    );
    // The embedder run's kill is audited as the run's, with its reason.
    assert!(
        kills.contains(&(
            dave_id.clone(),
            one_id.clone(),
            json!({"kill": killed_run["kill"], "reason": "looping"})
        )),
        "{kills:?}"
    );
    assert_eq!(
        (lifts[0].0.as_str(), lifts[0].1.as_str()),
        (dave_id.as_str(), sp.as_str())
    );
    assert_eq!(
        (lifts[1].0.as_str(), lifts[1].1.as_str()),
        (dave_id.as_str(), ct.as_str())
    );
}

/// What a principal still needs, for an admin alone: the lines of `salsa principal check`, each
/// missing thing with its mend.
#[tokio::test]
async fn an_admin_hears_what_a_principal_needs_to_work_on_a_target() {
    let (state, _root, _) = login().await;
    let (dave, _) = signed_in(&state, "dave", &["admin"]).await;
    let (alice, _) = signed_in(&state, "alice", &["ops"]).await;
    let app = crate::http::router(state.clone());
    let p = "/api/v1/admin/principals/build-bot";
    let new = [("if-none-match", "*")];
    let body = json!({"jwk": new_jwk(), "roles": ["hr"]});
    let made = send(&app, "PUT", p, &dave, &new, Some(body)).await;
    assert_eq!(made.status.as_u16(), 201, "{made:?}");
    let names = state.db.run(|s| s.list_targets()).await.unwrap();
    let on = names
        .iter()
        .find(|t| t.roles == ["ops"])
        .expect("a target of ops alone")
        .target
        .name
        .clone();

    let ask = format!("{p}/needs?target={on}");
    problem(
        &send(&app, "GET", &ask, &alice, &[], None).await,
        403,
        "forbidden",
        &[],
    );
    let a = send(&app, "GET", &ask, &dave, &[], None).await;
    let said = ok(&a);
    assert_eq!(said["met"], false, "{said}");
    let whats: Vec<&str> = said["needs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["what"].as_str().unwrap())
        .collect();
    assert_eq!(whats, ["principal", "target", "role", "provider"]);
    assert_eq!(said["needs"][0]["mend"], Value::Null, "{said}");
    assert_eq!(
        said["needs"][2]["mend"],
        json!({"do": "grant_role", "with": "ops"}),
        "{said}"
    );

    // A target that isn't there is a line; a principal that isn't, and a bad query, are refused.
    let a = send(
        &app,
        "GET",
        &format!("{p}/needs?target=nope"),
        &dave,
        &[],
        None,
    )
    .await;
    assert_eq!(ok(&a)["needs"][1]["mend"]["do"], "add_target", "{a:?}");
    let none = "/api/v1/admin/principals/nobody/needs?target=nope";
    problem(
        &send(&app, "GET", none, &dave, &[], None).await,
        404,
        "not_found",
        &[],
    );
    for (query, field) in [("", "target"), ("?target=Bad_Name", "target")] {
        let a = send(&app, "GET", &format!("{p}/needs{query}"), &dave, &[], None).await;
        problem(&a, 400, "invalid_request", &[("query", field)]);
    }
}
