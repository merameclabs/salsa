//! Preferences through the router: `--dev` with its
//! browser and its dev principal; login mode with alice and bob, and the service principal `ci`.

use axum::Router;
use salsa_control::Principal;
use salsa_control::preferences::{Preferences, etag};
use serde_json::{Value, json};

use crate::app_api::tests::{
    Answer, DEV_HOST, LOGIN_HOST, SO, call, dev_state, dpop, h, header, login_state, problem,
    signed_in, with,
};
use crate::oauth::testing::TestAgent;

const P: &str = "/api/v1/me/preferences";

fn defaults() -> Value {
    json!({"escape_chord": "Ctrl+Alt+Shift+Enter", "keyboard_layout": "auto",
           "cmd_as_ctrl": "auto", "muted": false, "screen_reader": false, "recent_targets": true,
           "notify": ["confirm", "reply", "request", "failed", "ended"], "palette_key": true, "input_takes_over": true})
}

fn mine() -> Value {
    json!({"escape_chord": "Ctrl+Alt+Shift+KeyK", "keyboard_layout": "de",
           "cmd_as_ctrl": "off", "muted": true, "screen_reader": true, "recent_targets": false,
           "notify": ["confirm", "ended"], "palette_key": false, "input_takes_over": false})
}

/// --dev's browser: same-origin, no credentials.
fn browser() -> Vec<(&'static str, String)> {
    h(&[("host", DEV_HOST), SO])
}

async fn put(app: &Router, headers: &[(&'static str, String)], body: &Value) -> Answer {
    call(app, "PUT", P, headers, Some(body.to_string())).await
}

/// A 200 `UserPreferences` whose `ETag` is its `etag`, a strong tag of 32 hex digits: its tag.
fn tagged(a: &Answer) -> String {
    assert_eq!(a.status.as_u16(), 200, "{a:?}");
    assert!(a.ctype.starts_with("application/json"), "{a:?}");
    let keys: Vec<&str> = a
        .json
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, ["preferences", "updated_at", "etag"], "{a:?}");
    let tag = a.json["etag"].as_str().unwrap().to_owned();
    assert_eq!(a.etag.as_deref(), Some(tag.as_str()), "{a:?}");
    assert_eq!(tag.len(), 34, "{tag}");
    assert!(tag.starts_with('"') && tag.ends_with('"'), "{tag}");
    assert!(
        tag[1..33]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
    tag
}

#[tokio::test]
async fn preferences_answer_the_defaults_until_written() {
    let (state, _dir, _agent) = dev_state(&[]).await;
    let app = crate::http::router(state);
    let a = call(&app, "GET", P, &browser(), None).await;
    let tag = tagged(&a);
    assert_eq!(a.json["preferences"], defaults());
    assert_eq!(a.json["updated_at"], Value::Null);
    assert_eq!(tag, etag(&Preferences::default()));
    // If-None-Match is ignored: never 304.
    let a = call(
        &app,
        "GET",
        P,
        &with(&browser(), &[header("if-none-match", &tag)]),
        None,
    )
    .await;
    assert_eq!(tagged(&a), tag);
    // A query is 400 naming it.
    let a = call(&app, "GET", &format!("{P}?x=1"), &browser(), None).await;
    problem(&a, 400, "invalid_request", &[("query", "x")]);

    // After a write: the written values, a new tag, and when.
    let a = put(
        &app,
        &with(&browser(), &[header("if-match", &tag)]),
        &mine(),
    )
    .await;
    let written = tagged(&a);
    assert_ne!(written, tag);
    assert_eq!(a.json["preferences"], mine());
    let at = a.json["updated_at"].as_str().unwrap().to_owned();
    assert!(salsa_control::store::parse_rfc3339(&at).is_some(), "{at}");
    let a = call(&app, "GET", P, &browser(), None).await;
    assert_eq!(tagged(&a), written);
    assert_eq!(a.json["preferences"], mine());
    assert_eq!(a.json["updated_at"], at.as_str());
}

#[tokio::test]
async fn preferences_writes_take_an_etag_and_never_lose_an_update() {
    let (state, _dir, _agent) = dev_state(&[]).await;
    let app = crate::http::router(state);
    let first = tagged(&call(&app, "GET", P, &browser(), None).await);
    // Neither header: 428. If-None-Match: * alone: 412 exists, since they always exist.
    problem(
        &put(&app, &browser(), &mine()).await,
        428,
        "precondition_required",
        &[],
    );
    let none = with(&browser(), &[header("if-none-match", "*")]);
    problem(&put(&app, &none, &mine()).await, 412, "exists", &[]);
    // A weak tag, a list and an unknown tag never match.
    for stale in [
        format!("W/{first}"),
        format!("{first}, \"0123\""),
        "\"0123456789abcdef0123456789abcdef\"".to_owned(),
    ] {
        let headers = with(&browser(), &[header("if-match", &stale)]);
        problem(&put(&app, &headers, &mine()).await, 412, "stale", &[]);
    }
    // If-Match counts when both come.
    let both = with(
        &browser(),
        &[header("if-match", &first), header("if-none-match", "*")],
    );
    let second = tagged(&put(&app, &both, &mine()).await);
    // The old tag is now stale; If-Match: * writes whatever the tag.
    let old = with(&browser(), &[header("if-match", &first)]);
    problem(&put(&app, &old, &defaults()).await, 412, "stale", &[]);
    let any = with(&browser(), &[header("if-match", "*")]);
    let a = put(&app, &any, &mine()).await;
    assert_eq!(tagged(&a), second, "equal preferences give equal tags");

    // Two writers with one tag, at once: one wins, the other is 412 stale, and the winner's
    // preferences are what is read.
    let one = with(&browser(), &[header("if-match", &second)]);
    let a_body = json!({"escape_chord": "Ctrl+Alt+KeyA", "keyboard_layout": "us",
                        "cmd_as_ctrl": "on", "muted": false, "screen_reader": false, "recent_targets": true, "notify": [], "palette_key": false, "input_takes_over": true});
    let b_body = json!({"escape_chord": "Ctrl+Alt+KeyB", "keyboard_layout": "fr",
                        "cmd_as_ctrl": "off", "muted": true, "screen_reader": false, "recent_targets": false, "notify": ["reply"], "palette_key": true, "input_takes_over": false});
    let (a, b) = tokio::join!(put(&app, &one, &a_body), put(&app, &one, &b_body));
    let statuses = [a.status.as_u16(), b.status.as_u16()];
    let (winner, loser, body) = match statuses {
        [200, 412] => (&a, &b, &a_body),
        [412, 200] => (&b, &a, &b_body),
        other => panic!("two writers with one tag answered {other:?}: {a:?} {b:?}"),
    };
    problem(loser, 412, "stale", &[]);
    let won = tagged(winner);
    let read = call(&app, "GET", P, &browser(), None).await;
    assert_eq!(tagged(&read), won);
    assert_eq!(&read.json["preferences"], body);
    // The defaults back, by If-Match: *.
    tagged(&put(&app, &any, &defaults()).await);
}

#[tokio::test]
async fn each_preferences_rule_is_refused_at_its_pointer() {
    let (state, _dir, _agent) = dev_state(&[]).await;
    let app = crate::http::router(state);
    let any = with(&browser(), &[header("if-match", "*")]);
    let set = |member: &str, v: Value| {
        let mut d = defaults();
        d[member] = v;
        d
    };
    let without = |member: &str| {
        let mut d = defaults();
        d.as_object_mut().unwrap().remove(member);
        d
    };
    let mut cases: Vec<(Value, Vec<&str>)> = vec![
        (
            set("escape_chord", json!("Ctrl+KeyK")),
            vec!["/escape_chord"],
        ),
        (
            set("escape_chord", json!("Alt+Ctrl+KeyK")),
            vec!["/escape_chord"],
        ),
        (
            set("escape_chord", json!("Ctrl+Alt+Tab")),
            vec!["/escape_chord"],
        ),
        (
            set("escape_chord", json!("Ctrl+Alt+Escape")),
            vec!["/escape_chord"],
        ),
        (
            set("escape_chord", json!("Ctrl+Alt+F13")),
            vec!["/escape_chord"],
        ),
        (set("escape_chord", json!(5)), vec!["/escape_chord"]),
        (
            set("keyboard_layout", json!("xx")),
            vec!["/keyboard_layout"],
        ),
        (
            set("keyboard_layout", json!("AUTO")),
            vec!["/keyboard_layout"],
        ),
        (
            set("keyboard_layout", Value::Null),
            vec!["/keyboard_layout"],
        ),
        (set("cmd_as_ctrl", json!(true)), vec!["/cmd_as_ctrl"]),
        (set("cmd_as_ctrl", json!("yes")), vec!["/cmd_as_ctrl"]),
        (set("muted", json!("true")), vec!["/muted"]),
        (set("screen_reader", json!(0)), vec!["/screen_reader"]),
        (set("recent_targets", json!("on")), vec!["/recent_targets"]),
        (set("palette_key", json!("off")), vec!["/palette_key"]),
        (set("palette_key", Value::Null), vec!["/palette_key"]),
        (set("palette_key", json!(1)), vec!["/palette_key"]),
        (
            set("input_takes_over", json!("on")),
            vec!["/input_takes_over"],
        ),
        (
            set("input_takes_over", Value::Null),
            vec!["/input_takes_over"],
        ),
        (set("notify", json!("confirm")), vec!["/notify"]),
        (set("notify", json!(["confirm", "mail"])), vec!["/notify"]),
        (set("notify", json!(["ended", "ended"])), vec!["/notify"]),
        (set("theme", json!("dark")), vec!["/theme"]),
        (set("a/b", json!(1)), vec!["/a~1b"]),
        (
            json!({}),
            vec![
                "/escape_chord",
                "/keyboard_layout",
                "/cmd_as_ctrl",
                "/muted",
                "/screen_reader",
                "/recent_targets",
                "/notify",
                "/palette_key",
                "/input_takes_over",
            ],
        ),
        (json!([]), vec![""]),
        (json!("x"), vec![""]),
        (Value::Null, vec![""]),
    ];
    for member in [
        "escape_chord",
        "keyboard_layout",
        "cmd_as_ctrl",
        "muted",
        "screen_reader",
        "recent_targets",
        "notify",
        "palette_key",
        "input_takes_over",
    ] {
        cases.push((
            without(member),
            vec![Box::leak(format!("/{member}").into_boxed_str())],
        ));
    }
    // Every rule broken is listed.
    cases.push((
        json!({"escape_chord": "x", "keyboard_layout": "x", "cmd_as_ctrl": "x", "muted": 1,
               "screen_reader": 1, "recent_targets": 1, "notify": 1, "palette_key": 1,
               "input_takes_over": 1, "extra": 1}),
        vec![
            "/escape_chord",
            "/keyboard_layout",
            "/cmd_as_ctrl",
            "/muted",
            "/screen_reader",
            "/recent_targets",
            "/notify",
            "/palette_key",
            "/input_takes_over",
            "/extra",
        ],
    ));
    for (body, pointers) in &cases {
        let a = put(&app, &any, body).await;
        let names: Vec<(&str, &str)> = pointers.iter().map(|p| ("body", *p)).collect();
        problem(&a, 400, "invalid_request", &names);
        assert_eq!(
            a.json["errors"].as_array().unwrap().len(),
            pointers.len(),
            "{body}: {a:?}"
        );
    }
    // Not JSON: the whole body.
    let a = call(&app, "PUT", P, &any, Some("nope".into())).await;
    problem(&a, 400, "invalid_request", &[("body", "")]);
    // Over 4,096 bytes: 413, before its rules or its precondition.
    let big = json!({"escape_chord": "a".repeat(5000)});
    let a = put(&app, &browser(), &big).await;
    problem(&a, 413, "invalid_request", &[("body", "")]);
    // A bad body without a precondition: the body comes first.
    let a = put(&app, &browser(), &set("muted", json!(1))).await;
    problem(&a, 400, "invalid_request", &[("body", "/muted")]);
    // Nothing was written.
    let a = call(&app, "GET", P, &browser(), None).await;
    tagged(&a);
    assert_eq!(a.json["updated_at"], Value::Null);
}

#[tokio::test]
async fn preferences_belong_to_their_caller() {
    // --dev: the browser and the dev principal share `dev`'s.
    let (state, _dir, agent) = dev_state(&[]).await;
    let app = crate::http::router(state);
    let any = with(&browser(), &[header("if-match", "*")]);
    tagged(&put(&app, &any, &mine()).await);
    let a = call(&app, "GET", P, &dpop(&agent, "GET", DEV_HOST, P), None).await;
    tagged(&a);
    assert_eq!(a.json["preferences"], mine());

    // Login mode: alice, bob and the service principal ci each read their own.
    let (state, _root, ci) = login_state().await;
    let (alice_cookie, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (bob_cookie, bob_id) = signed_in(&state, "bob", &["lab"]).await;
    let ci_agent = TestAgent::new(&state, &ci);
    let app = crate::http::router(state.clone());
    let base = h(&[("host", LOGIN_HOST), SO]);
    let alice = with(&base, &[alice_cookie]);
    let bob = with(&base, &[bob_cookie]);
    let a = put(&app, &with(&alice, &[header("if-match", "*")]), &mine()).await;
    tagged(&a);
    let a = call(&app, "GET", P, &bob, None).await;
    tagged(&a);
    assert_eq!(a.json["preferences"], defaults(), "bob's are his own");
    assert_eq!(a.json["updated_at"], Value::Null);
    let ci_prefs = json!({"escape_chord": "Shift+Meta+F12", "keyboard_layout": "translated",
                          "cmd_as_ctrl": "on", "muted": false, "screen_reader": true, "recent_targets": true,
                          "notify": ["confirm", "reply", "request", "failed", "ended"],
                          "palette_key": true, "input_takes_over": true});
    let headers = with(
        &dpop(&ci_agent, "PUT", LOGIN_HOST, P),
        &[header("if-match", "*")],
    );
    tagged(&put(&app, &headers, &ci_prefs).await);
    for (who, headers, want) in [
        ("alice", alice.clone(), mine()),
        ("bob", bob.clone(), defaults()),
        (
            "ci",
            dpop(&ci_agent, "GET", LOGIN_HOST, P),
            ci_prefs.clone(),
        ),
    ] {
        let a = call(&app, "GET", P, &headers, None).await;
        tagged(&a);
        assert_eq!(a.json["preferences"], want, "{who}");
    }
    // The rows are keyed by the principal's id alone.
    let ids = [
        "dev".to_owned(),
        alice_id.clone(),
        bob_id.clone(),
        ci.clone(),
    ];
    let rows: Vec<String> = state
        .db
        .run(move |s| {
            Ok(ids
                .into_iter()
                .filter(|id| s.preferences(id).unwrap().updated_at.is_some())
                .collect())
        })
        .await
        .unwrap();
    assert_eq!(rows, [alice_id.clone(), ci.clone()]);
    // A browser's write needs Sec-Fetch-Site: same-origin; a read takes none (a typed URL).
    for site in [None, Some("none"), Some("same-site"), Some("cross-site")] {
        let mut headers = h(&[("host", LOGIN_HOST)]);
        headers.push(alice[2].clone());
        headers.push(header("if-match", "*"));
        if let Some(site) = site {
            headers.push(header("sec-fetch-site", site));
        }
        problem(
            &put(&app, &headers, &defaults()).await,
            403,
            "forbidden",
            &[],
        );
    }
    let typed = vec![
        ("host", LOGIN_HOST.to_owned()),
        header("sec-fetch-site", "none"),
        alice[2].clone(),
    ];
    tagged(&call(&app, "GET", P, &typed, None).await);

    // A hosted client and a connector token have none: 403, before anything is read.
    let client = Principal::Client(Box::new(salsa_control::ClientPrincipal::new(
        salsa_control::oauth::client_token::Subject {
            user: alice_id.clone(),
            client_id: "https://client.example/meta.json".into(),
            client: "mc-0000000000000000000000a4".into(),
            grant: "g-0000000000000000000000a5".into(),
            assurance: salsa_control::oauth::clients::Assurance::Cimd,
        },
        None,
    )));
    let connector = Principal::Connector(Box::new(salsa_control::ConnectorPrincipal::new(
        salsa_control::oauth::connector::ConnectorToken {
            id: "ct-0000000000000000000000a2".into(),
            user_id: alice_id.clone(),
            name: "demo".into(),
            audience: crate::app_api::tests::PUBLIC.into(),
            tools: vec!["session_open".into()],
            targets: vec!["dev-ssh".into()],
            created_at: 0,
            expires_at: i64::MAX,
            last_used_at: None,
        },
    )));
    for principal in [client, connector] {
        let uri: axum::http::Uri = P.parse().unwrap();
        let e = super::get(&state, principal.clone(), &uri)
            .await
            .unwrap_err();
        assert_eq!(e.code.as_str(), "forbidden", "{principal:?}");
        assert_eq!(
            e.message,
            "preferences belong to a person or a service principal"
        );
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("if-match", "*".parse().unwrap());
        let body = axum::body::Body::from(mine().to_string());
        let e = super::put(&state, principal.clone(), &uri, &headers, body)
            .await
            .unwrap_err();
        assert_eq!(e.code.as_str(), "forbidden", "{principal:?}");
    }
    // Alice's are as she wrote them.
    let a = call(&app, "GET", P, &alice, None).await;
    tagged(&a);
    assert_eq!(a.json["preferences"], mine());
}
