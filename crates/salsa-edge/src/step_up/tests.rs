//! The step-up through the router: an admin's risky change refused without a recent
//! passkey, the step-up's ceremony, and who it doesn't apply to.

use axum::Router;
use salsa_control::passkey::soft::SoftPasskey;
use salsa_control::sessions::Method;
use serde_json::{Value, json};

use crate::AppState;
use crate::app_api::tests::{
    Answer, LOGIN_HOST, PUBLIC, SO, call, dpop, h, problem, signed_in, with,
};
use crate::config::Config;
use crate::first_run::tests::state_with;
use crate::oauth::testing::TestAgent;

use super::STEP_UP_S;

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

/// A session of `user` by `method`, made `age` seconds ago: its cookie header.
async fn session(state: &AppState, user: &str, method: Method, age: i64) -> (&'static str, String) {
    let user = user.to_owned();
    let token = state
        .db
        .run(move |s| {
            let now = salsa_control::store::now();
            Ok(s.create_session(&user, method, 3600, now - age)?
                .expose()
                .to_owned())
        })
        .await
        .unwrap();
    ("cookie", format!("__Host-salsa_session={token}"))
}

/// The risky change the test makes: the policy, without `If-Match`. Past the step-up it is 428.
async fn put_policy(app: &Router, headers: &[(&'static str, String)]) -> Answer {
    send(
        app,
        "PUT",
        "/api/v1/admin/policy",
        headers,
        Some(json!({"text": ""})),
    )
    .await
}

/// Steps the caller up with `soft`: 204, or the finish's status.
async fn step_up(app: &Router, headers: &[(&'static str, String)], soft: &mut SoftPasskey) -> u16 {
    let a = send(app, "POST", "/auth/step-up/start", headers, None).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let ids = a.json["publicKey"]["allowCredentials"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(ids, 1, "{a:?}");
    let credential = soft.sign_in(&a.json["publicKey"]);
    let body = json!({"ceremony": a.json["ceremony"], "credential": credential});
    send(app, "POST", "/auth/step-up/finish", headers, Some(body))
        .await
        .status
        .as_u16()
}

#[tokio::test]
async fn an_admins_risky_change_needs_a_recent_passkey() {
    let (state, _root) = state_with(Config::login_without_file()).await;
    assert!(state.config.targets.step_up, "on by default");
    let (carol, carol_id) = signed_in(&state, "carol", &["admin"]).await;
    let app = crate::http::router(state.clone());
    let headers = browser(&carol);

    // An identity provider's sign-in, however new, doesn't count; reads and kills don't step up.
    let a = put_policy(&app, &headers).await;
    problem(&a, 403, "step_up_required", &[]);
    assert!(
        a.json["detail"].as_str().unwrap().contains("passkey"),
        "{a:?}"
    );
    // Each of the nine, before anything of it is read. An invitation gives its account roles, as a
    // grant does, and a removal takes a person's away.
    for (method, path) in [
        ("PUT", "/api/v1/admin/secrets/s1"),
        ("DELETE", "/api/v1/admin/secrets/s1"),
        (
            "PUT",
            format!("/api/v1/admin/users/{carol_id}").leak() as &str,
        ),
        (
            "DELETE",
            format!("/api/v1/admin/users/{carol_id}").leak() as &str,
        ),
        ("POST", "/api/v1/admin/grants"),
        ("POST", "/api/v1/admin/invitations"),
        ("PUT", "/api/v1/admin/principals/ci"),
        ("DELETE", "/api/v1/admin/principals/ci"),
    ] {
        let a = send(&app, method, path, &headers, Some(json!({}))).await;
        problem(&a, 403, "step_up_required", &[]);
    }
    let a = send(&app, "GET", "/api/v1/admin/policy", &headers, None).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let a = send(&app, "GET", "/api/v1/admin/kills", &headers, None).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");

    // No passkey: the step-up can't start, and says what to do.
    let a = send(&app, "POST", "/auth/step-up/start", &headers, None).await;
    assert_eq!(a.status.as_u16(), 403, "{a:?}");
    assert_eq!(a.json["error"]["message"], super::NO_PASSKEY, "{a:?}");

    // With a passkey, the step-up passes the change on (to its precondition, here).
    let reg = send(
        &app,
        "POST",
        "/api/v1/me/passkeys/registrations",
        &headers,
        None,
    )
    .await;
    let (mut soft, credential) = SoftPasskey::register(&reg.json["publicKey"], PUBLIC);
    let a = send(
        &app,
        "POST",
        "/api/v1/me/passkeys",
        &headers,
        Some(json!({"ceremony": reg.json["ceremony"], "credential": credential})),
    )
    .await;
    assert_eq!(a.status.as_u16(), 201, "{a:?}");
    assert_eq!(step_up(&app, &headers, &mut soft).await, 204);
    let a = put_policy(&app, &headers).await;
    problem(&a, 428, "precondition_required", &[]);

    // It is this session's: another of carol's still needs one.
    let other = session(&state, &carol_id, Method::Oidc, 0).await;
    problem(
        &put_policy(&app, &browser(&other)).await,
        403,
        "step_up_required",
        &[],
    );
    // A finish with a ceremony that isn't live, or another person's, is 403.
    let (dave, _) = signed_in(&state, "dave", &["admin"]).await;
    let a = send(&app, "POST", "/auth/step-up/start", &headers, None).await;
    let credential = soft.sign_in(&a.json["publicKey"]);
    let body = json!({"ceremony": a.json["ceremony"], "credential": credential});
    let b = send(
        &app,
        "POST",
        "/auth/step-up/finish",
        &browser(&dave),
        Some(body.clone()),
    )
    .await;
    assert_eq!(b.status.as_u16(), 403, "carol's ceremony: {b:?}");
    // Another person's try leaves it to its own person, whose other session it steps up.
    let b = send(
        &app,
        "POST",
        "/auth/step-up/finish",
        &browser(&other),
        Some(body.clone()),
    )
    .await;
    assert_eq!(b.status.as_u16(), 204, "{b:?}");
    problem(
        &put_policy(&app, &browser(&other)).await,
        428,
        "precondition_required",
        &[],
    );
    let b = send(
        &app,
        "POST",
        "/auth/step-up/finish",
        &browser(&other),
        Some(body),
    )
    .await;
    assert_eq!(b.status.as_u16(), 403, "used: {b:?}");
    // No session: 401.
    let b = send(
        &app,
        "POST",
        "/auth/step-up/start",
        &h(&[("host", LOGIN_HOST), SO]),
        None,
    )
    .await;
    assert_eq!(b.status.as_u16(), 401, "{b:?}");

    // A passkey sign-in counts within the window, and not after it.
    let fresh = session(&state, &carol_id, Method::Passkey, 0).await;
    problem(
        &put_policy(&app, &browser(&fresh)).await,
        428,
        "precondition_required",
        &[],
    );
    let old = session(&state, &carol_id, Method::Passkey, STEP_UP_S + 5).await;
    problem(
        &put_policy(&app, &browser(&old)).await,
        403,
        "step_up_required",
        &[],
    );

    // A service principal is never asked (it has no person to ask).
    let boss = state
        .db
        .run(|s| {
            let key = salsa_control::oauth::client::ClientKey::from_pkcs8(
                &salsa_control::oauth::client::ClientKey::generate_pkcs8(),
            )
            .unwrap();
            Ok(s.add_principal("boss", key.jwk(), &["admin".to_owned()], 1)?)
        })
        .await
        .unwrap();
    let agent = TestAgent::new(&state, &boss);
    let a = call(
        &app,
        "PUT",
        "/api/v1/admin/policy",
        &dpop(&agent, "PUT", LOGIN_HOST, "/api/v1/admin/policy"),
        Some(json!({"text": ""}).to_string()),
    )
    .await;
    problem(&a, 428, "precondition_required", &[]);
}

/// `[admin] step_up = false` asks no one.
#[tokio::test]
async fn step_up_false_asks_no_one() {
    let config = Config::parse_mode(
        "[admin]\nstep_up = false\n",
        std::path::Path::new("/"),
        crate::config::Mode::Login,
    )
    .unwrap();
    assert_eq!(config.admin_roles, ["admin"]);
    let (state, _root) = state_with(config).await;
    let (carol, _) = signed_in(&state, "carol", &["admin"]).await;
    let app = crate::http::router(state);
    problem(
        &put_policy(&app, &browser(&carol)).await,
        428,
        "precondition_required",
        &[],
    );
}

// ---------------------------------------------------------------------------------------------
// Step-up for recordings and live monitoring: seeing someone else's screen.

use super::{SEEN_S, Seen};
use crate::hub::{Cmd, Hub};

/// Login mode with targets (`login_state`: ops use dev-ssh), `[admin] roles = ["admin"]` and
/// step-up on, as login mode's parse gives it.
async fn stepping_up() -> (AppState, tempfile::TempDir, String) {
    let (mut state, root, sp) = crate::app_api::tests::login_state().await;
    let mut config = (*state.config).clone();
    config.targets.admin_roles = vec!["admin".into()];
    config.targets.step_up = true;
    state.config = std::sync::Arc::new(config);
    (state, root, sp)
}

/// A cookie header's session token.
fn token<'a>(cookie: &'a (&'static str, String)) -> &'a str {
    cookie.1.split_once('=').unwrap().1
}

fn rec_id(n: u32) -> String {
    format!("s-{n:024x}")
}

/// A complete recording of `id`, of `kind`, owned by `principal`.
async fn rec(state: &AppState, id: &str, principal: &str, kind: &str) {
    let first = if kind == "desktop" {
        (
            1000,
            salsa_rec::kind::EVENT,
            br#"{"event":"opened"}"#.to_vec(),
        )
    } else {
        (1000, salsa_rec::kind::OUTPUT, b"OUTPUT\r\n".to_vec())
    };
    let at = "2026-12-12T10:00:00Z";
    crate::http::tests::recording_of(state, id, principal, at, kind, "dev-ssh", &[first]).await;
}

/// A GET's status and, for a problem, its code.
async fn got(app: &Router, uri: &str, headers: &[(&'static str, String)]) -> (u16, String) {
    let a = send(app, "GET", uri, headers, None).await;
    let code = a.json["code"].as_str().unwrap_or_default().to_owned();
    (a.status.as_u16(), code)
}

fn refused() -> (u16, String) {
    (403, "step_up_required".to_owned())
}

#[tokio::test]
async fn playing_someone_elses_recording_needs_a_recent_passkey() {
    let (state, _root, _) = stepping_up().await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (carol, carol_id) = signed_in(&state, "carol", &["admin"]).await;
    let (quinn, _) = signed_in(&state, "quinn", &["auditor"]).await;
    let (theirs, desk, own, run) = (rec_id(0xa1), rec_id(0xa2), rec_id(0xc1), rec_id(0xc2));
    rec(&state, &theirs, &alice_id, "terminal").await;
    rec(&state, &desk, &alice_id, "desktop").await;
    rec(&state, &own, &carol_id, "terminal").await;
    // Her agent run's is her own.
    let runs = format!("ru-0123456789abcdef/for:{carol_id}");
    rec(&state, &run, &runs, "agent").await;
    let app = crate::http::router(state.clone());
    let login = state.login.as_ref().unwrap();
    let content = |id: &str| {
        let sha = "0".repeat(64);
        [
            format!("/api/v1/recordings/{id}/cast"),
            format!("/api/v1/recordings/{id}/records"),
            format!("/api/v1/recordings/{id}/lines?first=0&count=1"),
            format!("/api/v1/recordings/{id}/video"),
            format!("/api/v1/recordings/{id}/checkpoint?at_ms=0"),
            format!("/api/v1/recordings/{id}/trajectory"),
            format!("/api/v1/recordings/{id}/image?sha256={sha}"),
        ]
    };
    let cast = |id: &str| format!("/api/v1/recordings/{id}/cast");

    // An admin signed in through the identity provider: each operation that sends someone
    // else's recording's content is refused, a terminal's and a desktop's, and says why.
    for id in [&theirs, &desk] {
        for uri in content(id) {
            assert_eq!(got(&app, &uri, &browser(&carol)).await, refused(), "{uri}");
        }
    }
    let a = send(&app, "GET", &cast(&theirs), &browser(&carol), None).await;
    problem(&a, 403, "step_up_required", &[]);
    assert!(
        a.json["detail"]
            .as_str()
            .unwrap()
            .contains("playing someone else's recording needs your passkey"),
        "{a:?}"
    );
    // So is an auditor. The list and a recording's verification send no content: never.
    assert_eq!(got(&app, &cast(&theirs), &browser(&quinn)).await, refused());
    for uri in [
        "/api/v1/recordings".to_owned(),
        format!("/api/v1/recordings/{theirs}"),
    ] {
        assert_eq!(got(&app, &uri, &browser(&carol)).await.0, 200, "{uri}");
    }
    // Her own, and her agent run's, play; alice's plays for alice.
    for id in [&own, &run] {
        assert_eq!(got(&app, &cast(id), &browser(&carol)).await.0, 200, "{id}");
    }
    assert_eq!(got(&app, &cast(&theirs), &browser(&alice)).await.0, 200);

    // With a passkey used just now it plays, and is open to that sign-in for SEEN_S: it plays on
    // when the passkey is no longer recent.
    let fresh = session(&state, &carol_id, Method::Passkey, 0).await;
    assert_eq!(got(&app, &cast(&theirs), &browser(&fresh)).await.0, 200);
    let now = salsa_control::store::now();
    let seen = Seen::Recording(&theirs);
    assert!(login.step_ups.opened(token(&fresh), seen, now + SEEN_S - 5));
    assert!(!login.step_ups.opened(token(&fresh), seen, now + SEEN_S + 5));
    // It is that recording's alone, and that sign-in's alone.
    assert!(
        !login
            .step_ups
            .opened(token(&fresh), Seen::Recording(&desk), now)
    );
    assert!(
        !login
            .step_ups
            .opened(token(&fresh), Seen::Session(&theirs), now)
    );
    assert!(!login.step_ups.opened(token(&carol), seen, now));
    // What her sign-in opened a while ago plays without a recent passkey; what it opened longer
    // ago than SEEN_S doesn't.
    login.step_ups.open(token(&carol), seen, now - SEEN_S + 60);
    login
        .step_ups
        .open(token(&carol), Seen::Recording(&desk), now - SEEN_S - 60);
    assert_eq!(got(&app, &cast(&theirs), &browser(&carol)).await.0, 200);
    let records = format!("/api/v1/recordings/{desk}/records");
    assert_eq!(got(&app, &records, &browser(&carol)).await, refused());
    // A passkey sign-in older than the window doesn't count.
    let old = session(&state, &carol_id, Method::Passkey, STEP_UP_S + 5).await;
    assert_eq!(got(&app, &cast(&theirs), &browser(&old)).await, refused());
    // A session the sign-in watches has shown it that session's recording (the same id): the
    // lines its terminal skipped are read from it, unasked. No other recording.
    login
        .step_ups
        .open(token(&old), Seen::Session(&theirs), now - 60);
    assert_eq!(got(&app, &cast(&theirs), &browser(&old)).await.0, 200);
    assert_eq!(got(&app, &records, &browser(&old)).await, refused());

    // A service principal that reads every recording is never asked.
    let boss = state
        .db
        .run(|s| {
            let key = salsa_control::oauth::client::ClientKey::from_pkcs8(
                &salsa_control::oauth::client::ClientKey::generate_pkcs8(),
            )
            .unwrap();
            Ok(s.add_principal("boss", key.jwk(), &["admin".to_owned()], 1)?)
        })
        .await
        .unwrap();
    let agent = TestAgent::new(&state, &boss);
    let uri = cast(&theirs);
    let headers = dpop(&agent, "GET", LOGIN_HOST, &uri);
    assert_eq!(got(&app, &uri, &headers).await.0, 200);
}

#[tokio::test]
async fn watching_someone_elses_session_needs_a_recent_passkey() {
    const A: &str = "s-00000000000000000000000a";
    const C: &str = "s-00000000000000000000000c";
    let (state, _root, _) = stepping_up().await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (erin, _) = signed_in(&state, "erin", &["ops"]).await;
    let (carol, carol_id) = signed_in(&state, "carol", &["admin"]).await;
    let _a = Hub::register_live(&state.sessions, A, &alice_id, "dev-ssh", 1_000, vec![]);
    let _c = Hub::register_live(&state.sessions, C, &carol_id, "dev-ssh", 1_000, vec![]);
    let (agent, _played) = state.agents.insert_desk(&alice_id, "", "dev-vnc", false);
    let app = crate::http::router(state.clone());
    let launch = |who: &(&'static str, String), body: Value| {
        let (app, headers) = (app.clone(), browser(who));
        async move { send(&app, "POST", "/api/v1/launches", &headers, Some(body)).await }
    };

    // An admin's join of a person's session that isn't theirs, and of someone else's agent's.
    for watch in [A, agent.handle.as_str()] {
        let a = launch(&carol, json!({"join": watch})).await;
        problem(&a, 403, "step_up_required", &[]);
        assert!(
            a.json["detail"]
                .as_str()
                .unwrap()
                .contains("watching someone else's session needs your passkey"),
            "{a:?}"
        );
    }
    // Her own session joins; and a resume continues a watch already joined.
    for body in [json!({"join": C}), json!({"resume": A, "viewer": "v-1"})] {
        let a = launch(&carol, body.clone()).await;
        assert_eq!(a.status.as_u16(), 200, "{body}: {a:?}");
    }
    // alice joins her own; erin, whom alice shared it with, joins it as any user.
    let a = send(
        &app,
        "POST",
        &format!("/api/v1/live-sessions/{A}/share"),
        &browser(&alice),
        None,
    )
    .await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");
    for who in [&alice, &erin] {
        let a = launch(who, json!({"join": A})).await;
        assert_eq!(a.status.as_u16(), 200, "{a:?}");
    }

    // With a passkey used just now she joins it, and joins it again (a reload) for SEEN_S; any
    // other session asks again.
    let fresh = session(&state, &carol_id, Method::Passkey, 0).await;
    let a = launch(&fresh, json!({"join": A})).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let login = state.login.as_ref().unwrap();
    let now = salsa_control::store::now();
    assert!(
        login
            .step_ups
            .opened(token(&fresh), Seen::Session(A), now + SEEN_S - 5)
    );
    assert!(
        !login
            .step_ups
            .opened(token(&fresh), Seen::Session(&agent.handle), now)
    );
    login
        .step_ups
        .open(token(&carol), Seen::Session(A), now - 60);
    let a = launch(&carol, json!({"join": A})).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let a = launch(&carol, json!({"join": agent.handle})).await;
    problem(&a, 403, "step_up_required", &[]);
}

/// A session its owner shared joins unasked for whoever it is shared with, an admin too, and
/// sends them the lines their watch skipped; nothing else of it opens without a passkey.
#[tokio::test]
async fn a_session_shared_with_an_admin_joins_unasked() {
    const A: &str = "s-00000000000000000000000a";
    const B: &str = "s-00000000000000000000000b";
    let (mut state, _root, _) = stepping_up().await;
    let mut config = (*state.config).clone();
    config.targets.unlisted_watch = true;
    state.config = std::sync::Arc::new(config);
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    // frank may use the session's target, as anyone it is shared with must; carol may not.
    let (frank, _) = signed_in(&state, "frank", &["admin", "ops"]).await;
    let (carol, _) = signed_in(&state, "carol", &["admin"]).await;
    let _a = Hub::register_live(&state.sessions, A, &alice_id, "dev-ssh", 1_000, vec![]);
    let _b = Hub::register_live(&state.sessions, B, &alice_id, "dev-ssh", 1_000, vec![]);
    // A desktop's recording has no lines: past the step-up, `recording_lines` says so at once.
    for id in [A, B] {
        rec(&state, id, &alice_id, "desktop").await;
    }
    let app = crate::http::router(state.clone());
    let launch = |who: &(&'static str, String), body: Value| {
        let (app, headers) = (app.clone(), browser(who));
        async move { send(&app, "POST", "/api/v1/launches", &headers, Some(body)).await }
    };
    let lines = |id: &str| format!("/api/v1/recordings/{id}/lines?first=0&count=1");
    let no_lines = (409, "history_unavailable".to_owned());

    // Not shared: an admin's join, and the lines, ask.
    for who in [&frank, &carol] {
        let a = launch(who, json!({"join": A})).await;
        problem(&a, 403, "step_up_required", &[]);
        assert_eq!(got(&app, &lines(A), &browser(who)).await, refused());
    }
    let share = format!("/api/v1/live-sessions/{A}/share");
    let a = send(&app, "POST", &share, &browser(&alice), None).await;
    assert_eq!(a.status.as_u16(), 204, "{a:?}");

    // Shared: frank joins it unasked, and reads the lines his watch skipped.
    let a = launch(&frank, json!({"join": A})).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    assert_eq!(got(&app, &lines(A), &browser(&frank)).await, no_lines);
    // The share opened nothing else: the recording's playback asks, and so does an unlisted
    // watch, which no share lets anyone make, and alice's other session.
    let records = format!("/api/v1/recordings/{A}/records");
    assert_eq!(got(&app, &records, &browser(&frank)).await, refused());
    let a = launch(&frank, json!({"join": A, "unlisted": true})).await;
    problem(&a, 403, "step_up_required", &[]);
    let a = launch(&frank, json!({"join": B})).await;
    problem(&a, 403, "step_up_required", &[]);
    assert_eq!(got(&app, &lines(B), &browser(&frank)).await, refused());
    // carol, who may not use its target, isn't someone it is shared with: she watches it as an
    // admin.
    let a = launch(&carol, json!({"join": A})).await;
    problem(&a, 403, "step_up_required", &[]);
    assert_eq!(got(&app, &lines(A), &browser(&carol)).await, refused());
}

/// A watch of an agent's session, which the join names by its handle, opens the session's
/// recording, whose id is another: a desktop's, and a tty job's.
#[tokio::test]
async fn a_watch_of_an_agents_session_opens_its_recording() {
    let (state, _root, _) = stepping_up().await;
    let (_alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (carol, carol_id) = signed_in(&state, "carol", &["admin"]).await;
    let (desk, _played) = state.agents.insert_desk(&alice_id, "", "dev-vnc", false);
    let (ssh, _closed) = state.agents.insert_for_test(&alice_id, "dev-ssh");
    ssh.note_tty_job("j-1", "top", salsa_ipc::TtySize { cols: 80, rows: 24 });
    let job = format!("{}/j-1", ssh.handle);
    let (desk_rec, ssh_rec) = (desk.session_id(), ssh.session_id());
    for id in [&desk_rec, &ssh_rec] {
        rec(&state, id, &alice_id, "agent").await;
    }
    let app = crate::http::router(state.clone());
    let launch = |who: &(&'static str, String), join: &str| {
        let (app, headers, body) = (app.clone(), browser(who), json!({"join": join}));
        async move { send(&app, "POST", "/api/v1/launches", &headers, Some(body)).await }
    };
    let records = |id: &str| format!("/api/v1/recordings/{id}/records");
    let login = state.login.as_ref().unwrap();
    let opened = |who: &(&'static str, String), id: &str, at: i64| {
        login.step_ups.opened(token(who), Seen::Recording(id), at)
    };

    // Without a passkey: neither the watches nor the recordings.
    for watch in [desk.handle.as_str(), job.as_str()] {
        problem(&launch(&carol, watch).await, 403, "step_up_required", &[]);
    }
    for id in [&desk_rec, &ssh_rec] {
        assert_eq!(got(&app, &records(id), &browser(&carol)).await, refused());
    }

    // A passkey used just now joins the desktop, and that opened its recording for as long;
    // not the other session's.
    let fresh = session(&state, &carol_id, Method::Passkey, 0).await;
    let a = launch(&fresh, &desk.handle).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    let now = salsa_control::store::now();
    assert!(opened(&fresh, &desk_rec, now + SEEN_S - 5));
    assert!(!opened(&fresh, &desk_rec, now + SEEN_S + 5));
    assert!(!opened(&fresh, &ssh_rec, now));

    // A watch of the tty job that a passkey opened a minute ago, joined again (a reload) when
    // the passkey is no longer recent: the session's recording plays, until the watch closes.
    login
        .step_ups
        .open(token(&carol), Seen::Session(&job), now - 60);
    assert_eq!(
        got(&app, &records(&ssh_rec), &browser(&carol)).await,
        refused()
    );
    let a = launch(&carol, &job).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    assert_eq!(got(&app, &records(&ssh_rec), &browser(&carol)).await.0, 200);
    assert!(opened(&carol, &ssh_rec, now + SEEN_S - 65));
    assert!(!opened(&carol, &ssh_rec, now + SEEN_S - 55));
    assert_eq!(
        got(&app, &records(&desk_rec), &browser(&carol)).await,
        refused()
    );

    // A recording a later passkey opened by itself stays open as long as that left it: a
    // rejoin of the older watch doesn't close it sooner.
    login
        .step_ups
        .open(token(&carol), Seen::Session(&desk.handle), now - 60);
    login
        .step_ups
        .open(token(&carol), Seen::Recording(&desk_rec), now - 10);
    let a = launch(&carol, &desk.handle).await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    assert!(opened(&carol, &desk_rec, now + SEEN_S - 15));
}

/// A tty job's watcher reads the lines their terminal skipped from the watch session's
/// recording, which its `Joined` names, whoever opened it (carol, an admin, here): the agent's
/// owner unasked, another admin by the step-up their watch's join passed, the opener as their own;
/// anyone else as any recording of someone else's. Once the watch session ends, its lines are
/// gone (the dialog points to the recording).
#[tokio::test]
async fn a_tty_job_s_watchers_read_its_watch_session_s_skipped_lines() {
    let (state, _root, _) = stepping_up().await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (bob, _) = signed_in(&state, "bob", &["ops"]).await;
    let (carol, carol_id) = signed_in(&state, "carol", &["admin"]).await;
    let (dave, _) = signed_in(&state, "dave", &["admin"]).await;
    let app = crate::http::router(state.clone());
    // Alice's agent: a connector token's, whose ssh session runs a tty job.
    let body =
        json!({"name": "demo", "tools": ["shell_run"], "targets": ["dev-ssh"], "ttl_s": 3600});
    let a = send(
        &app,
        "POST",
        "/api/v1/me/connector-tokens",
        &browser(&alice),
        Some(body),
    )
    .await;
    assert_eq!(a.status.as_u16(), 201, "{a:?}");
    let a = send(
        &app,
        "GET",
        "/api/v1/me/connector-tokens",
        &browser(&alice),
        None,
    )
    .await;
    let agent = a.json["items"][0]["agent"].as_str().unwrap().to_owned();
    assert!(agent.ends_with(&format!("/for:{alice_id}")), "{a:?}");
    let (ssh, _closed) = state.agents.insert_for_test(&agent, "dev-ssh");
    ssh.note_tty_job("j-1", "top", salsa_ipc::TtySize { cols: 80, rows: 24 });
    let job = format!("{}/j-1", ssh.handle);
    // Its watch session, which carol opened.
    let watched = rec_id(0x77);
    rec(&state, &watched, &carol_id, "terminal").await;
    let (hub, rx) = Hub::played_watch(&carol_id, &watched);
    let answered = crate::http::tests::answer_history(rx);
    *ssh.watch_slot("j-1").lock().await = Some(hub);
    let lines = |id: &str| format!("/api/v1/recordings/{id}/lines?first=0&count=2");
    let read = |who: &(&'static str, String)| {
        let (app, uri, headers) = (app.clone(), lines(&watched), browser(who));
        async move { send(&app, "GET", &uri, &headers, None).await }
    };

    // The agent's owner, and the admin who opened it: its lines, unasked.
    for who in [&alice, &carol] {
        let a = read(who).await;
        assert_eq!(a.status.as_u16(), 200, "{a:?}");
        assert_eq!(a.json["recording"], watched.as_str());
        assert_eq!(a.json["lines"], json!(["L1", "L2"]));
    }
    assert!(answered.load(std::sync::atomic::Ordering::SeqCst) >= 2);
    // Someone who may not watch the job: as any recording of someone else's.
    problem(&read(&bob).await, 403, "forbidden", &[]);
    // Another admin: by the watch's step-up, which a passkey opened a minute ago.
    assert_eq!(
        got(&app, &lines(&watched), &browser(&dave)).await,
        refused()
    );
    let login = state.login.as_ref().unwrap();
    let now = salsa_control::store::now();
    login
        .step_ups
        .open(token(&dave), Seen::Session(&job), now - 60);
    assert_eq!(read(&dave).await.status.as_u16(), 200);
    // The HANDLE/JOB the watch was joined by names no recording.
    let escaped = job.replace('/', "%2F");
    problem(
        &send(&app, "GET", &lines(&escaped), &browser(&alice), None).await,
        403,
        "forbidden",
        &[],
    );

    // The watch session ended: the agent's owner reads nothing of carol's recording.
    drop(ssh.watch_slot("j-1").lock().await.take());
    problem(&read(&alice).await, 403, "forbidden", &[]);
}

#[tokio::test]
async fn thumbnails_of_other_peoples_sessions_need_a_recent_passkey() {
    const A: &str = "s-00000000000000000000000a";
    const B: &str = "s-00000000000000000000000b";
    const C: &str = "s-00000000000000000000000c";
    let (state, _root, _) = stepping_up().await;
    let (_alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (carol, carol_id) = signed_in(&state, "carol", &["admin"]).await;
    let (quinn, _) = signed_in(&state, "quinn", &["auditor"]).await;
    for (id, owner) in [(A, &alice_id), (B, &alice_id), (C, &carol_id)] {
        let mut hub = Hub::register_live(&state.sessions, id, owner, "dev-ssh", 1_000, vec![]);
        tokio::spawn(async move {
            while let Some(cmd) = hub.recv().await {
                if let Cmd::Query { reply, .. } = cmd {
                    let _ = reply.send(Some(json!({"lines": ["$ "]}).to_string()));
                }
            }
        });
    }
    let (agent, _played) = state.agents.insert_desk(&alice_id, "", "dev-vnc", false);
    let app = crate::http::router(state.clone());
    let thumb = |id: &str| format!("/api/v1/live-sessions/{id}/thumbnail");

    // An admin's and an auditor's read of someone else's screen, a person's or an agent's.
    for who in [&carol, &quinn] {
        for id in [A, agent.session_id().as_str()] {
            let a = send(&app, "GET", &thumb(id), &browser(who), None).await;
            problem(&a, 403, "step_up_required", &[]);
            assert!(
                a.json["detail"]
                    .as_str()
                    .unwrap()
                    .contains("seeing other people's screens needs your passkey"),
                "{a:?}"
            );
        }
    }
    // Her own session's is hers to read; the list sends no screen.
    assert_eq!(got(&app, &thumb(C), &browser(&carol)).await.0, 200);
    assert_eq!(
        got(&app, "/api/v1/live-sessions", &browser(&carol)).await.0,
        200
    );
    // A passkey used just now opens every thumbnail to that sign-in, for SEEN_S.
    let fresh = session(&state, &carol_id, Method::Passkey, 0).await;
    assert_eq!(got(&app, &thumb(A), &browser(&fresh)).await.0, 200);
    let login = state.login.as_ref().unwrap();
    let now = salsa_control::store::now();
    assert!(
        login
            .step_ups
            .opened(token(&fresh), Seen::Thumbnails, now + SEEN_S - 5)
    );
    assert!(
        !login
            .step_ups
            .opened(token(&fresh), Seen::Thumbnails, now + SEEN_S + 5)
    );
    login
        .step_ups
        .open(token(&carol), Seen::Thumbnails, now - 60);
    for id in [A, B] {
        assert_eq!(got(&app, &thumb(id), &browser(&carol)).await.0, 200, "{id}");
    }
    assert_eq!(got(&app, &thumb(A), &browser(&quinn)).await, refused());
    // What it opened isn't a watch, nor a recording.
    let a = send(
        &app,
        "POST",
        "/api/v1/launches",
        &browser(&carol),
        Some(json!({"join": A})),
    )
    .await;
    problem(&a, 403, "step_up_required", &[]);
}

/// `[admin] step_up = false` asks no one to see a screen either.
#[tokio::test]
async fn step_up_false_asks_no_one_to_see_a_screen() {
    const A: &str = "s-00000000000000000000000a";
    let (mut state, _root, _) = stepping_up().await;
    let mut config = (*state.config).clone();
    config.targets.step_up = false;
    state.config = std::sync::Arc::new(config);
    let (_alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (carol, _) = signed_in(&state, "carol", &["admin"]).await;
    let theirs = rec_id(0xa1);
    rec(&state, &theirs, &alice_id, "terminal").await;
    let _a = Hub::register_live(&state.sessions, A, &alice_id, "dev-ssh", 1_000, vec![]);
    let app = crate::http::router(state.clone());
    let uri = format!("/api/v1/recordings/{theirs}/cast");
    assert_eq!(got(&app, &uri, &browser(&carol)).await.0, 200);
    let a = send(
        &app,
        "POST",
        "/api/v1/launches",
        &browser(&carol),
        Some(json!({"join": A})),
    )
    .await;
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
}
