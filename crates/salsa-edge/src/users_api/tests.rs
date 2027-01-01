//! Users and roles through the router, and turning a
//! user off.

use axum::Router;
use serde_json::{Value, json};

use crate::AppState;
use crate::app_api::tests::{
    Answer, LOGIN_HOST, SO, call, dpop, h, header, problem, signed_in, target_input, with,
};
use crate::config::Config;
use crate::first_run::tests::state_with;
use crate::oauth::testing::TestAgent;

/// Login mode without step-up: these tests are about what follows it.
fn no_step_up() -> Config {
    Config {
        step_up: false,
        ..Config::login_without_file()
    }
}

/// Login mode with `[admin]`'s default, dev-ssh (ops), lab-ssh (lab) and an agent's sandbox
/// target holding ops; frank (admin), alice (ops), and the service principals `ci` (ops) and
/// `boss` (admin): their cookies and ids.
struct World {
    state: AppState,
    _root: tempfile::TempDir,
    app: Router,
    frank: (&'static str, String),
    frank_id: String,
    alice: (&'static str, String),
    alice_id: String,
    ci: String,
    boss: String,
}

async fn world() -> World {
    world_with(no_step_up()).await
}

/// [`world`], with `config`.
async fn world_with(config: Config) -> World {
    let (state, root) = state_with(config).await;
    let (ci, boss) = state
        .db
        .run(|s| {
            for (name, roles) in [("dev-ssh", &["ops"][..]), ("lab-ssh", &["lab"][..])] {
                let entry = target_input(name, "ssh", roles)
                    .check()
                    .map_err(|e| anyhow::anyhow!(e))?;
                s.add_target(&entry, false, 1)?;
            }
            // An agent's sandbox target holding ops: never in the roles' list.
            let mut sandbox = target_input("x-sbx", "ssh", &["ops"])
                .check()
                .map_err(|e| anyhow::anyhow!(e))?
                .target;
            sandbox.name = "sbx-x".into();
            sandbox.sandbox = Some(salsa_control::inventory::Sandbox {
                owner: "sp-x".into(),
                expires_at: i64::MAX,
            });
            s.register_sandbox_target(&sandbox, 1)
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            s.execute_batch("INSERT OR IGNORE INTO target_roles VALUES ('sbx-x', 'ops')")?;
            let jwk = || {
                salsa_control::oauth::client::ClientKey::from_pkcs8(
                    &salsa_control::oauth::client::ClientKey::generate_pkcs8(),
                )
                .unwrap()
                .jwk()
                .clone()
            };
            let ci = s.add_principal("ci", &jwk(), &["ops".to_owned()], 1)?;
            let boss = s.add_principal("boss", &jwk(), &["admin".to_owned()], 1)?;
            Ok((ci, boss))
        })
        .await
        .unwrap();
    let (frank, frank_id) = signed_in(&state, "frank", &["admin"]).await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let app = crate::http::router(state.clone());
    World {
        state,
        _root: root,
        app,
        frank,
        frank_id,
        alice,
        alice_id,
        ci,
        boss,
    }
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

/// A tagged 200: its tag.
fn tag_of(a: &Answer) -> String {
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let tag = a.json["etag"].as_str().unwrap().to_owned();
    assert_eq!(a.etag.as_deref(), Some(tag.as_str()), "{a:?}");
    tag
}

fn settings(roles: &[&str], disabled: bool) -> Value {
    json!({"roles": roles, "disabled": disabled})
}

/// The audit's entries from `from` on: (actor, action, subject, detail).
async fn audited(state: &AppState, from: usize) -> Vec<(String, String, String, Value)> {
    state.audit.written().await;
    state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .into_iter()
        .skip(from)
        .map(|e| (e.actor, e.action, e.subject, e.detail))
        .collect()
}

async fn audit_len(state: &AppState) -> usize {
    audited(state, 0).await.len()
}

/// Lists and reads with tags; a `PUT`'s 428, 404, 412 `exists` and `stale`,
/// 413 and 400s; roles become the email's grants (`me`, the CLI's list), and an unverified
/// email's 400; of two writers with one tag, one wins.
#[tokio::test]
async fn admin_user_edits_take_an_etag_and_grant_roles_by_email() {
    let w = world().await;
    let f = browser(&w.frank);
    // An unverified email, signed in.
    let mallory = w
        .state
        .db
        .run(|s| {
            s.upsert_user(
                &salsa_control::users::Identity {
                    issuer: "https://127.0.0.1:9/dex".into(),
                    subject: "mallory".into(),
                    email: Some("mallory@example.test".into()),
                    email_verified: false,
                    name: Some("Mallory".into()),
                },
                salsa_control::store::now(),
            )
        })
        .await
        .unwrap();

    // The list, by created_at then id, and its search; each item tagged as its GET.
    let list = send(&w.app, "GET", "/api/v1/admin/users", &f, None).await;
    assert_eq!(list.status.as_u16(), 200, "{list:?}");
    let items = list.json["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    let alice = items
        .iter()
        .find(|u| u["id"] == w.alice_id.as_str())
        .unwrap()
        .clone();
    let keys: Vec<&String> = alice.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "id",
            "kind",
            "issuer",
            "email",
            "email_verified",
            "name",
            "settings",
            "passkeys",
            "created_at",
            "last_login_at",
            "disabled_at",
            "etag",
            "unreached"
        ]
    );
    assert_eq!(alice["kind"], "oidc");
    assert_eq!(alice["issuer"], "https://127.0.0.1:9/dex");
    assert_eq!(alice["settings"], settings(&["ops"], false));
    assert_eq!(
        (&alice["passkeys"], &alice["disabled_at"]),
        (&json!(0), &Value::Null)
    );
    let found = send(&w.app, "GET", "/api/v1/admin/users?q=ALICE", &f, None).await;
    assert_eq!(found.json["items"], json!([alice]));
    let none = send(&w.app, "GET", "/api/v1/admin/users?q=nobody", &f, None).await;
    assert_eq!(none.json, json!({"items": [], "next_cursor": null}));
    let page = send(&w.app, "GET", "/api/v1/admin/users?limit=2", &f, None).await;
    let cursor = page.json["next_cursor"].as_str().unwrap().to_owned();
    let rest = send(
        &w.app,
        "GET",
        &format!("/api/v1/admin/users?limit=2&cursor={cursor}"),
        &f,
        None,
    )
    .await;
    assert_eq!(rest.json["items"].as_array().unwrap().len(), 1);
    let other = send(
        &w.app,
        "GET",
        &format!("/api/v1/admin/users?q=a&cursor={cursor}"),
        &f,
        None,
    )
    .await;
    problem(&other, 400, "invalid_request", &[("query", "cursor")]);
    // A cursor whose key isn't a user's (created_at, id) isn't one this server gave: it is
    // refused, not read as every user.
    let made = crate::app_api::cursor("not-a-key", None, None);
    let made = send(
        &w.app,
        "GET",
        &format!("/api/v1/admin/users?cursor={made}"),
        &f,
        None,
    )
    .await;
    problem(&made, 400, "invalid_request", &[("query", "cursor")]);
    let uri = format!("/api/v1/admin/users/{}", w.alice_id);
    let got = send(&w.app, "GET", &uri, &f, None).await;
    let tag = tag_of(&got);
    assert_eq!(got.json, alice);
    for missing in [
        "/api/v1/admin/users/u-000000000000000000000000",
        "/api/v1/admin/users/x",
    ] {
        let got = send(&w.app, "GET", missing, &f, None).await;
        problem(&got, 404, "not_found", &[]);
        // The refusal names the id asked for.
        let id = missing.rsplit('/').next().unwrap();
        assert_eq!(got.json["detail"], format!("no user {id}"));
    }
    // An id too long to say back isn't named.
    let long = format!("/api/v1/admin/users/{}", "x".repeat(200));
    let got = send(&w.app, "GET", &long, &f, None).await;
    problem(&got, 404, "not_found", &[]);
    assert_eq!(got.json["detail"], "no user of that id");
    problem(
        &send(&w.app, "GET", &format!("{uri}?x=1"), &f, None).await,
        400,
        "invalid_request",
        &[("query", "x")],
    );

    // A PUT's refusals, in order.
    let body = settings(&["lab", "ops"], false);
    problem(
        &send(&w.app, "PUT", &uri, &f, Some(body.clone())).await,
        428,
        "precondition_required",
        &[],
    );
    let none_match = with(&f, &[header("if-none-match", "*")]);
    problem(
        &send(&w.app, "PUT", &uri, &none_match, Some(body.clone())).await,
        412,
        "exists",
        &[],
    );
    problem(
        &send(
            &w.app,
            "PUT",
            "/api/v1/admin/users/u-000000000000000000000000",
            &none_match,
            Some(body.clone()),
        )
        .await,
        404,
        "not_found",
        &[],
    );
    let any = with(&f, &[header("if-match", "*")]);
    let big = json!({"roles": [], "disabled": false, "pad": "a".repeat(5000)});
    problem(
        &send(&w.app, "PUT", &uri, &any, Some(big)).await,
        413,
        "invalid_request",
        &[],
    );
    for (bad, pointer) in [
        (json!({"roles": ["Ops"], "disabled": false}), "/roles/0"),
        (
            json!({"roles": ["ops", "ops"], "disabled": false}),
            "/roles/1",
        ),
        (json!({"roles": "ops", "disabled": false}), "/roles"),
        (json!({"roles": []}), "/disabled"),
        (json!({"roles": [], "disabled": "no"}), "/disabled"),
        (json!({"roles": [], "disabled": false, "x": 1}), "/x"),
        (json!([]), ""),
    ] {
        let a = send(&w.app, "PUT", &uri, &any, Some(bad.clone())).await;
        problem(&a, 400, "invalid_request", &[("body", pointer)]);
    }
    let many: Vec<String> = (0..65).map(|i| format!("r{i}")).collect();
    let a = send(
        &w.app,
        "PUT",
        &uri,
        &any,
        Some(json!({"roles": many, "disabled": false})),
    )
    .await;
    problem(&a, 400, "invalid_request", &[("body", "/roles")]);
    let stale = with(
        &f,
        &[header("if-match", "\"00000000000000000000000000000000\"")],
    );
    problem(
        &send(&w.app, "PUT", &uri, &stale, Some(body.clone())).await,
        412,
        "stale",
        &[],
    );

    // 200: the roles become the email's grants, which alice's next request holds.
    let tagged = with(&f, &[header("if-match", &tag)]);
    let put = send(&w.app, "PUT", &uri, &tagged, Some(body.clone())).await;
    let new_tag = tag_of(&put);
    assert_eq!(put.json["settings"], settings(&["lab", "ops"], false));
    // A PUT that turns no one off stops nothing, and so reached every target.
    assert_eq!(put.json["unreached"], json!([]));
    let me = send(&w.app, "GET", "/api/v1/me", &browser(&w.alice), None).await;
    assert_eq!(me.json["roles"], json!(["lab", "ops"]));
    let grants = w.state.db.run(|s| s.list_grants()).await.unwrap();
    let alices: Vec<&str> = grants
        .iter()
        .filter(|g| g.email == "alice@example.test")
        .map(|g| g.role.as_str())
        .collect();
    assert_eq!(alices, ["lab", "ops"]);
    // The old tag again: one writer won, the other is stale.
    problem(
        &send(&w.app, "PUT", &uri, &tagged, Some(settings(&[], false))).await,
        412,
        "stale",
        &[],
    );
    assert_ne!(tag, new_tag);
    let both = with(&f, &[header("if-match", &new_tag)]);
    let (a, b) = tokio::join!(
        send(&w.app, "PUT", &uri, &both, Some(settings(&["ops"], false))),
        send(&w.app, "PUT", &uri, &both, Some(settings(&["lab"], false))),
    );
    let mut statuses = [a.status.as_u16(), b.status.as_u16()];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 412], "{a:?} {b:?}");

    // An unverified email holds no roles, and gets none.
    let muri = format!("/api/v1/admin/users/{mallory}");
    let m = send(&w.app, "GET", &muri, &f, None).await;
    assert_eq!(m.json["settings"], settings(&[], false));
    let a = send(&w.app, "PUT", &muri, &any, Some(settings(&["ops"], false))).await;
    problem(&a, 400, "invalid_request", &[("body", "/roles")]);
    assert_eq!(
        a.json["errors"][0]["detail"],
        "this user has no verified email, and roles are granted to an email"
    );
    assert_eq!(
        send(&w.app, "PUT", &muri, &any, Some(settings(&[], false)))
            .await
            .status
            .as_u16(),
        200
    );
}

/// Frank can't turn himself off or drop his own last admin role, also through
/// another user with his verified email; nothing changes. Another admin, and a service
/// principal that is one, may.
#[tokio::test]
async fn an_admin_cant_turn_off_themselves_or_drop_their_own_admin_role() {
    let w = world().await;
    let f = browser(&w.frank);
    let any = with(&f, &[header("if-match", "*")]);
    let uri = format!("/api/v1/admin/users/{}", w.frank_id);
    let before = audit_len(&w.state).await;
    for body in [
        settings(&["admin"], true),
        settings(&[], false),
        settings(&["ops"], false),
    ] {
        let a = send(&w.app, "PUT", &uri, &any, Some(body)).await;
        problem(&a, 403, "forbidden", &[]);
        assert_eq!(
            a.json["detail"],
            "you can't turn off your own account or take away your own admin role"
        );
    }
    // Another row with frank's verified email (an identity provider's second subject).
    let twin = w
        .state
        .db
        .run(|s| {
            s.upsert_user(
                &salsa_control::users::Identity {
                    issuer: "https://other.example".into(),
                    subject: "frank-2".into(),
                    email: Some("FRANK@example.test".into()),
                    email_verified: true,
                    name: None,
                },
                salsa_control::store::now(),
            )
        })
        .await
        .unwrap();
    let a = send(
        &w.app,
        "PUT",
        &format!("/api/v1/admin/users/{twin}"),
        &any,
        Some(settings(&["ops"], false)),
    )
    .await;
    problem(&a, 403, "forbidden", &[]);
    // Keeping admin while adding a role is fine.
    let a = send(
        &w.app,
        "PUT",
        &uri,
        &any,
        Some(settings(&["admin", "ops"], false)),
    )
    .await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    assert_eq!(
        audit_len(&w.state).await,
        before + 1,
        "only the allowed change"
    );
    let me = send(&w.app, "GET", "/api/v1/me", &f, None).await;
    assert_eq!(me.json["admin"], true);

    // Another admin may turn frank off; a service principal that is an admin may too.
    let (carol, _) = signed_in(&w.state, "carol", &["admin"]).await;
    let c = with(&browser(&carol), &[header("if-match", "*")]);
    let a = send(
        &w.app,
        "PUT",
        &uri,
        &c,
        Some(settings(&["admin", "ops"], true)),
    )
    .await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let boss = TestAgent::new(&w.state, &w.boss);
    let curi = format!("/api/v1/admin/users/{}", carol_id(&w.state).await);
    let headers = with(
        &dpop(&boss, "PUT", LOGIN_HOST, &curi),
        &[header("if-match", "*")],
    );
    let a = send(&w.app, "PUT", &curi, &headers, Some(settings(&[], true))).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
}

async fn carol_id(state: &AppState) -> String {
    state
        .db
        .run(|s| s.list_users())
        .await
        .unwrap()
        .into_iter()
        .find(|(u, _)| u.email.as_deref() == Some("carol@example.test"))
        .unwrap()
        .0
        .id
}

/// Each role with the emails, principals and targets that hold it (no sandbox
/// target), whether it is an admin role, sorted, and paged.
#[tokio::test]
async fn the_roles_list_names_each_roles_people_agents_and_targets() {
    let w = world().await;
    w.state
        .db
        .run(|s| s.grant("zed@example.test", "ops", 1))
        .await
        .unwrap();
    let f = browser(&w.frank);
    let list = send(&w.app, "GET", "/api/v1/admin/roles", &f, None).await;
    assert_eq!(list.status.as_u16(), 200, "{list:?}");
    assert_eq!(
        list.json,
        json!({"items": [
            {"role": "admin", "admin": true, "kind": "admin",
             "emails": ["frank@example.test"], "email_count": 1,
             "principals": ["boss"], "principal_count": 1, "targets": [], "target_count": 0},
            {"role": "lab", "admin": false, "kind": null, "emails": [], "email_count": 0,
             "principals": [], "principal_count": 0, "targets": ["lab-ssh"], "target_count": 1},
            {"role": "ops", "admin": false, "kind": null,
             "emails": ["alice@example.test", "zed@example.test"], "email_count": 2,
             "principals": ["ci"], "principal_count": 1, "targets": ["dev-ssh"], "target_count": 1},
        ], "next_cursor": null})
    );
    // A role's targets, all of them, a page at a time: the admin's
    // list of targets for the role, its cursor the role's.
    let names = |list: &Value| -> Vec<String> {
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["settings"]["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let ops = send(&w.app, "GET", "/api/v1/admin/targets?role=ops", &f, None).await;
    assert_eq!(ops.status.as_u16(), 200, "{ops:?}");
    assert_eq!(names(&ops.json), ["dev-ssh"]);
    let first = send(
        &w.app,
        "GET",
        "/api/v1/admin/targets?role=lab&limit=1",
        &f,
        None,
    )
    .await;
    assert_eq!(names(&first.json), ["lab-ssh"]);
    assert_eq!(first.json["next_cursor"], Value::Null);
    let all = send(&w.app, "GET", "/api/v1/admin/targets?limit=1", &f, None).await;
    let cursor = all.json["next_cursor"].as_str().unwrap();
    problem(
        &send(
            &w.app,
            "GET",
            &format!("/api/v1/admin/targets?role=lab&cursor={cursor}"),
            &f,
            None,
        )
        .await,
        400,
        "invalid_request",
        &[("query", "cursor")],
    );
    problem(
        &send(&w.app, "GET", "/api/v1/admin/targets?role=Ops", &f, None).await,
        400,
        "invalid_request",
        &[("query", "role")],
    );
    let page = send(&w.app, "GET", "/api/v1/admin/roles?limit=2", &f, None).await;
    assert_eq!(page.json["items"].as_array().unwrap().len(), 2);
    let cursor = page.json["next_cursor"].as_str().unwrap();
    let rest = send(
        &w.app,
        "GET",
        &format!("/api/v1/admin/roles?cursor={cursor}"),
        &f,
        None,
    )
    .await;
    assert_eq!(rest.json["items"][0]["role"], "ops");
    assert_eq!(rest.json["next_cursor"], Value::Null);
    problem(
        &send(&w.app, "GET", "/api/v1/admin/roles?q=o", &f, None).await,
        400,
        "invalid_request",
        &[("query", "q")],
    );
    // A role nothing holds isn't listed.
    w.state
        .db
        .run(|s| s.revoke("zed@example.test", "ops"))
        .await
        .unwrap();
    // Not an admin: 403 for alice and ci.
    problem(
        &send(
            &w.app,
            "GET",
            "/api/v1/admin/roles",
            &browser(&w.alice),
            None,
        )
        .await,
        403,
        "forbidden",
        &[],
    );
    let ci = TestAgent::new(&w.state, &w.ci);
    let a = send(
        &w.app,
        "GET",
        "/api/v1/admin/roles",
        &dpop(&ci, "GET", LOGIN_HOST, "/api/v1/admin/roles"),
        None,
    )
    .await;
    problem(&a, 403, "forbidden", &[]);
}

/// Every change is audited as its caller: `role.granted`, `role.revoked`, `user.disabled` and
/// `user.enabled` by the admin's id (a user's, or a service principal's); and first run's
/// `setup.completed` by the new user's.
#[tokio::test]
async fn every_people_change_is_audited_as_its_caller() {
    let w = world().await;
    let f = with(&browser(&w.frank), &[header("if-match", "*")]);
    let uri = format!("/api/v1/admin/users/{}", w.alice_id);
    let from = audit_len(&w.state).await;
    for body in [
        settings(&["lab", "ops"], false),
        settings(&["lab"], false),
        settings(&["lab"], true),
        settings(&["lab"], false),
    ] {
        let a = send(&w.app, "PUT", &uri, &f, Some(body)).await;
        assert_eq!(a.status.as_u16(), 200, "{a:?}");
    }
    let boss = TestAgent::new(&w.state, &w.boss);
    let headers = with(
        &dpop(&boss, "PUT", LOGIN_HOST, &uri),
        &[header("if-match", "*")],
    );
    let a = send(&w.app, "PUT", &uri, &headers, Some(settings(&[], false))).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let alice = w.alice_id.as_str();
    let email = "alice@example.test";
    let got = audited(&w.state, from).await;
    // The login session's id: `ls-`, and 16 hex digits.
    let ended = got
        .iter()
        .find(|e| e.1 == "login.ended")
        .map(|e| e.2.clone())
        .unwrap_or_default();
    assert!(ended.starts_with("ls-") && ended.len() == 19, "{got:?}");
    let want: Vec<(String, String, String, Value)> = [
        (
            w.frank_id.as_str(),
            "role.granted",
            email,
            json!({"roles": ["lab"]}),
        ),
        (
            w.frank_id.as_str(),
            "role.revoked",
            email,
            json!({"roles": ["ops"]}),
        ),
        (
            w.frank_id.as_str(),
            "user.disabled",
            alice,
            json!({"email": email}),
        ),
        // Her login session ends with it.
        (
            w.frank_id.as_str(),
            "login.ended",
            ended.as_str(),
            json!({"reason": "turned_off", "method": "oidc", "address": null, "owner": alice}),
        ),
        (
            w.frank_id.as_str(),
            "user.enabled",
            alice,
            json!({"email": email}),
        ),
        (
            w.boss.as_str(),
            "role.revoked",
            email,
            json!({"roles": ["lab"]}),
        ),
    ]
    .into_iter()
    .map(|(a, b, c, d)| (a.to_owned(), b.to_owned(), c.to_owned(), d))
    .collect();
    assert_eq!(got, want);

    // First run's, as the new user.
    let (state, _root) = state_with(no_step_up()).await;
    let id = state
        .db
        .run(|s| {
            let admin = salsa_control::first_run::FirstAdmin {
                email: "root@example.test".into(),
                name: "Root".into(),
                handle: [2; 16],
                credential_id: b"c".to_vec(),
                passkey: "{}".into(),
                role: "admin".into(),
            };
            Ok(s.complete_first_run(&admin, &["admin".to_owned()], 5)?
                .unwrap())
        })
        .await
        .unwrap();
    let entries = audited(&state, 0).await;
    assert_eq!(
        entries.last().unwrap(),
        &(
            id.clone(),
            "setup.completed".to_owned(),
            id.clone(),
            json!({"email": "root@example.test", "role": "admin"})
        )
    );
    assert!(entries.iter().all(|e| e.0 == id));
}

/// Turning alice off ends her hub before the answer (its connection gets `Closed`
/// `revoked`, and `session.closed` says `revoked`), and her hosted client's and connector token's
/// agent sessions, and stops the agent runs Salsa started for her (Agents in the app); frank's hub,
/// another user's client and frank's run go on.
#[tokio::test]
async fn turning_a_user_off_ends_their_sessions_and_their_agents() {
    ends_her_sessions_and_her_agents(false).await;
}

/// Admin roles: removing alice ends what she has open as turning her off does.
#[tokio::test]
async fn removing_a_user_ends_their_sessions_and_their_agents() {
    ends_her_sessions_and_her_agents(true).await;
}

/// Alice turned off, or removed (`remove`): what of hers ends before the answer, and what of
/// frank's goes on.
async fn ends_her_sessions_and_her_agents(remove: bool) {
    use crate::hub::ConnEvent;
    use crate::hub::testing::{Conn, owned_vnc_desktop};
    use salsa_proto::control::CloseReason;
    let w = world().await;
    let (mut her_conn, link) = Conn::new();
    let hers = owned_vnc_desktop(
        w.state.audit.clone(),
        link,
        &w.alice_id,
        w.state.sessions.clone(),
    )
    .await;
    let (mut his_conn, link) = Conn::new();
    let his = owned_vnc_desktop(
        w.state.audit.clone(),
        link,
        &w.frank_id,
        w.state.sessions.clone(),
    )
    .await;
    let her_client = format!("mc-0000000000000000000000a1/for:{}", w.alice_id);
    let her_connector = format!("ct-0000000000000000000000a2/for:{}", w.alice_id);
    let his_client = format!("mc-0000000000000000000000a1/for:{}", w.frank_id);
    for agent in [&her_client, &her_connector, &his_client] {
        w.state.agents.insert_for_test(agent, "dev-ssh");
    }
    let run_spec = || crate::runs::Spec {
        task: "Print salsa".into(),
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
    };
    let her_run = w.state.runs.keep_for_test(&w.alice_id, run_spec());
    let his_run = w.state.runs.keep_for_test(&w.frank_id, run_spec());
    her_conn.take();
    his_conn.take();

    let f = with(&browser(&w.frank), &[header("if-match", "*")]);
    let uri = format!("/api/v1/admin/users/{}", w.alice_id);
    if remove {
        let a = send(&w.app, "DELETE", &uri, &f, None).await;
        assert_eq!(a.status.as_u16(), 200, "{a:?}");
    } else {
        let a = send(&w.app, "PUT", &uri, &f, Some(settings(&["ops"], true))).await;
        assert_eq!(a.status.as_u16(), 200, "{a:?}");
        assert!(a.json["disabled_at"].is_string());
    }
    match her_conn.next().await {
        ConnEvent::Closed(c) => assert_eq!(c.reason, CloseReason::Revoked),
        other => panic!("expected Closed, got {other:?}"),
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while !hers.hub.is_closed() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "her session didn't end"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    w.state.audit.written().await;
    let reasons: Vec<String> = w
        .state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "session.closed")
        .map(|e| e.detail["reason"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(reasons, ["revoked"]);
    // Her agents' sessions were taken, to stop with their jobs (kills_tests has those), before
    // the answer.
    assert_eq!(w.state.agents.count(&her_client), 0);
    assert_eq!(w.state.agents.count(&her_connector), 0);
    // Her run was asked to stop, before the answer.
    assert_eq!(her_run.stop_asked_by().as_deref(), Some("an admin"));
    // frank's goes on, and so do his client's and his run.
    assert_eq!(his_run.stop_asked_by(), None);
    crate::hub::testing::settle(&his.hub).await;
    assert!(!his.hub.is_closed());
    assert!(
        his_conn
            .take()
            .iter()
            .all(|e| !matches!(e, ConnEvent::Closed(_)))
    );
    assert_eq!(w.state.agents.count(&his_client), 1);
    assert_eq!(
        crate::hub::owned_by(&w.state.sessions, &w.frank_id).len(),
        1
    );
    assert!(crate::hub::owned_by(&w.state.sessions, &w.alice_id).is_empty());
    if remove {
        return;
    }
    // Turning her on again ends nothing more.
    let a = send(&w.app, "PUT", &uri, &f, Some(settings(&["ops"], false))).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    assert!(!his.hub.is_closed());
}

/// Admin roles: `admin_user_delete` takes `If-Match` (428 without, 412 for an old tag), is 404
/// for no such user, and 204 removes the account: the user is gone from the list and the roles,
/// their sign-in is no one's, and the audit log says who removed them and what went. An admin
/// can't remove themselves, or their own second account while it holds their admin role.
#[tokio::test]
async fn an_admin_removes_a_user_with_their_roles_and_sign_in() {
    let w = world().await;
    let f = browser(&w.frank);
    let any = with(&f, &[header("if-match", "*")]);
    let uri = format!("/api/v1/admin/users/{}", w.alice_id);
    let from = audit_len(&w.state).await;

    // The precondition, the path and the query.
    problem(
        &send(&w.app, "DELETE", &uri, &f, None).await,
        428,
        "precondition_required",
        &[],
    );
    let stale = with(
        &f,
        &[header("if-match", "00000000000000000000000000000000")],
    );
    problem(
        &send(&w.app, "DELETE", &uri, &stale, None).await,
        412,
        "stale",
        &[],
    );
    for missing in ["u-000000000000000000000000", "alice"] {
        let a = send(
            &w.app,
            "DELETE",
            &format!("/api/v1/admin/users/{missing}"),
            &any,
            None,
        )
        .await;
        problem(&a, 404, "not_found", &[]);
    }
    problem(
        &send(&w.app, "DELETE", &format!("{uri}?force=1"), &any, None).await,
        400,
        "invalid_request",
        &[("query", "force")],
    );
    // Not an admin's: 403 for alice herself and for ci.
    problem(
        &send(
            &w.app,
            "DELETE",
            &uri,
            &with(&browser(&w.alice), &[header("if-match", "*")]),
            None,
        )
        .await,
        403,
        "forbidden",
        &[],
    );
    assert_eq!(audit_len(&w.state).await, from, "nothing written yet");

    // The self rule: not frank's own account, nor his second one, which holds his admin role.
    let twin = w
        .state
        .db
        .run(|s| {
            s.upsert_user(
                &salsa_control::users::Identity {
                    issuer: "https://other.example".into(),
                    subject: "frank-2".into(),
                    email: Some("FRANK@example.test".into()),
                    email_verified: true,
                    name: None,
                },
                salsa_control::store::now(),
            )
        })
        .await
        .unwrap();
    for id in [&w.frank_id, &twin] {
        let a = send(
            &w.app,
            "DELETE",
            &format!("/api/v1/admin/users/{id}"),
            &any,
            None,
        )
        .await;
        problem(&a, 403, "forbidden", &[]);
        assert_eq!(
            a.json["detail"],
            "you can't remove your own account, or one with your email while it holds your \
             admin role"
        );
    }

    // Removed, with the tag that was read.
    let read = send(&w.app, "GET", &uri, &f, None).await;
    let tagged = with(&f, &[header("if-match", &tag_of(&read))]);
    let a = send(&w.app, "DELETE", &uri, &tagged, None).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    problem(
        &send(&w.app, "GET", &uri, &f, None).await,
        404,
        "not_found",
        &[],
    );
    problem(
        &send(&w.app, "DELETE", &uri, &any, None).await,
        404,
        "not_found",
        &[],
    );
    let list = send(&w.app, "GET", "/api/v1/admin/users", &f, None).await;
    let emails: Vec<&str> = list.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|u| u["email"].as_str())
        .collect();
    assert!(!emails.contains(&"alice@example.test"), "{emails:?}");
    let roles = send(&w.app, "GET", "/api/v1/admin/roles", &f, None).await;
    let ops = roles.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["role"] == "ops")
        .unwrap();
    assert_eq!(ops["emails"], json!([]));
    // Her sign-in is no one's.
    let me = send(&w.app, "GET", "/api/v1/me", &browser(&w.alice), None).await;
    problem(&me, 401, "unauthenticated", &[]);
    // Audited as frank: her roles, the removal, her sign-in's end.
    let got = audited(&w.state, from).await;
    let said: Vec<(&str, &str, &str)> = got
        .iter()
        .map(|e| (e.0.as_str(), e.1.as_str(), e.2.as_str()))
        .collect();
    let frank = w.frank_id.as_str();
    assert_eq!(
        said[..2],
        [
            (frank, "role.revoked", "alice@example.test"),
            (frank, "user.removed", w.alice_id.as_str()),
        ]
    );
    assert_eq!(
        got[1].3,
        json!({"email": "alice@example.test", "passkeys": 0, "apps": 0, "tokens": 0})
    );
    assert_eq!((said[2].0, said[2].1), (frank, "login.ended"));
    assert_eq!(got[2].3["reason"], "removed");
    assert_eq!(got.len(), 3);

    // A service principal that is an admin removes one too, and has no self rule to break.
    let boss = TestAgent::new(&w.state, &w.boss);
    let turi = format!("/api/v1/admin/users/{twin}");
    let headers = with(
        &dpop(&boss, "DELETE", LOGIN_HOST, &turi),
        &[header("if-match", "*")],
    );
    let a = send(&w.app, "DELETE", &turi, &headers, None).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    // The twin held frank's email's roles, and they went with it: frank is no admin now.
    let me = send(&w.app, "GET", "/api/v1/me", &f, None).await;
    assert_eq!(me.json["admin"], false, "{me:?}");
}

/// Admin roles: a sysadmin (`[admin] sysadmin_roles`) has the admin API, and nothing an auditor
/// reads; an auditor reads, and has none of the admin API; an admin has both. A sysadmin's change
/// gives or takes away no role that makes a kind of admin, by any of the operations that give
/// roles: a user's settings, a removal, a grant to an email, an invitation, a service principal.
#[tokio::test]
async fn a_sysadmin_changes_settings_and_no_admins_and_reads_nothing_an_auditor_reads() {
    let w = world_with(Config {
        sysadmin_roles: vec!["sysops".into()],
        approver_roles: vec!["approve".into()],
        ..no_step_up()
    })
    .await;
    let (sam, sam_id) = signed_in(&w.state, "sam", &["sysops"]).await;
    let (ann, ann_id) = signed_in(&w.state, "ann", &["auditor"]).await;
    // Approver role: an approver's role is a kind of admin's, reserved as the others are.
    signed_in(&w.state, "pat", &["approve"]).await;
    let s = browser(&sam);
    let any = with(&s, &[header("if-match", "*")]);

    // Who is what.
    for (who, admin, sysadmin, auditor) in [
        (&w.frank, true, false, true),
        (&sam, true, true, false),
        (&ann, false, false, true),
        (&w.alice, false, false, false),
    ] {
        let me = send(&w.app, "GET", "/api/v1/me", &browser(who), None).await;
        assert_eq!(
            (&me.json["admin"], &me.json["sysadmin"], &me.json["auditor"]),
            (&json!(admin), &json!(sysadmin), &json!(auditor)),
            "{me:?}"
        );
    }

    // What an auditor reads isn't a sysadmin's, and the admin API isn't an auditor's.
    for uri in ["/api/v1/audit", "/api/v1/live-sessions"] {
        problem(
            &send(&w.app, "GET", uri, &s, None).await,
            403,
            "forbidden",
            &[],
        );
        let a = send(&w.app, "GET", uri, &browser(&ann), None).await;
        assert_eq!(a.status.as_u16(), 200, "{uri}: {a:?}");
    }
    for principal in [&sam_id, &ann_id] {
        let admin = crate::admin_api::is_admin(
            &w.state,
            &salsa_control::Principal::User(principal.clone()),
        )
        .await
        .unwrap();
        assert!(!admin, "only an admin watches another's session");
    }
    let plays = |id: &str| {
        let (state, id) = (w.state.clone(), id.to_owned());
        async move {
            crate::recording::plays(&state, &salsa_control::Principal::User(id))
                .await
                .unwrap()
        }
    };
    assert!(matches!(
        plays(&sam_id).await,
        crate::recording::Plays::User(_)
    ));
    assert!(matches!(
        plays(&ann_id).await,
        crate::recording::Plays::Every
    ));
    for uri in ["/api/v1/admin/users", "/api/v1/admin/settings"] {
        problem(
            &send(&w.app, "GET", uri, &browser(&ann), None).await,
            403,
            "forbidden",
            &[],
        );
    }

    // The admin API is a sysadmin's: the lists, and the roles' kinds.
    let roles = send(&w.app, "GET", "/api/v1/admin/roles", &s, None).await;
    let kinds: Vec<(&str, &Value)> = roles.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["role"].as_str().unwrap(), &r["kind"]))
        .collect();
    assert_eq!(
        kinds,
        [
            ("admin", &json!("admin")),
            ("approve", &json!("approver")),
            ("auditor", &json!("auditor")),
            ("lab", &Value::Null),
            ("ops", &Value::Null),
            ("sysops", &json!("sysadmin")),
        ]
    );
    let settings_view = send(&w.app, "GET", "/api/v1/admin/settings", &s, None).await;
    assert_eq!(settings_view.status.as_u16(), 200, "{settings_view:?}");
    assert!(
        settings_view.json.to_string().contains(r#""sysops""#)
            && settings_view.json.to_string().contains(r#""approve""#),
        "the settings show [admin] sysadmin_roles and approver_roles: {settings_view:?}"
    );

    // A person's roles: any that makes no kind of admin.
    let alice = format!("/api/v1/admin/users/{}", w.alice_id);
    let a = send(
        &w.app,
        "PUT",
        &alice,
        &any,
        Some(settings(&["lab", "ops"], false)),
    )
    .await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let from = audit_len(&w.state).await;
    let refused = |a: &Answer, role: &str, makes: &str| {
        problem(a, 403, "forbidden", &[]);
        assert_eq!(
            a.json["detail"],
            format!(
                "only an admin gives or takes away the role {role}, which makes {makes}: you \
                 are a sysadmin"
            )
        );
    };
    for (role, makes) in [
        ("admin", "an admin"),
        ("sysops", "a sysadmin"),
        ("auditor", "an auditor"),
        ("approve", "an approver"),
    ] {
        // Given to a person, to an email, by an invitation, and to a service principal.
        let a = send(
            &w.app,
            "PUT",
            &alice,
            &any,
            Some(settings(&["lab", role], false)),
        )
        .await;
        refused(&a, role, makes);
        let grant = json!({"email": "new@example.test", "roles": ["lab", role]});
        let a = send(&w.app, "POST", "/api/v1/admin/grants", &s, Some(grant)).await;
        refused(&a, role, makes);
        let invite = json!({"email": "new@example.test", "name": "New", "roles": [role]});
        let a = send(
            &w.app,
            "POST",
            "/api/v1/admin/invitations",
            &s,
            Some(invite),
        )
        .await;
        refused(&a, role, makes);
        let ci = send(&w.app, "GET", "/api/v1/admin/principals/ci", &s, None).await;
        let body = json!({"jwk": ci.json["settings"]["jwk"], "roles": ["ops", role]});
        let a = send(
            &w.app,
            "PUT",
            "/api/v1/admin/principals/ci",
            &any,
            Some(body),
        )
        .await;
        refused(&a, role, makes);
    }
    // Taken away: from an admin, by an edit or a removal; from a service principal, by an edit
    // or a removal; and an auditor's.
    let frank = format!("/api/v1/admin/users/{}", w.frank_id);
    let a = send(&w.app, "PUT", &frank, &any, Some(settings(&[], false))).await;
    refused(&a, "admin", "an admin");
    refused(
        &send(&w.app, "DELETE", &frank, &any, None).await,
        "admin",
        "an admin",
    );
    let ann_uri = format!("/api/v1/admin/users/{ann_id}");
    let a = send(&w.app, "DELETE", &ann_uri, &any, None).await;
    refused(&a, "auditor", "an auditor");
    let boss = send(&w.app, "GET", "/api/v1/admin/principals/boss", &s, None).await;
    let body = json!({"jwk": boss.json["settings"]["jwk"], "roles": ["ops"]});
    let a = send(
        &w.app,
        "PUT",
        "/api/v1/admin/principals/boss",
        &any,
        Some(body),
    )
    .await;
    refused(&a, "admin", "an admin");
    let a = send(
        &w.app,
        "DELETE",
        "/api/v1/admin/principals/boss",
        &any,
        None,
    )
    .await;
    refused(&a, "admin", "an admin");
    // Nor is a person who holds one theirs to turn off, or on again: off, the role makes nothing.
    for (uri, role, makes) in [
        (&frank, "admin", "an admin"),
        (&ann_uri, "auditor", "an auditor"),
    ] {
        let a = send(&w.app, "PUT", uri, &any, Some(settings(&[role], true))).await;
        problem(&a, 403, "forbidden", &[]);
        assert_eq!(
            a.json["detail"],
            format!(
                "only an admin turns off or on a person who holds the role {role}, which \
                 makes {makes}: you are a sysadmin"
            )
        );
    }
    // Nor their own: a sysadmin can't drop, or remove, themselves.
    let own = format!("/api/v1/admin/users/{sam_id}");
    let a = send(&w.app, "PUT", &own, &any, Some(settings(&[], false))).await;
    refused(&a, "sysops", "a sysadmin");
    refused(
        &send(&w.app, "DELETE", &own, &any, None).await,
        "sysops",
        "a sysadmin",
    );
    assert_eq!(
        audit_len(&w.state).await,
        from,
        "a refused change writes nothing"
    );

    // What makes no kind of admin is theirs to give and take away, each way.
    let grant = json!({"email": "new@example.test", "roles": ["lab"]});
    let a = send(&w.app, "POST", "/api/v1/admin/grants", &s, Some(grant)).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let ci = send(&w.app, "GET", "/api/v1/admin/principals/ci", &s, None).await;
    let body = json!({"jwk": ci.json["settings"]["jwk"], "roles": ["lab", "ops"]});
    let a = send(
        &w.app,
        "PUT",
        "/api/v1/admin/principals/ci",
        &any,
        Some(body),
    )
    .await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let a = send(&w.app, "DELETE", "/api/v1/admin/principals/ci", &any, None).await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
    let a = send(&w.app, "DELETE", &alice, &any, None).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");

    // An admin gives each kind, and a service principal that is a sysadmin is held as sam is.
    let f = with(&browser(&w.frank), &[header("if-match", "*")]);
    // An auditor an admin turned off isn't a sysadmin's to turn on; anyone else is theirs to turn
    // off and on.
    let off = settings(&["auditor"], true);
    let a = send(&w.app, "PUT", &ann_uri, &f, Some(off)).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let on = settings(&["auditor"], false);
    let a = send(&w.app, "PUT", &ann_uri, &any, Some(on.clone())).await;
    problem(&a, 403, "forbidden", &[]);
    let a = send(&w.app, "PUT", &ann_uri, &f, Some(on)).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let (_, zed_id) = signed_in(&w.state, "zed", &["lab"]).await;
    let zed = format!("/api/v1/admin/users/{zed_id}");
    for disabled in [true, false] {
        let a = send(
            &w.app,
            "PUT",
            &zed,
            &any,
            Some(settings(&["lab"], disabled)),
        )
        .await;
        assert_eq!(a.status.as_u16(), 200, "{a:?}");
    }
    let both = settings(&["auditor", "sysops"], false);
    let a = send(&w.app, "PUT", &ann_uri, &f, Some(both)).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let robot = w
        .state
        .db
        .run(|s| {
            let jwk = salsa_control::oauth::client::ClientKey::from_pkcs8(
                &salsa_control::oauth::client::ClientKey::generate_pkcs8(),
            )
            .unwrap()
            .jwk()
            .clone();
            Ok(s.add_principal("robot", &jwk, &["sysops".to_owned()], 1)?)
        })
        .await
        .unwrap();
    let robot = TestAgent::new(&w.state, &robot);
    let me = send(
        &w.app,
        "GET",
        "/api/v1/me",
        &dpop(&robot, "GET", LOGIN_HOST, "/api/v1/me"),
        None,
    )
    .await;
    assert_eq!(
        (&me.json["admin"], &me.json["sysadmin"], &me.json["auditor"]),
        (&json!(true), &json!(true), &json!(false)),
        "{me:?}"
    );
    let headers = with(
        &dpop(&robot, "DELETE", LOGIN_HOST, &frank),
        &[header("if-match", "*")],
    );
    refused(
        &send(&w.app, "DELETE", &frank, &headers, None).await,
        "admin",
        "an admin",
    );
}
