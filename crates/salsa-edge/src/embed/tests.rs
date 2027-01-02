//! The embed endpoint: who may mint, what, and that every refusal is
//! `not_found`. The handler is called as the principal the agent API's authentication would
//! hand it; one request goes through the router, as the dev principal.

use std::path::Path;

use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use salsa_control::ticket::claims_unverified;
use salsa_devkit::ticket::PopKey;
use serde_json::Value;
use tower::ServiceExt;

use super::*;
use crate::EdgeConfig;
use crate::config::Embed;
use crate::hub::{Cmd, Hub};

const PIN: &str = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg";
const SESSION: &str = "s-000000000000000000000001";

/// A dev edge's state with `dev-ssh` (no roles), `ops-box` (role ops), and `[embed]` when given;
/// the service principals `portal` and `other`, both with role ops: their ids.
async fn edge(embed: Option<Embed>) -> (AppState, tempfile::TempDir, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let mut targets = crate::config::Config::parse(
        &format!(
            "[[target]]\nname = \"dev-ssh\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = 1\n\
             user = \"u\"\nhost_key_sha256 = \"{PIN}\"\n"
        ),
        Path::new("/"),
    )
    .unwrap();
    targets.embed = embed;
    let config = EdgeConfig {
        dev: true,
        targets,
        web_root: Some(dir.path().to_path_buf()),
        state_dir: dir.path().join("state"),
        ..EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let state = crate::test_state(config, supervisor).await;
    let (portal, other) = state
        .db
        .run(|s| {
            add_ssh(s, "ops-box", &["ops"])?;
            let jwk = || {
                salsa_control::oauth::client::ClientKey::from_pkcs8(
                    &salsa_control::oauth::client::ClientKey::generate_pkcs8(),
                )
                .unwrap()
                .jwk()
                .clone()
            };
            let portal = s.add_principal("portal", &jwk(), &["ops".to_owned()], 1)?;
            let other = s.add_principal("other", &jwk(), &["ops".to_owned()], 1)?;
            Ok((portal, other))
        })
        .await
        .unwrap();
    (state, dir, portal, other)
}

/// Adds the ssh target `name` with `roles`.
fn add_ssh(s: &mut salsa_control::Store, name: &str, roles: &[&str]) -> anyhow::Result<()> {
    let entry = salsa_control::inventory::TargetInput {
        group: None,
        client: false,
        client_of: None,
        cert_sha256: None,
        cert_ca: None,
        clipboard: None,
        clipboard_max_bytes: None,
        clipboard_formats: None,
        clipboard_max_image_bytes: None,
        files: None,
        files_via: None,
        class: None,
        audio: None,
        session_hosts: Vec::new(),
        rdp_login: Default::default(),
        name: name.into(),
        kind: salsa_control::inventory::TargetKind::Ssh,
        host: Some("127.0.0.1".into()),
        port: Some(1),
        url: None,
        headers: Vec::new(),
        user: "u".into(),
        host_key_sha256: Some(PIN.into()),
        host_ca: None,
        max_sessions: None,
        sudo_path: None,
        password_ref: None,
        osc52: None,
        osc8_schemes: None,
        roles: roles.iter().map(|r| (*r).to_owned()).collect(),
        tags: Vec::new(),
    }
    .check()
    .map_err(|e| anyhow::anyhow!(e))?;
    s.add_target(&entry, false, 1)?;
    Ok(())
}

fn listing(principals: &[&str]) -> Option<Embed> {
    Some(Embed {
        origins: vec!["http://localhost:8453".into()],
        principals: principals.iter().map(|p| (*p).to_owned()).collect(),
    })
}

/// The answer to `body` from principal `p`: its status and JSON.
async fn post(state: &AppState, p: &Principal, body: Value) -> (StatusCode, Value) {
    let mut headers = HeaderMap::new();
    headers.insert("host", "127.0.0.1:8443".parse().unwrap());
    let response = match ticket(state, p, &headers, Body::from(body.to_string())).await {
        Ok(response) => response,
        Err(e) => e.into_response(),
    };
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn not_found(answer: &(StatusCode, Value), message: &str) {
    assert_eq!(answer.0, StatusCode::NOT_FOUND, "{}", answer.1);
    assert_eq!(answer.1["error"]["code"], "not_found", "{}", answer.1);
    assert_eq!(answer.1["error"]["message"], message, "{}", answer.1);
}

fn open_body(target: &str, user: &str, key: &PopKey) -> Value {
    json!({"target": target, "user": user, "jwk": key.jwk()})
}

#[tokio::test]
async fn embed_tickets_are_minted_only_for_listed_principals() {
    let key = PopKey::generate();
    let not_enabled = "embedding isn't enabled for this principal";

    // A server without [embed] mints nothing, for anyone, whatever the body.
    let (state, _dir, portal, _) = edge(None).await;
    for p in [Principal::Dev, Principal::Service(portal.clone())] {
        not_found(
            &post(&state, &p, open_body("dev-ssh", "a@b.example", &key)).await,
            not_enabled,
        );
        not_found(&post(&state, &p, json!({"nonsense": 1})).await, not_enabled);
    }

    let (state, _dir, portal, other) = edge(listing(&["dev", "portal"])).await;
    // The dev principal, listed: a ticket for a target it may use, with its claims.
    let (status, body) = post(
        &state,
        &Principal::Dev,
        open_body("dev-ssh", "a@b.example", &key),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut keys: Vec<_> = body.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "edge",
            "expires_at",
            "fallback_url",
            "ticket",
            "url",
            "webtransport"
        ]
    );
    assert_eq!(body["url"], "wss://127.0.0.1:8443/swp");
    assert_eq!(body["edge"], state.tickets.edge());
    assert_eq!(body["webtransport"], Value::Null, "no QUIC here");
    let ticket = body["ticket"].as_str().unwrap();
    assert!(ticket.starts_with("v4.public."));
    let claims = claims_unverified(ticket);
    assert_eq!(claims["sub"], "dev");
    assert_eq!(claims["act"], "open");
    assert_eq!(claims["target"], "dev-ssh");
    assert_eq!(claims["embed"], json!({"user": "a@b.example"}));
    assert_eq!(claims["cnf"]["jwk"], key.jwk());
    let accepted = state.tickets.accept(Some(ticket)).unwrap();
    assert_eq!(accepted.embed.as_deref(), Some("a@b.example"));

    // A listed service principal, for a target its roles give it; not one they don't.
    let p = Principal::Service(portal);
    let (status, body) = post(&state, &p, open_body("ops-box", "u-42", &key)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let claims = claims_unverified(body["ticket"].as_str().unwrap());
    assert_eq!(claims["sub"], p.id());
    not_found(
        &post(&state, &p, open_body("dev-ssh", "u-42", &key)).await,
        "no such target",
    );
    not_found(
        &post(&state, &p, open_body("nosuch", "u-42", &key)).await,
        "no such target",
    );
    // A principal [embed] doesn't name, a user, and one with no row: as if the route weren't there.
    for p in [
        Principal::Service(other),
        Principal::Service("sp-0123456789abcdef01234567".into()),
        Principal::User("u-0123456789abcdef01234567".into()),
    ] {
        not_found(
            &post(&state, &p, open_body("ops-box", "u-42", &key)).await,
            not_enabled,
        );
    }

    // The body: exactly one of the two shapes, names of 1–128 bytes, a user with no control
    // character, the key exactly as /api/ticket takes it.
    let long = "x".repeat(129);
    for body in [
        json!({}),
        json!({"target": "dev-ssh", "jwk": key.jwk()}),
        json!({"target": "dev-ssh", "user": "a", "jwk": key.jwk(), "extra": 1}),
        json!({"target": "dev-ssh", "resume": SESSION, "user": "a", "jwk": key.jwk()}),
        json!({"resume": SESSION, "user": "a", "jwk": key.jwk()}),
        json!({"target": "", "user": "a", "jwk": key.jwk()}),
        json!({"target": long, "user": "a", "jwk": key.jwk()}),
        json!({"target": "dev-ssh", "user": "", "jwk": key.jwk()}),
        json!({"target": "dev-ssh", "user": "x".repeat(129), "jwk": key.jwk()}),
        json!({"target": "dev-ssh", "user": "a\nb", "jwk": key.jwk()}),
        json!({"target": "dev-ssh", "user": "a\u{85}b", "jwk": key.jwk()}),
        json!({"target": "dev-ssh", "user": 7, "jwk": key.jwk()}),
        json!({"target": "dev-ssh", "user": "a", "jwk": {"kty": "EC"}}),
        json!({"target": 1, "user": "a", "jwk": key.jwk()}),
    ] {
        let (status, reply) = post(&state, &Principal::Dev, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {reply}");
        assert_eq!(reply["error"]["code"], "invalid_request", "{body}");
    }
    // A user of 128 bytes in UTF-8 is a user.
    let user = "é".repeat(64);
    let (status, body) = post(&state, &Principal::Dev, open_body("dev-ssh", &user, &key)).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Through the router, as the agent API's dev principal.
    let (mut state, _dir, _, _) = edge(listing(&["dev"])).await;
    let agent = crate::oauth::testing::TestAgent::dev(&mut state);
    let app = crate::http::router(state);
    let uri = "/api/v1/embed/tickets";
    let mut request = Request::builder()
        .method("POST")
        .uri(uri)
        .header("host", "127.0.0.1:8443");
    for (name, value) in agent.headers("POST", "127.0.0.1:8443", uri) {
        request = request.header(name, value);
    }
    let body = open_body("dev-ssh", "a@b.example", &key).to_string();
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    // And a browser's request, from another origin, is refused as every agent API call is.
    let mut request = Request::builder()
        .method("POST")
        .uri(uri)
        .header("host", "127.0.0.1:8443")
        .header("origin", "http://localhost:8453");
    for (name, value) in agent.headers("POST", "127.0.0.1:8443", uri) {
        request = request.header(name, value);
    }
    let body = open_body("dev-ssh", "a@b.example", &key).to_string();
    let response = app
        .oneshot(request.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

/// Answers the stand-in hub's slot checks: `v-1` is a slot.
fn answer_slots(mut rx: tokio::sync::mpsc::Receiver<Cmd>) {
    tokio::spawn(async move {
        while let Some(cmd) = rx.recv().await {
            if let Cmd::HasSlot { viewer_id, reply } = cmd {
                let _ = reply.send(viewer_id == "v-1");
            }
        }
    });
}

#[tokio::test]
async fn an_embed_resume_for_another_user_or_principal_is_not_found() {
    let key = PopKey::generate();
    let (state, _dir, portal, other) = edge(listing(&["dev", "portal", "other"])).await;
    let resume = |session: &str, viewer: &str, user: &str| json!({"resume": session, "viewer": viewer, "user": user, "jwk": key.jwk()});
    // portal's embed session for a@b.example, and a session of its own that isn't an embed's.
    answer_slots(Hub::register_embed(
        &state.sessions,
        SESSION,
        &portal,
        Some("a@b.example"),
    ));
    let plain = "s-000000000000000000000002";
    answer_slots(Hub::register_embed(&state.sessions, plain, &portal, None));
    let p = Principal::Service(portal.clone());

    let (status, body) = post(&state, &p, resume(SESSION, "v-1", "a@b.example")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let claims = claims_unverified(body["ticket"].as_str().unwrap());
    assert_eq!(claims["act"], "resume");
    assert_eq!(claims["sid"], SESSION);
    assert_eq!(claims["vid"], "v-1");
    assert_eq!(claims["sub"], portal.as_str());
    assert_eq!(claims["embed"], json!({"user": "a@b.example"}));

    // Another user, another principal, a slot that isn't there, a session that isn't an embed's
    // or doesn't exist: each as if it didn't exist.
    for (who, body) in [
        (p.clone(), resume(SESSION, "v-1", "c@d.example")),
        (
            Principal::Service(other),
            resume(SESSION, "v-1", "a@b.example"),
        ),
        (Principal::Dev, resume(SESSION, "v-1", "a@b.example")),
        (p.clone(), resume(SESSION, "v-2", "a@b.example")),
        (p.clone(), resume(plain, "v-1", "a@b.example")),
        (
            p.clone(),
            resume("s-000000000000000000000009", "v-1", "a@b.example"),
        ),
    ] {
        not_found(&post(&state, &who, body.clone()).await, "no such session");
    }
}

/// A run's spec on `target`, a desktop's.
fn desktop_run(target: &str) -> crate::runs::Spec {
    crate::runs::Spec {
        task: "Type salsa in the window".into(),
        target: target.into(),
        desktop: true,
        about: String::new(),
        also: Vec::new(),
        provider: "claude".into(),
        kind: "anthropic".into(),
        model: "claude-opus-5-5".into(),
        budget: 1000,
        skill: None,
        guide: None,
    }
}

#[tokio::test]
async fn an_embed_view_is_minted_only_for_a_desktop_the_principals_agent_drives() {
    let key = PopKey::generate();
    let (state, _dir, portal, other) = edge(listing(&["dev", "portal", "other"])).await;
    let view = |handle: &str| json!({"view": handle, "user": "a@b.example", "jwk": key.jwk()});
    let p = Principal::Service(portal.clone());
    // portal's run's desktop, a desktop portal drives itself, its run's ssh session; and the
    // desktops of other's run and of dev's.
    let run = state.runs.keep_for_test(&portal, desktop_run("desk"));
    let (driven, _p1) = state
        .agents
        .insert_desk(run.principal.id(), &run.lane(), "desk", false);
    let (own, _p2) = state.agents.insert_desk(&portal, "", "desk", true);
    let (ssh, _) = state.agents.insert_fake(run.principal.id(), "", "dev-ssh");
    let theirs = state.runs.keep_for_test(&other, desktop_run("desk"));
    let (their_desk, _p3) = state
        .agents
        .insert_desk(theirs.principal.id(), "", "desk", false);
    let devs = state.runs.keep_for_test("dev", desktop_run("desk"));
    let (dev_desk, _p4) = state
        .agents
        .insert_desk(devs.principal.id(), "", "desk", false);

    // Its run's desktop and its own: a view ticket, with the claims of an embed view.
    for handle in [&driven.handle, &own.handle] {
        let (status, body) = post(&state, &p, view(handle)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["url"], "wss://127.0.0.1:8443/swp");
        let claims = claims_unverified(body["ticket"].as_str().unwrap());
        assert_eq!(claims["act"], "view");
        assert_eq!(claims["sid"], handle.as_str());
        assert_eq!(claims["sub"], portal.as_str());
        assert_eq!(claims["embed"], json!({"user": "a@b.example"}));
    }
    // Another principal's run's desktop, dev's, an ssh session, a handle that isn't there: as if
    // it didn't exist. And to another principal, portal's run's desktop is the same.
    for handle in [
        &their_desk.handle,
        &dev_desk.handle,
        &ssh.handle,
        &"sh-000000000000000000000009".to_owned(),
    ] {
        not_found(&post(&state, &p, view(handle)).await, "no such session");
    }
    for who in [Principal::Service(other.clone()), Principal::Dev] {
        not_found(
            &post(&state, &who, view(&driven.handle)).await,
            "no such session",
        );
    }
    // A view's resume: its slot went with its
    // connection, so it is minted as a view is, whatever viewer it names, and refused where a
    // view is.
    let resume = |handle: &str| json!({"resume": handle, "viewer": "v-gone", "user": "a@b.example", "jwk": key.jwk()});
    for handle in [&driven.handle, &own.handle] {
        let (status, body) = post(&state, &p, resume(handle)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let claims = claims_unverified(body["ticket"].as_str().unwrap());
        assert_eq!(claims["act"], "resume");
        assert_eq!(claims["sid"], handle.as_str());
        assert_eq!(claims["vid"], "v-gone");
        assert_eq!(claims["embed"], json!({"user": "a@b.example"}));
    }
    for handle in [
        &their_desk.handle,
        &dev_desk.handle,
        &ssh.handle,
        &"sh-000000000000000000000009".to_owned(),
    ] {
        not_found(&post(&state, &p, resume(handle)).await, "no such session");
    }
    for who in [Principal::Service(other.clone()), Principal::Dev] {
        not_found(
            &post(&state, &who, resume(&driven.handle)).await,
            "no such session",
        );
    }
    // dev's own run's desktop is dev's to watch: this edge (--dev) takes its ticket.
    let (status, body) = post(&state, &Principal::Dev, view(&dev_desk.handle)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let accepted = state
        .tickets
        .accept(Some(body["ticket"].as_str().unwrap()))
        .unwrap();
    assert_eq!(
        (accepted.principal, accepted.attachment, accepted.embed),
        (
            Principal::Dev,
            Attachment::View {
                session: dev_desk.handle.clone()
            },
            Some("a@b.example".to_owned())
        )
    );

    // With control, of its run's desktop alone, and of a view's resume: the claim says it.
    let with = |mut body: Value, control: Value| {
        body["control"] = control;
        body
    };
    for body in [view(&driven.handle), resume(&driven.handle)] {
        let (status, given) = post(&state, &p, with(body.clone(), json!(true))).await;
        assert_eq!(status, StatusCode::OK, "{given}");
        let claims = claims_unverified(given["ticket"].as_str().unwrap());
        let embed = json!({"user": "a@b.example", "control": true});
        assert_eq!(claims["embed"], embed);
        let (status, given) = post(&state, &p, with(body, json!(false))).await;
        assert_eq!(status, StatusCode::OK, "{given}");
        let claims = claims_unverified(given["ticket"].as_str().unwrap());
        assert_eq!(claims["embed"], json!({"user": "a@b.example"}));
    }
    let (status, reply) = post(&state, &p, with(view(&own.handle), json!(true))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{reply}");
    not_found(
        &post(&state, &p, with(view(&their_desk.handle), json!(true))).await,
        "no such session",
    );

    // The shape: exactly {view, user, jwk}.
    for body in [
        with(view(&driven.handle), json!("yes")),
        with(
            json!({"target": "desk", "user": "a", "jwk": key.jwk()}),
            json!(true),
        ),
        json!({"view": driven.handle, "jwk": key.jwk()}),
        json!({"view": driven.handle, "user": "a", "jwk": key.jwk(), "extra": 1}),
        json!({"view": driven.handle, "target": "desk", "user": "a", "jwk": key.jwk()}),
        json!({"view": "", "user": "a", "jwk": key.jwk()}),
        json!({"view": "x".repeat(129), "user": "a", "jwk": key.jwk()}),
        json!({"view": 7, "user": "a", "jwk": key.jwk()}),
    ] {
        let (status, reply) = post(&state, &p, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {reply}");
        assert_eq!(reply["error"]["code"], "invalid_request", "{body}");
    }
}

#[tokio::test]
async fn a_kill_of_the_principal_ends_its_open_embed_sessions() {
    let (state, _dir, portal, other) = edge(listing(&["dev", "portal", "other"])).await;
    // What reached each session: whether the server ended it, and why.
    let ended = |rx: tokio::sync::mpsc::Receiver<Cmd>| {
        let (tx, seen) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let mut rx = rx;
            let mut tx = Some(tx);
            while let Some(cmd) = rx.recv().await {
                if let Cmd::End(reason) = cmd
                    && let Some(tx) = tx.take()
                {
                    let _ = tx.send(reason);
                }
            }
        });
        seen
    };
    let embedded = |id: &str, owner: &str, user: Option<&str>| {
        ended(Hub::register_embed(&state.sessions, id, owner, user))
    };
    // portal's two embed sessions, for two users; a session of portal's that isn't an embed's
    // (none is, but the kill must not reach it); other's embed session; dev's page's session.
    let mine = [
        embedded("s-000000000000000000000011", &portal, Some("a@b.example")),
        embedded("s-000000000000000000000012", &portal, Some("c@d.example")),
    ];
    let untouched = [
        embedded("s-000000000000000000000013", &portal, None),
        embedded("s-000000000000000000000014", &other, Some("a@b.example")),
        embedded("s-000000000000000000000015", "dev", None),
    ];

    let (row, _) = crate::kills::kill_as(&state, &portal, "dev", "")
        .await
        .unwrap();
    // Its answer counts them among the sessions it closed.
    assert_eq!(row.outcome.map(|o| o.sessions), Some(2));
    for seen in mine {
        let reason = tokio::time::timeout(std::time::Duration::from_secs(5), seen)
            .await
            .expect("the kill ends the embed session")
            .unwrap();
        assert_eq!(reason, salsa_proto::control::CloseReason::Revoked);
    }
    for mut seen in untouched {
        assert!(
            seen.try_recv().is_err(),
            "only the killed principal's embed sessions end"
        );
    }
    // And its new tickets are refused, as before.
    assert!(state.kills.in_force(&portal).is_some());
}

/// A ticket for an embedder's user with a role reaches only the targets
/// that have it, and only a role the service principal has may be granted.
#[tokio::test]
async fn an_embedders_user_reaches_only_their_roles_targets() {
    let key = PopKey::generate();
    let (state, _dir, _, _) = edge(listing(&["dev", "portal", "helpdesk"])).await;
    // helpdesk has ops and support; sup-box has support, ops-box ops, and the agent's desktop
    // `desk` support.
    let helpdesk = state
        .db
        .run(|s| {
            add_ssh(s, "sup-box", &["support"])?;
            add_ssh(s, "desk", &["support"])?;
            let jwk = salsa_control::oauth::client::ClientKey::from_pkcs8(
                &salsa_control::oauth::client::ClientKey::generate_pkcs8(),
            )
            .unwrap()
            .jwk()
            .clone();
            Ok(s.add_principal(
                "helpdesk",
                &jwk,
                &["ops".to_owned(), "support".to_owned()],
                1,
            )?)
        })
        .await
        .unwrap();
    let p = Principal::Service(helpdesk.clone());
    let open = |target: &str, role: &str| json!({"target": target, "user": "a@b.example", "role": role, "jwk": key.jwk()});
    // With support, sup-box; not ops-box, which the principal may use but the role doesn't have.
    let (status, body) = post(&state, &p, open("sup-box", "support")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    not_found(
        &post(&state, &p, open("ops-box", "support")).await,
        "no such target",
    );
    // With ops, the other way round; with no role, both, as before.
    let (status, body) = post(&state, &p, open("ops-box", "ops")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    not_found(
        &post(&state, &p, open("sup-box", "ops")).await,
        "no such target",
    );
    for target in ["ops-box", "sup-box"] {
        let (status, body) = post(&state, &p, open_body(target, "a@b.example", &key)).await;
        assert_eq!(status, StatusCode::OK, "{target}: {body}");
    }
    // A role it doesn't have is forbidden, whatever the target, saying what it may grant; so is
    // any role from --dev's dev principal, which has none.
    let (status, body) = post(&state, &p, open("sup-box", "admin")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "forbidden");
    assert_eq!(
        body["error"]["message"],
        "this principal may not grant role \"admin\": it grants only its own roles (ops, support)"
    );
    let (status, body) = post(&state, &Principal::Dev, open("dev-ssh", "ops")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // A role that isn't a role's name, or isn't a string: the shape's error.
    for role in [json!("Ops"), json!(""), json!(7), json!(null)] {
        let body = json!({"target": "sup-box", "user": "a", "role": role, "jwk": key.jwk()});
        let (status, reply) = post(&state, &p, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {reply}");
    }
    // A view of its run's desktop on `desk` (support): with support, not with ops.
    let run = state.runs.keep_for_test(&helpdesk, desktop_run("desk"));
    let (driven, _p1) = state
        .agents
        .insert_desk(run.principal.id(), &run.lane(), "desk", false);
    let view = |role: &str| json!({"view": driven.handle, "user": "a@b.example", "role": role, "jwk": key.jwk()});
    let (status, body) = post(&state, &p, view("support")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    not_found(&post(&state, &p, view("ops")).await, "no such session");
    // Its resume is held to the role as the view is.
    let resume = |role: &str| json!({"resume": driven.handle, "viewer": "v-1", "user": "a@b.example", "role": role, "jwk": key.jwk()});
    let (status, body) = post(&state, &p, resume("support")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    not_found(&post(&state, &p, resume("ops")).await, "no such session");
}

/// The answer to `GET /embed/events?QUERY` from `p`: its status and JSON.
async fn follow(state: &AppState, p: &Principal, query: &str) -> (StatusCode, Value) {
    let uri: axum::http::Uri = format!("/api/v1/embed/events?{query}").parse().unwrap();
    let response = match events(state, p, &uri).await {
        Ok(response) => response,
        Err(e) => e.into_response(),
    };
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

/// An embedder follows its own sessions (and its runs'), its
/// confirmations and its runs' states; another principal's are never in its stream.
#[tokio::test]
async fn an_embedder_follows_its_own_events() {
    let (state, _dir, portal, other) = edge(listing(&["dev", "portal"])).await;
    let p = Principal::Service(portal.clone());
    // Not listed: not_found, as tickets are.
    let (status, _) = follow(&state, &Principal::Service(other.clone()), "").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    for query in [
        "after=x",
        "wait_ms=25001",
        "after=1&after=2",
        "wait_ms=0&wait_ms=5",
        "since=1",
    ] {
        let (status, body) = follow(&state, &p, query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
    }
    // An embed session of portal's, a session of its run's, and other's: the audit's opens and
    // closes are the stream's too.
    let run = format!("ru-000000000000000000000001/for:{portal}");
    let s1 = "s-000000000000000000000021";
    let s2 = "s-000000000000000000000022";
    state
        .audit
        .opened(s1, &portal, "terminal", "ops-box", "u", None, Some("a@b"));
    state.audit.opened(
        s2,
        &run,
        "agent",
        "ops-box",
        "u",
        Some("sh-000000000000000000000002"),
        None,
    );
    state.audit.opened(
        "s-000000000000000000000023",
        &other,
        "terminal",
        "ops-box",
        "u",
        None,
        None,
    );
    state.audit.closed(s1, "closed");
    let (status, body) = follow(&state, &p, "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let got: Vec<(String, String)> = body["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["type"].as_str().unwrap().to_owned(),
                e["session"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("session.started".to_owned(), s1.to_owned()),
            ("session.started".to_owned(), s2.to_owned()),
            ("session.ended".to_owned(), s1.to_owned()),
        ]
    );
    let events = body["events"].as_array().unwrap();
    assert_eq!(events[0]["user"], "a@b");
    assert_eq!(events[0]["kind"], "terminal");
    assert_eq!(events[1]["run"], "ru-000000000000000000000001");
    assert_eq!(events[1]["handle"], "sh-000000000000000000000002");
    assert_eq!(events[2]["reason"], "closed");
    assert_eq!(events[2]["target"], "ops-box");
    assert_eq!(body["missed"], false);
    // A follower with no after starts from who is connected: s2 alone (s1 ended, s3 is other's).
    let open = body["sessions"].as_array().expect("sessions");
    assert_eq!(open.len(), 1, "{body}");
    assert_eq!(open[0]["session"], s2);
    assert_eq!(open[0]["type"], "session.started");
    // A follower waits for the next, and has it once it comes.
    let after = body["after"].as_u64().unwrap();
    let waiting = {
        let (state, p) = (state.clone(), p.clone());
        tokio::spawn(
            async move { follow(&state, &p, &format!("after={after}&wait_ms=10000")).await },
        )
    };
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    state.audit.closed(s2, "run_ended");
    let (status, body) = waiting.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["events"][0]["type"], "session.ended");
    assert_eq!(body["events"][0]["session"], s2);
    assert_eq!(body["events"][0]["reason"], "run_ended");
    assert_eq!(
        body["sessions"],
        Value::Null,
        "a follower that missed nothing has no sessions"
    );
    // A session open at shutdown ends on the stream too, and isn't open after it.
    let after = body["after"].as_u64().unwrap();
    let s4 = "s-000000000000000000000024";
    state
        .audit
        .opened(s4, &portal, "desktop", "ops-box", "u", None, Some("c@d"));
    state
        .audit
        .shutdown(tokio::time::Instant::now() + std::time::Duration::from_secs(5))
        .await;
    let (_, body) = follow(&state, &p, &format!("after={after}")).await;
    let events = body["events"].as_array().unwrap();
    assert_eq!(events.len(), 2, "{body}");
    assert_eq!(events[1]["type"], "session.ended");
    assert_eq!(events[1]["session"], s4);
    assert_eq!(events[1]["reason"], "shutdown");
    assert_eq!(events[1]["user"], "c@d");
    let (_, body) = follow(&state, &p, "after=0").await;
    assert_eq!(body["sessions"], json!([]), "{body}");
}
