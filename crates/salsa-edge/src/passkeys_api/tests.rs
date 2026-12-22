//! The passkey operations through the router.

use axum::Router;
use salsa_control::passkey::soft::SoftPasskey;
use serde_json::{Value, json};

use crate::AppState;
use crate::app_api::tests::{
    Answer, DEV_HOST, LOGIN_HOST, PUBLIC, SO, call, dev_state, h, header, problem, signed_in, with,
};
use crate::config::Config;
use crate::first_run::tests::state_with;

/// A sign-in session of `user` made `age` seconds ago: its cookie header.
async fn session_aged(state: &AppState, user: &str, age: i64) -> (&'static str, String) {
    let user = user.to_owned();
    let token = state
        .db
        .run(move |s| {
            let now = salsa_control::store::now();
            let token = s.create_session(
                &user,
                salsa_control::sessions::Method::Oidc,
                3600,
                now - age,
            )?;
            Ok(token.expose().to_owned())
        })
        .await
        .unwrap();
    ("cookie", format!("__Host-salsa_session={token}"))
}

fn browser(cookie: &(&'static str, String)) -> Vec<(&'static str, String)> {
    with(
        &h(&[("host", LOGIN_HOST), SO]),
        std::slice::from_ref(cookie),
    )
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

/// Adds a passkey for the caller through the API: its `Passkey`, and the authenticator.
async fn add(app: &Router, headers: &[(&'static str, String)]) -> (Value, SoftPasskey) {
    let a = send(
        app,
        "POST",
        "/api/v1/me/passkeys/registrations",
        headers,
        None,
    )
    .await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let (soft, credential) = SoftPasskey::register(&a.json["publicKey"], PUBLIC);
    let body = json!({"ceremony": a.json["ceremony"], "credential": credential});
    let a = send(app, "POST", "/api/v1/me/passkeys", headers, Some(body)).await;
    assert_eq!(a.status.as_u16(), 201, "{a:?}");
    assert_eq!(a.etag.as_deref(), a.json["etag"].as_str(), "{a:?}");
    (a.json, soft)
}

/// List, registration (its window), create (another's ceremony, a credential that
/// doesn't verify), delete by tag (428, 404 for another's, 412, 204), each the caller's own;
/// DPoP's 401 and `--dev`'s browser's 403.
#[tokio::test]
async fn passkeys_through_the_api_are_the_callers_own() {
    let (state, _root) = state_with(Config::login_without_file()).await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (bob, _) = signed_in(&state, "bob", &[]).await;
    let old = session_aged(&state, &alice_id, 601).await;
    let app = crate::http::router(state.clone());
    let (a, b) = (browser(&alice), browser(&bob));

    // An empty list.
    let list = send(&app, "GET", "/api/v1/me/passkeys", &a, None).await;
    assert_eq!(
        list.json,
        json!({"items": [], "next_cursor": null}),
        "{list:?}"
    );
    // The registration's options: alice's email, discoverable.
    let r = send(&app, "POST", "/api/v1/me/passkeys/registrations", &a, None).await;
    assert_eq!(r.status.as_u16(), 200, "{r:?}");
    assert_eq!(r.json["publicKey"]["user"]["name"], "alice@example.test");
    assert_eq!(
        r.json["publicKey"]["authenticatorSelection"]["residentKey"],
        "required"
    );
    // A sign-in 601 s old: 403 for both writes that add.
    let o = browser(&old);
    let late = send(&app, "POST", "/api/v1/me/passkeys/registrations", &o, None).await;
    problem(&late, 403, "forbidden", &[]);
    assert_eq!(late.json["detail"], "sign in again to add a passkey");
    let body = json!({"ceremony": r.json["ceremony"], "credential": {}});
    problem(
        &send(&app, "POST", "/api/v1/me/passkeys", &o, Some(body.clone())).await,
        403,
        "forbidden",
        &[],
    );
    // bob can't finish alice's ceremony (400 at /ceremony), and it stays alice's.
    let (_, credential) = SoftPasskey::register(&r.json["publicKey"], PUBLIC);
    let theirs = json!({"ceremony": r.json["ceremony"], "credential": credential});
    let a1 = send(
        &app,
        "POST",
        "/api/v1/me/passkeys",
        &b,
        Some(theirs.clone()),
    )
    .await;
    problem(&a1, 400, "invalid_request", &[("body", "/ceremony")]);
    // A credential that doesn't verify: 400 at /credential, and the ceremony is spent.
    let r2 = send(&app, "POST", "/api/v1/me/passkeys/registrations", &a, None).await;
    let bad = json!({"ceremony": r2.json["ceremony"], "credential": {"id": "x"}});
    let a2 = send(&app, "POST", "/api/v1/me/passkeys", &a, Some(bad)).await;
    problem(&a2, 400, "invalid_request", &[("body", "/credential")]);
    // The body's shape, each member by its pointer.
    for (body, pointer) in [
        (json!([]), ""),
        (json!({"credential": {}}), "/ceremony"),
        (json!({"ceremony": "c", "credential": "x"}), "/credential"),
        (
            json!({"ceremony": "c", "credential": {}, "more": 1}),
            "/more",
        ),
    ] {
        let x = send(&app, "POST", "/api/v1/me/passkeys", &a, Some(body)).await;
        problem(&x, 400, "invalid_request", &[("body", pointer)]);
    }
    // alice finishes her own: 201, then listed.
    let created = send(&app, "POST", "/api/v1/me/passkeys", &a, Some(theirs)).await;
    assert_eq!(created.status.as_u16(), 201, "{created:?}");
    let pk = created.json.clone();
    let keys: Vec<&String> = pk.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["id", "created_at", "last_used_at", "etag"]);
    assert_eq!(pk["last_used_at"], Value::Null);
    let (second, _) = add(&app, &a).await;
    let list = send(&app, "GET", "/api/v1/me/passkeys", &a, None).await;
    // By created_at, then id: two added in one second come by id.
    let mut both = vec![pk.clone(), second.clone()];
    both.sort_by_key(|p| {
        (
            p["created_at"].as_str().unwrap().to_owned(),
            p["id"].as_str().unwrap().to_owned(),
        )
    });
    assert_eq!(list.json["items"], json!(both), "{list:?}");
    let page = send(&app, "GET", "/api/v1/me/passkeys?limit=1", &a, None).await;
    let cursor = page.json["next_cursor"].as_str().unwrap().to_owned();
    let rest = send(
        &app,
        "GET",
        &format!("/api/v1/me/passkeys?limit=1&cursor={cursor}"),
        &a,
        None,
    )
    .await;
    assert_eq!(rest.json["items"], json!([both[1]]));
    assert_eq!(rest.json["next_cursor"], Value::Null);
    let x = send(&app, "GET", "/api/v1/me/passkeys?q=x", &a, None).await;
    problem(&x, 400, "invalid_request", &[("query", "q")]);
    // bob's list is his own.
    let list = send(&app, "GET", "/api/v1/me/passkeys", &b, None).await;
    assert_eq!(list.json["items"], json!([]));

    // Delete: 428 without If-Match; 404 for bob, and for an unknown id; 412 for a wrong tag;
    // 204 with the tag.
    let uri = format!("/api/v1/me/passkeys/{}", pk["id"].as_str().unwrap());
    problem(
        &send(&app, "DELETE", &uri, &a, None).await,
        428,
        "precondition_required",
        &[],
    );
    let tag = header("if-match", pk["etag"].as_str().unwrap());
    problem(
        &send(
            &app,
            "DELETE",
            &uri,
            &with(&b, std::slice::from_ref(&tag)),
            None,
        )
        .await,
        404,
        "not_found",
        &[],
    );
    problem(
        &send(
            &app,
            "DELETE",
            "/api/v1/me/passkeys/pk-000000000000000000000000",
            &with(&a, &[header("if-match", "*")]),
            None,
        )
        .await,
        404,
        "not_found",
        &[],
    );
    let wrong = header("if-match", second["etag"].as_str().unwrap());
    problem(
        &send(&app, "DELETE", &uri, &with(&a, &[wrong]), None).await,
        412,
        "stale",
        &[],
    );
    let gone = send(&app, "DELETE", &uri, &with(&a, &[tag]), None).await;
    assert_eq!(gone.status.as_u16(), 204, "{gone:?}");
    let list = send(&app, "GET", "/api/v1/me/passkeys", &a, None).await;
    assert_eq!(list.json["items"], json!([second]));

    // Cross-site writes: 403; a GET typed in the address bar (none) is fine.
    let cross = with(
        &h(&[("host", LOGIN_HOST), ("sec-fetch-site", "same-site")]),
        std::slice::from_ref(&alice),
    );
    problem(
        &send(
            &app,
            "POST",
            "/api/v1/me/passkeys/registrations",
            &cross,
            None,
        )
        .await,
        403,
        "forbidden",
        &[],
    );
    let none = with(
        &h(&[("host", LOGIN_HOST), ("sec-fetch-site", "none")]),
        std::slice::from_ref(&alice),
    );
    assert_eq!(
        send(&app, "GET", "/api/v1/me/passkeys", &none, None)
            .await
            .status
            .as_u16(),
        200
    );
    // An Authorization header: 401, the cookie never read.
    let dpop = with(&a, &[header("authorization", "DPoP x")]);
    problem(
        &send(&app, "GET", "/api/v1/me/passkeys", &dpop, None).await,
        401,
        "unauthenticated",
        &[],
    );

    // --dev's browser: 403 after the request's own checks.
    let (dev, _dir, _agent) = dev_state(&[]).await;
    let app = crate::http::router(dev);
    let d = h(&[("host", DEV_HOST), SO]);
    for (method, uri, body) in [
        ("GET", "/api/v1/me/passkeys", None),
        ("POST", "/api/v1/me/passkeys/registrations", None),
        (
            "POST",
            "/api/v1/me/passkeys",
            Some(json!({"ceremony": "c", "credential": {}})),
        ),
    ] {
        let x = send(&app, method, uri, &d, body).await;
        problem(&x, 403, "forbidden", &[]);
        assert_eq!(x.json["detail"], "passkeys belong to people who sign in");
    }
    problem(
        &send(&app, "DELETE", "/api/v1/me/passkeys/pk-1", &d, None).await,
        428,
        "precondition_required",
        &[],
    );
    problem(
        &send(&app, "POST", "/api/v1/me/passkeys", &d, Some(json!({}))).await,
        400,
        "invalid_request",
        &[("body", "/ceremony")],
    );
}

/// A local account (first run's) can't remove its last passkey, by `*` or by its tag;
/// with two, it removes one. An OIDC user's last is removed.
#[tokio::test]
async fn a_local_users_last_passkey_cant_be_removed() {
    let (state, _root) = state_with(Config::login_without_file()).await;
    let root = state
        .db
        .run(|s| {
            let admin = salsa_control::first_run::FirstAdmin {
                email: "root@example.test".into(),
                name: "Root".into(),
                handle: [1; 16],
                credential_id: b"root-1".to_vec(),
                passkey: "{}".into(),
                role: "admin".into(),
            };
            Ok(
                s.complete_first_run(&admin, &["admin".to_owned()], salsa_control::store::now())?
                    .unwrap(),
            )
        })
        .await
        .unwrap();
    let root_cookie = session_aged(&state, &root, 0).await;
    let (alice, _) = signed_in(&state, "alice", &[]).await;
    let app = crate::http::router(state.clone());
    let r = browser(&root_cookie);

    let list = send(&app, "GET", "/api/v1/me/passkeys", &r, None).await;
    let only = list.json["items"][0].clone();
    let uri = format!("/api/v1/me/passkeys/{}", only["id"].as_str().unwrap());
    let refused = send(
        &app,
        "DELETE",
        &uri,
        &with(&r, &[header("if-match", "*")]),
        None,
    )
    .await;
    problem(&refused, 403, "forbidden", &[]);
    assert_eq!(
        refused.json["detail"],
        "this is your only way to sign in: add another passkey first"
    );
    // Its own tag, as the old page's route asked with its id alone, keeps it too.
    let own = header("if-match", only["etag"].as_str().unwrap());
    let refused = send(&app, "DELETE", &uri, &with(&r, &[own]), None).await;
    problem(&refused, 403, "forbidden", &[]);
    assert_eq!(
        send(&app, "GET", "/api/v1/me/passkeys", &r, None)
            .await
            .json["items"],
        json!([only])
    );
    // With a second, the first goes; the second is then the last.
    let (second, _) = add(&app, &r).await;
    let tag = header("if-match", only["etag"].as_str().unwrap());
    assert_eq!(
        send(&app, "DELETE", &uri, &with(&r, &[tag]), None)
            .await
            .status
            .as_u16(),
        204
    );
    let uri = format!("/api/v1/me/passkeys/{}", second["id"].as_str().unwrap());
    problem(
        &send(
            &app,
            "DELETE",
            &uri,
            &with(&r, &[header("if-match", "*")]),
            None,
        )
        .await,
        403,
        "forbidden",
        &[],
    );

    // An OIDC user's last passkey is removed: they sign in through the IdP.
    let a = browser(&alice);
    let (pk, _) = add(&app, &a).await;
    let uri = format!("/api/v1/me/passkeys/{}", pk["id"].as_str().unwrap());
    let tag = header("if-match", pk["etag"].as_str().unwrap());
    assert_eq!(
        send(&app, "DELETE", &uri, &with(&a, &[tag]), None)
            .await
            .status
            .as_u16(),
        204
    );
}
