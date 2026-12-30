//! Inviting people, through the router: an admin's invitations and grants to an email, and the
//! invited person's passkey and sign-in.

use axum::Router;
use salsa_control::first_run::Code as InviteCode;
use salsa_control::passkey::soft::SoftPasskey;
use serde_json::{Value, json};

use crate::AppState;
use crate::app_api::tests::{
    Answer, LOGIN_HOST, PUBLIC, SO, call, h, header, problem, signed_in, target_input, with,
};
use crate::config::Config;
use crate::first_run::tests::state_with;

/// Login mode without step-up: these tests are about what follows it.
fn no_step_up() -> Config {
    Config {
        step_up: false,
        ..Config::login_without_file()
    }
}

/// Login mode with lab-ssh (lab) and dev-ssh (ops); frank (admin) and alice (ops), signed in.
struct World {
    state: AppState,
    _root: tempfile::TempDir,
    app: Router,
    frank: Vec<(&'static str, String)>,
    frank_id: String,
    alice: Vec<(&'static str, String)>,
}

async fn world() -> World {
    let (state, root) = state_with(no_step_up()).await;
    state
        .db
        .run(|s| {
            for (name, roles) in [("dev-ssh", &["ops"][..]), ("lab-ssh", &["lab"][..])] {
                let entry = target_input(name, "ssh", roles)
                    .check()
                    .map_err(|e| anyhow::anyhow!(e))?;
                s.add_target(&entry, false, 1)?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let (frank, frank_id) = signed_in(&state, "frank", &["admin"]).await;
    let (alice, _) = signed_in(&state, "alice", &["ops"]).await;
    let app = crate::http::router(state.clone());
    World {
        state,
        _root: root,
        app,
        frank: browser(Some(frank)),
        frank_id,
        alice: browser(Some(alice)),
    }
}

fn browser(cookie: Option<(&'static str, String)>) -> Vec<(&'static str, String)> {
    with(&h(&[("host", LOGIN_HOST), SO]), cookie.as_slice())
}

async fn send(
    app: &Router,
    method: &str,
    uri: &str,
    headers: &[(&'static str, String)],
    body: Option<Value>,
) -> Answer {
    call(app, method, uri, headers, body.map(|b| b.to_string())).await
}

/// The envelope's (status, code, message) of an `/auth/` route's refusal.
fn envelope(a: &Answer) -> (u16, &str, &str) {
    (
        a.status.as_u16(),
        a.json["error"]["code"].as_str().unwrap_or_default(),
        a.json["error"]["message"].as_str().unwrap_or_default(),
    )
}

/// The code in an invitation's link.
fn code_of(link: &str) -> String {
    let (base, code) = link.split_once("#code=").expect("a link with a code");
    assert_eq!(base, format!("{PUBLIC}/app/invite"));
    code.to_owned()
}

/// Uses the invitation of `code` with a new passkey: the finish's status and cookie.
async fn accept(app: &Router, code: &str) -> (u16, Option<String>, Value) {
    use tower::ServiceExt;
    let a = send(
        app,
        "POST",
        "/auth/invite/start",
        &browser(None),
        Some(json!({"code": code})),
    )
    .await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let (_, credential) = SoftPasskey::register(&a.json["publicKey"], PUBLIC);
    let body = json!({"ceremony": a.json["ceremony"], "credential": credential}).to_string();
    let response = app
        .clone()
        .oneshot(
            axum::http::Request::post("/auth/invite/finish")
                .header("host", LOGIN_HOST)
                .header("sec-fetch-site", "same-origin")
                .header("content-type", "application/json")
                .body(axum::body::Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    let cookie = response
        .headers()
        .get("set-cookie")
        .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_owned());
    (response.status().as_u16(), cookie, a.json)
}

/// An admin invites pat with lab: the link is shown once, the invitation listed; pat's link reads
/// who it invites, and with a passkey makes a local account, signed in, holding lab (lab-ssh), and
/// signing in with that passkey after. The used link is refused; each change audited, and the
/// code in no audit entry, no log and no store row.
#[tokio::test]
async fn an_admin_invites_a_person_who_signs_in_with_a_new_passkey() {
    let w = world().await;
    let invite = json!({"email": "Pat@Example.test", "name": "Pat", "roles": ["lab"]});

    // Refused to a non-admin; and each member's rule at its pointer.
    let a = send(
        &w.app,
        "POST",
        "/api/v1/admin/invitations",
        &w.alice,
        Some(invite.clone()),
    )
    .await;
    problem(&a, 403, "forbidden", &[]);
    let bad = json!({"email": "nope", "name": "", "roles": ["Bad"], "x": 1});
    let a = send(
        &w.app,
        "POST",
        "/api/v1/admin/invitations",
        &w.frank,
        Some(bad),
    )
    .await;
    problem(
        &a,
        400,
        "invalid_request",
        &[
            ("body", "/email"),
            ("body", "/name"),
            ("body", "/roles/0"),
            ("body", "/x"),
        ],
    );
    let a = send(
        &w.app,
        "POST",
        "/api/v1/admin/invitations",
        &w.frank,
        Some(json!({"email": "alice@example.test", "name": "A", "roles": []})),
    )
    .await;
    problem(&a, 400, "invalid_request", &[("body", "/email")]);

    // Made: 201, the link, and listed (without it).
    let a = send(
        &w.app,
        "POST",
        "/api/v1/admin/invitations",
        &w.frank,
        Some(invite.clone()),
    )
    .await;
    assert_eq!(a.status.as_u16(), 201, "{a:?}");
    let code = code_of(a.json["link"].as_str().unwrap());
    let made = a.json["invitation"].clone();
    assert_eq!(
        (
            &made["email"],
            &made["name"],
            &made["roles"],
            &made["expired"],
            &made["created_by"]
        ),
        (
            &json!("pat@example.test"),
            &json!("Pat"),
            &json!(["lab"]),
            &json!(false),
            &json!(w.frank_id)
        ),
    );
    let id = made["id"].as_str().unwrap().to_owned();
    let list = send(&w.app, "GET", "/api/v1/admin/invitations", &w.frank, None).await;
    assert_eq!(
        list.json,
        json!({"items": [made], "next_cursor": null}),
        "{list:?}"
    );
    // A second for the same email: refused while this one is live.
    let a = send(
        &w.app,
        "POST",
        "/api/v1/admin/invitations",
        &w.frank,
        Some(invite.clone()),
    )
    .await;
    problem(&a, 400, "invalid_request", &[("body", "/email")]);

    // A code that is no invitation's, and a malformed body.
    let a = send(
        &w.app,
        "POST",
        "/auth/invite/start",
        &browser(None),
        Some(json!({"code": "0000-0000-0000-0000-0000"})),
    )
    .await;
    assert_eq!(
        envelope(&a),
        (
            404,
            "not_found",
            "that link isn't an invitation's: check it was copied whole"
        )
    );
    let a = send(
        &w.app,
        "POST",
        "/auth/invite/start",
        &browser(None),
        Some(json!({"code": code, "x": 1})),
    )
    .await;
    assert_eq!(a.status.as_u16(), 400, "{a:?}");

    // Used: a local account, signed in by its passkey, holding lab.
    let (status, cookie, started) = accept(&w.app, &code).await;
    assert_eq!(
        (started["email"].as_str(), started["name"].as_str()),
        (Some("pat@example.test"), Some("Pat"))
    );
    // Who invited them: the admin's name, else email.
    assert_eq!(started["invited_by"], json!("frank name"), "{started}");
    assert_eq!(status, 204);
    let pat = browser(Some(header("cookie", &cookie.unwrap())));
    let me = send(&w.app, "GET", "/api/v1/me", &pat, None).await;
    assert_eq!(
        (
            &me.json["email"],
            &me.json["method"],
            &me.json["roles"],
            &me.json["admin"]
        ),
        (
            &json!("pat@example.test"),
            &json!("passkey"),
            &json!(["lab"]),
            &json!(false)
        ),
        "{me:?}"
    );
    let targets = send(&w.app, "GET", "/api/v1/targets", &pat, None).await;
    let names: Vec<&str> = targets.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["lab-ssh"]);
    let users = send(&w.app, "GET", "/api/v1/admin/users?q=pat", &w.frank, None).await;
    assert_eq!(
        (
            &users.json["items"][0]["kind"],
            &users.json["items"][0]["passkeys"]
        ),
        (&json!("local"), &json!(1)),
        "{users:?}"
    );

    // The link again: refused as used; the list is empty.
    let a = send(
        &w.app,
        "POST",
        "/auth/invite/start",
        &browser(None),
        Some(json!({"code": code})),
    )
    .await;
    assert_eq!(
        envelope(&a),
        (
            404,
            "not_found",
            "this invitation has been used: sign in with the passkey it made"
        )
    );
    let list = send(&w.app, "GET", "/api/v1/admin/invitations", &w.frank, None).await;
    assert_eq!(list.json["items"], json!([]));

    // Audited, the code nowhere: not in an entry, nor the store's files.
    w.state.audit.written().await;
    let entries = w.state.db.run(|s| s.audit_entries(0)).await.unwrap();
    let mine: Vec<(String, String, String)> = entries
        .iter()
        .filter(|e| e.subject == id || e.subject == "pat@example.test")
        .map(|e| (e.actor.clone(), e.action.clone(), e.subject.clone()))
        .collect();
    let pat_id = me.json["id"].as_str().unwrap().to_owned();
    assert_eq!(
        mine,
        [
            (w.frank_id.clone(), "invitation.created".into(), id.clone()),
            (
                w.frank_id.clone(),
                "role.granted".into(),
                "pat@example.test".into()
            ),
            (pat_id, "invitation.accepted".into(), id.clone()),
        ]
    );
    let bare: String = code.chars().filter(|c| *c != '-').collect();
    let text =
        serde_json::to_string(&entries.iter().map(|e| &e.detail).collect::<Vec<_>>()).unwrap();
    assert!(!text.contains(&bare) && !text.contains(&code));
    for entry in std::fs::read_dir(w._root.path().join("state")).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let bytes = std::fs::read(&path).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(
                !text.contains(&bare) && !text.contains(&code),
                "{}",
                path.display()
            );
        }
    }
}

/// A sign-in link (`salsa user link`) signs a person in to the account they have, with a passkey
/// more, and is refused once used; Users' list never has it.
#[tokio::test]
async fn a_sign_in_link_adds_a_passkey_to_the_account_it_names() {
    let w = world().await;
    let invite = json!({"email": "pat@example.test", "name": "Pat", "roles": ["lab"]});
    let uri = "/api/v1/admin/invitations";
    let a = send(&w.app, "POST", uri, &w.frank, Some(invite)).await;
    let (status, cookie, _) = accept(&w.app, &code_of(a.json["link"].as_str().unwrap())).await;
    assert_eq!(status, 204);
    let pat = browser(Some(header("cookie", &cookie.unwrap())));
    let first = send(&w.app, "GET", "/api/v1/me", &pat, None).await;

    let code = InviteCode::generate();
    let digest = code.digest();
    let made = w
        .state
        .db
        .run(move |s| {
            let now = salsa_control::store::now();
            s.create_sign_in_link(Some("pat@example.test"), &digest, "cli:0", now)
        })
        .await
        .unwrap();
    assert!(made.is_ok(), "{made:?}");
    let list = send(&w.app, "GET", uri, &w.frank, None).await;
    assert_eq!(list.json["items"], json!([]));

    let (status, cookie, started) = accept(&w.app, &code.display()).await;
    assert_eq!(status, 204);
    assert_eq!(
        (&started["email"], &started["invited_by"]),
        (&json!("pat@example.test"), &Value::Null)
    );
    let pat = browser(Some(header("cookie", &cookie.unwrap())));
    let again = send(&w.app, "GET", "/api/v1/me", &pat, None).await;
    assert_eq!(
        (&again.json["id"], &again.json["roles"]),
        (&first.json["id"], &json!(["lab"])),
        "{again:?}"
    );
    let passkeys = send(&w.app, "GET", "/api/v1/me/passkeys", &pat, None).await;
    assert_eq!(passkeys.json["items"].as_array().unwrap().len(), 2);

    let body = json!({"code": code.display().as_str()});
    let a = send(
        &w.app,
        "POST",
        "/auth/invite/start",
        &browser(None),
        Some(body),
    )
    .await;
    assert_eq!(a.status.as_u16(), 404, "{a:?}");
}

/// An admin withdraws an invitation by its tag (428 without one, 412 with another), after which
/// its link and a ceremony started before are refused as withdrawn; `--dev` makes none.
#[tokio::test]
async fn a_withdrawn_invitation_is_refused() {
    let w = world().await;
    let invite = json!({"email": "sam@example.test", "name": "Sam", "roles": []});
    let a = send(
        &w.app,
        "POST",
        "/api/v1/admin/invitations",
        &w.frank,
        Some(invite),
    )
    .await;
    assert_eq!(a.status.as_u16(), 201, "{a:?}");
    let code = code_of(a.json["link"].as_str().unwrap());
    let id = a.json["invitation"]["id"].as_str().unwrap().to_owned();
    let tag = a.json["invitation"]["etag"].as_str().unwrap().to_owned();
    // A ceremony started before the withdrawal.
    let started = send(
        &w.app,
        "POST",
        "/auth/invite/start",
        &browser(None),
        Some(json!({"code": code})),
    )
    .await;
    assert_eq!(started.status.as_u16(), 200, "{started:?}");

    let uri = format!("/api/v1/admin/invitations/{id}");
    let a = send(&w.app, "DELETE", &uri, &w.frank, None).await;
    problem(&a, 428, "precondition_required", &[]);
    let a = send(
        &w.app,
        "DELETE",
        &uri,
        &with(&w.frank, &[header("if-match", "\"other\"")]),
        None,
    )
    .await;
    problem(&a, 412, "stale", &[]);
    let a = send(
        &w.app,
        "DELETE",
        &uri,
        &with(&w.alice, &[header("if-match", &tag)]),
        None,
    )
    .await;
    problem(&a, 403, "forbidden", &[]);
    let a = send(
        &w.app,
        "DELETE",
        &uri,
        &with(&w.frank, &[header("if-match", &tag)]),
        None,
    )
    .await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
    let a = send(
        &w.app,
        "DELETE",
        &uri,
        &with(&w.frank, &[header("if-match", &tag)]),
        None,
    )
    .await;
    problem(&a, 404, "not_found", &[]);

    let a = send(
        &w.app,
        "POST",
        "/auth/invite/start",
        &browser(None),
        Some(json!({"code": code})),
    )
    .await;
    assert_eq!(
        envelope(&a),
        (
            404,
            "not_found",
            "an admin withdrew this invitation: ask them for a new one"
        )
    );
    let (_, credential) = SoftPasskey::register(&started.json["publicKey"], PUBLIC);
    let body = json!({"ceremony": started.json["ceremony"], "credential": credential});
    let a = send(
        &w.app,
        "POST",
        "/auth/invite/finish",
        &browser(None),
        Some(body),
    )
    .await;
    assert_eq!(
        envelope(&a),
        (
            404,
            "not_found",
            "an admin withdrew this invitation: ask them for a new one"
        )
    );
    let users = w.state.db.run(|s| s.list_users()).await.unwrap();
    assert!(
        users
            .iter()
            .all(|(u, _)| u.email.as_deref() != Some("sam@example.test"))
    );
    let last = w
        .state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(
        (last.actor, last.action, last.subject),
        (w.frank_id.clone(), "invitation.withdrawn".into(), id)
    );

    // A new one for the email may be made now.
    let invite = json!({"email": "sam@example.test", "name": "Sam", "roles": []});
    let a = send(
        &w.app,
        "POST",
        "/api/v1/admin/invitations",
        &w.frank,
        Some(invite),
    )
    .await;
    assert_eq!(a.status.as_u16(), 201, "{a:?}");
}

/// The detail of a 400's error at body member `name`.
fn detail_at<'a>(a: &'a Answer, name: &str) -> &'a str {
    a.json["errors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == name)
        .and_then(|e| e["detail"].as_str())
        .unwrap_or_else(|| panic!("no error at {name}: {a:?}"))
}

/// An invitation whose email has signed in through the identity
/// provider since, or whose admin is no longer one, is refused at start (before the browser makes
/// a passkey) and at finish (a ceremony started before), and listed as blocked with who made it.
/// A refusal names the person, never an id; a name of only spaces is refused.
#[tokio::test]
async fn a_blocked_invitation_is_refused_before_a_passkey_and_listed_so() {
    let w = world().await;
    let make =
        |email: &str, roles: &[&str]| json!({"email": email, "name": "Someone", "roles": roles});
    let mut codes = Vec::new();
    for (email, roles) in [
        ("erin@example.test", &["lab"][..]),
        ("yy@example.test", &["admin"][..]),
    ] {
        let a = send(
            &w.app,
            "POST",
            "/api/v1/admin/invitations",
            &w.frank,
            Some(make(email, roles)),
        )
        .await;
        assert_eq!(a.status.as_u16(), 201, "{a:?}");
        assert_eq!(
            (
                &a.json["invitation"]["blocked"],
                &a.json["invitation"]["created_by_name"]
            ),
            (&Value::Null, &json!("frank name"))
        );
        codes.push(code_of(a.json["link"].as_str().unwrap()));
    }

    // The refusals name the person, and no id.
    let a = send(
        &w.app,
        "POST",
        "/api/v1/admin/invitations",
        &w.frank,
        Some(make("alice@example.test", &[])),
    )
    .await;
    assert_eq!(
        detail_at(&a, "/email"),
        "alice name has an account with this email already: give them roles on their page"
    );
    let a = send(
        &w.app,
        "POST",
        "/api/v1/admin/invitations",
        &w.frank,
        Some(make("erin@example.test", &[])),
    )
    .await;
    assert_eq!(
        detail_at(&a, "/email"),
        "this email has a pending invitation: withdraw it to invite again"
    );
    let a = send(
        &w.app,
        "POST",
        "/api/v1/admin/invitations",
        &w.frank,
        Some(json!({"email": "zed@example.test", "name": "   ", "roles": []})),
    )
    .await;
    assert_eq!(
        detail_at(&a, "/name"),
        "it must have a character that isn't a space"
    );

    // A ceremony started for erin, then erin signs in through the identity provider.
    let started = send(
        &w.app,
        "POST",
        "/auth/invite/start",
        &browser(None),
        Some(json!({"code": codes[0]})),
    )
    .await;
    assert_eq!(started.status.as_u16(), 200, "{started:?}");
    let (erin, _) = signed_in(&w.state, "erin", &[]).await;
    let taken = "you have an account with this email already: sign in with it, and ask an admin \
                 for the roles this invitation would have given";
    let a = send(
        &w.app,
        "POST",
        "/auth/invite/start",
        &browser(None),
        Some(json!({"code": codes[0]})),
    )
    .await;
    assert_eq!(envelope(&a), (404, "not_found", taken));
    let (_, credential) = SoftPasskey::register(&started.json["publicKey"], PUBLIC);
    let body = json!({"ceremony": started.json["ceremony"], "credential": credential});
    let a = send(
        &w.app,
        "POST",
        "/auth/invite/finish",
        &browser(None),
        Some(body),
    )
    .await;
    assert_eq!(envelope(&a), (404, "not_found", taken));
    let me = send(&w.app, "GET", "/api/v1/me", &browser(Some(erin)), None).await;
    assert_eq!(me.json["roles"], json!([]), "{me:?}");

    // frank loses admin: his invitation of yy (admin) grants nothing.
    let frank_email = "frank@example.test".to_owned();
    w.state
        .db
        .run(move |s| s.revoke(&frank_email, "admin"))
        .await
        .unwrap();
    let a = send(
        &w.app,
        "POST",
        "/auth/invite/start",
        &browser(None),
        Some(json!({"code": codes[1]})),
    )
    .await;
    assert_eq!(
        envelope(&a),
        (
            404,
            "not_found",
            "the admin who invited you is no longer an admin: ask an admin for a new invitation"
        )
    );

    // Another admin sees both blocked, and who made them.
    let (ada, _) = signed_in(&w.state, "ada", &["admin"]).await;
    let list = send(
        &w.app,
        "GET",
        "/api/v1/admin/invitations",
        &browser(Some(ada)),
        None,
    )
    .await;
    // Made in the same second, they are in their ids' order: sorted by email here.
    let mut seen: Vec<(&Value, &Value, &Value)> = list.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (&i["email"], &i["blocked"], &i["created_by_name"]))
        .collect();
    seen.sort_by_key(|(email, _, _)| email.as_str());
    assert_eq!(
        seen,
        [
            (
                &json!("erin@example.test"),
                &json!("taken"),
                &json!("frank name")
            ),
            (
                &json!("yy@example.test"),
                &json!("inviter"),
                &json!("frank name")
            ),
        ],
        "{list:?}"
    );
}

/// An admin grants roles to an email no one has signed in with; its person holds them at their
/// first sign-in, and Roles lists the email. Audited as the admin; refused to anyone else.
#[tokio::test]
async fn an_admin_grants_a_role_to_an_email_before_its_first_sign_in() {
    let w = world().await;
    let grant = json!({"email": "Kim@example.test", "roles": ["lab"]});
    let a = send(
        &w.app,
        "POST",
        "/api/v1/admin/grants",
        &w.alice,
        Some(grant.clone()),
    )
    .await;
    problem(&a, 403, "forbidden", &[]);
    let a = send(
        &w.app,
        "POST",
        "/api/v1/admin/grants",
        &w.frank,
        Some(json!({"email": "kim", "roles": []})),
    )
    .await;
    problem(
        &a,
        400,
        "invalid_request",
        &[("body", "/email"), ("body", "/roles")],
    );
    let a = send(
        &w.app,
        "POST",
        "/api/v1/admin/grants",
        &w.frank,
        Some(grant),
    )
    .await;
    assert_eq!(
        a.json,
        json!({"email": "kim@example.test", "roles": ["lab"]}),
        "{a:?}"
    );
    let roles = send(&w.app, "GET", "/api/v1/admin/roles", &w.frank, None).await;
    let lab = roles.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["role"] == "lab")
        .unwrap()
        .clone();
    assert_eq!(lab["emails"], json!(["kim@example.test"]));
    w.state.audit.written().await;
    let last = w
        .state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(
        (
            last.actor.as_str(),
            last.action.as_str(),
            last.subject.as_str()
        ),
        (w.frank_id.as_str(), "role.granted", "kim@example.test")
    );

    // kim's first sign-in: lab.
    let (kim, _) = signed_in(&w.state, "kim", &[]).await;
    let me = send(&w.app, "GET", "/api/v1/me", &browser(Some(kim)), None).await;
    assert_eq!(me.json["roles"], json!(["lab"]), "{me:?}");
}

/// `--dev` signs no one in: an invitation is refused there.
#[tokio::test]
async fn dev_mode_makes_no_invitation() {
    let (state, _dir, agent) = crate::app_api::tests::dev_state(&[]).await;
    let app = crate::http::router(state);
    let uri = "/api/v1/admin/invitations";
    let headers = crate::app_api::tests::dpop(&agent, "POST", crate::app_api::tests::DEV_HOST, uri);
    let body = json!({"email": "pat@example.test", "name": "Pat", "roles": []});
    let a = send(&app, "POST", uri, &headers, Some(body)).await;
    problem(&a, 403, "forbidden", &[]);
}
