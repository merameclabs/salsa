// The required tests of the recordings' operations, included in the router
// tests (`http.rs`), whose `live_history` they share, with the API's helpers (`app_api::tests`).

use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::*;
use crate::embed::playback::{GRANT_TTL_S, SCHEME};
use crate::app_api::tests::{
    Answer, DEV_HOST, LOGIN_HOST, SO, call, dev_state as dev, dpop, h, login_state as login, ok, problem,
    signed_in, with,
};

/// A recording of `id`, sealed under a data key from the state's keys service, in its spool:
/// `kind` on `target`, owned by `principal`, started at `started_at`; complete, its one output.
async fn rec(
    state: &AppState,
    id: &str,
    principal: &str,
    started_at: &str,
    kind: &str,
    target: &str,
) {
    let first = if kind == "desktop" {
        (1000, salsa_rec::kind::EVENT, br#"{"event":"opened"}"#.to_vec())
    } else {
        (1000, salsa_rec::kind::OUTPUT, format!("OUTPUT-OF-{id}\r\n").into_bytes())
    };
    recording_of(state, id, principal, started_at, kind, target, &[first]).await;
}

fn spool_of(state: &AppState) -> std::path::PathBuf {
    crate::recording::spool_dir(&state.config.state_dir)
}

/// The ids of a list's items, in order.
fn items(v: &Value) -> Vec<String> {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_owned())
        .collect()
}

/// A GET's status, headers and raw body.
async fn raw(
    app: &Router,
    uri: &str,
    headers: &[(&'static str, String)],
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut request = Request::builder().method("GET").uri(uri);
    for (k, v) in headers {
        request = request.header(*k, v.as_str());
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let (parts, body) = response.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes().to_vec();
    (parts.status, parts.headers, bytes)
}

/// The `recording.played` entries for `id`, as (actor, format), once `n` of them are written.
async fn played(state: &AppState, id: &str, n: usize) -> Vec<(String, String)> {
    let mut got = Vec::new();
    for _ in 0..50 {
        state.audit.written().await;
        let id = id.to_owned();
        got = state
            .db
            .run(|s| s.audit_entries(0))
            .await
            .unwrap()
            .into_iter()
            .filter(|e| e.action == "recording.played" && e.subject == id)
            .map(|e| (e.actor, e.detail["format"].as_str().unwrap_or("").to_owned()))
            .collect();
        if got.len() >= n {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    got
}

/// Login mode's browser headers with a sign-in cookie.
fn browser(cookie: &(&'static str, String)) -> Vec<(&'static str, String)> {
    with(&h(&[("host", LOGIN_HOST), SO]), std::slice::from_ref(cookie))
}

/// A service principal named `name` holding `roles`: its id.
async fn principal(state: &AppState, name: &str, roles: &[&str]) -> String {
    let name = name.to_owned();
    let roles: Vec<String> = roles.iter().map(|r| (*r).to_owned()).collect();
    state
        .db
        .run(move |s| {
            let jwk = salsa_control::oauth::client::ClientKey::from_pkcs8(
                &salsa_control::oauth::client::ClientKey::generate_pkcs8(),
            )
            .unwrap()
            .jwk()
            .clone();
            Ok(s.add_principal(&name, &jwk, &roles, 1)?)
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn recordings_list_newest_first_and_filter_by_who_target_kind_and_date() {
    let (state, _root, sp) = login().await;
    let (_alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (quinn, _) = signed_in(&state, "quinn", &["auditor"]).await;
    let token = format!("ct-0123456789abcdef/for:{alice_id}");
    let (a1, a2, a3, b1, b2) = (rec_id(0xa1), rec_id(0xa2), rec_id(0xa3), rec_id(0xb1), rec_id(0xb2));
    rec(&state, &a1, &alice_id, "2026-11-20T10:00:00Z", "terminal", "dev-ssh").await;
    rec(&state, &a2, &alice_id, "2026-11-21T10:00:00Z", "desktop", "ops-vnc").await;
    rec(&state, &a3, &token, "2026-11-22T10:00:00Z", "agent", "dev-ssh").await;
    rec(&state, &b1, &sp, "2026-11-22T10:00:00Z", "agent", "lab-ssh").await;
    rec(&state, &b2, &sp, "2026-11-23T10:00:00Z", "terminal", "lab-ssh").await;
    // A header that can't be read is left out.
    std::fs::write(spool_of(&state).join(format!("{}.rec", rec_id(0xff))), b"not a recording").unwrap();
    let app = crate::http::router(state.clone());
    let list = |q: &str| {
        let (app, headers) = (app.clone(), browser(&quinn));
        let uri = format!("/api/v1/recordings{q}");
        async move { call(&app, "GET", &uri, &headers, None).await }
    };

    // Newest first: by started_at, then id, both descending; each item's members, in order.
    let all = list("").await;
    let all = ok(&all);
    assert_eq!(items(all), [b2.as_str(), b1.as_str(), a3.as_str(), a2.as_str(), a1.as_str()]);
    assert_eq!(all["next_cursor"], Value::Null);
    let first = &all["items"][4];
    let keys: Vec<&str> = first.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        ["id", "kind", "target", "principal", "who", "started_at", "duration_ms", "state", "bytes", "verification"]
    );
    assert_eq!(first["who"], "alice@example.test");
    assert_eq!(first["principal"], alice_id.as_str());
    assert_eq!(first["duration_ms"], 2500);
    assert_eq!(first["state"], "complete");
    assert_eq!(first["verification"], Value::Null);
    assert!(first["bytes"].as_u64().unwrap() > 0);
    assert_eq!(all["items"][0]["who"], "ci");

    // Each filter alone.
    let ids = |v: Answer| items(ok(&v));
    assert_eq!(ids(list("?kind=desktop").await), [a2.as_str()]);
    assert_eq!(ids(list("?kind=agent").await), [b1.as_str(), a3.as_str()]);
    assert_eq!(ids(list("?target=dev-ssh").await), [a3.as_str(), a1.as_str()]);
    assert_eq!(ids(list("?target=dev").await), Vec::<String>::new());
    // A user's id finds their own and their connector token's.
    assert_eq!(ids(list(&format!("?principal={alice_id}")).await), [a3.as_str(), a2.as_str(), a1.as_str()]);
    assert_eq!(ids(list(&format!("?principal={sp}")).await), [b2.as_str(), b1.as_str()]);
    // q: who (case aside), the target, the principal's id.
    assert_eq!(ids(list("?q=ALICE%40Example").await), [a2.as_str(), a1.as_str()]);
    assert_eq!(ids(list("?q=LAB-").await), [b2.as_str(), b1.as_str()]);
    assert_eq!(ids(list("?q=ct-0123").await), [a3.as_str()]);
    // Dates: since at or after, until before; an offset is an instant like any other.
    assert_eq!(
        ids(list("?since=2026-11-21T00:00:00Z&until=2026-11-22T00:00:00Z").await),
        [a2.as_str()]
    );
    assert_eq!(
        ids(list("?since=2026-11-21T05:00:00%2B05:00&until=2026-11-22T10:00:00Z").await),
        [a2.as_str()]
    );
    assert_eq!(ids(list("?since=2026-11-22T10:00:00Z").await), [b2.as_str(), b1.as_str(), a3.as_str()]);
    assert_eq!(ids(list("?until=2026-11-20T10:00:00.5Z").await), [a1.as_str()]);
    // Together, by AND.
    assert_eq!(ids(list("?kind=agent&target=dev-ssh").await), [a3.as_str()]);
    assert_eq!(
        ids(list(&format!("?principal={alice_id}&kind=terminal&q=dev")).await),
        [a1.as_str()]
    );
}

#[tokio::test]
async fn the_recordings_list_pages_by_cursor_and_refuses_a_bad_filter() {
    let (state, _dir, _agent) = dev(&[]).await;
    let mut all = Vec::new();
    for n in 1..=7u32 {
        let id = rec_id(n);
        let kind = if n % 2 == 0 { "agent" } else { "terminal" };
        // Two share a time: the id orders them.
        let started = format!("2026-11-23T10:00:{:02}Z", n.min(6));
        rec(&state, &id, "dev", &started, kind, "dev-ssh").await;
        all.push(id);
    }
    all.reverse();
    let app = crate::http::router(state);
    let get = |q: String| {
        let app = app.clone();
        async move {
            call(&app, "GET", &format!("/api/v1/recordings{q}"), &h(&[("host", DEV_HOST)]), None)
                .await
        }
    };

    // limit=2 walks every item once, in order, by the cursor.
    let mut walked = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let q = match &cursor {
            Some(c) => format!("?limit=2&cursor={c}"),
            None => "?limit=2".into(),
        };
        let page = get(q).await;
        let page = ok(&page);
        pages += 1;
        walked.extend(items(page));
        match page["next_cursor"].as_str() {
            Some(c) => cursor = Some(c.to_owned()),
            None => break,
        }
    }
    assert_eq!(walked, all);
    assert_eq!(pages, 4);
    // With a filter, its cursor walks that filter's items; the default limit is 50.
    let agents: Vec<String> = all.iter().filter(|id| id.ends_with(['2', '4', '6'])).cloned().collect();
    let page = get("?kind=agent&limit=1".into()).await;
    let page = ok(&page).clone();
    assert_eq!(items(&page), [agents[0].as_str()]);
    let c = page["next_cursor"].as_str().unwrap().to_owned();
    let next = get(format!("?kind=agent&limit=5&cursor={c}")).await;
    assert_eq!(items(ok(&next)), agents[1..]);
    assert_eq!(items(ok(&get(String::new()).await)), all);

    // Each bad parameter is 400 naming it.
    for (q, name) in [
        ("?kind=x".to_owned(), "kind"),
        ("?since=x".into(), "since"),
        ("?since=2026-11-23T10:00:00".into(), "since"),
        ("?until=2026-13-01T00:00:00Z".into(), "until"),
        ("?since=2026-11-23T00:00:00Z&until=2026-11-23T00:00:00Z".into(), "until"),
        ("?since=2026-11-24T00:00:00Z&until=2026-11-23T00:00:00Z".into(), "until"),
        ("?limit=0".into(), "limit"),
        ("?limit=201".into(), "limit"),
        ("?q=".into(), "q"),
        (format!("?target={}", "t".repeat(129)), "target"),
        ("?principal=".into(), "principal"),
        ("?bogus=1".into(), "bogus"),
        ("?kind=agent&kind=agent".into(), "kind"),
        (format!("?cursor={c}"), "cursor"),
        (format!("?kind=terminal&cursor={c}"), "cursor"),
        ("?cursor=nope".into(), "cursor"),
    ] {
        let a = get(q.clone()).await;
        problem(&a, 400, "invalid_request", &[("query", name)]);
    }
}

#[tokio::test]
async fn a_caller_reads_only_the_recordings_they_may() {
    let (state, _root, sp) = login().await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (_bob, bob_id) = signed_in(&state, "bob", &["lab"]).await;
    let token = format!("ct-0123456789abcdef/for:{alice_id}");
    let (own, tokens, bobs, sps, unknown) = (rec_id(1), rec_id(2), rec_id(3), rec_id(4), rec_id(0));
    rec(&state, &own, &alice_id, "2026-11-23T10:00:00Z", "terminal", "dev-ssh").await;
    rec(&state, &tokens, &token, "2026-11-23T10:00:01Z", "agent", "dev-ssh").await;
    rec(&state, &bobs, &bob_id, "2026-11-23T10:00:02Z", "terminal", "lab-ssh").await;
    rec(&state, &sps, &sp, "2026-11-23T10:00:03Z", "desktop", "ops-vnc").await;
    let agent = crate::oauth::testing::TestAgent::new(&state, &sp);
    let app = crate::http::router(state);
    let as_alice = browser(&alice);

    // A user: their own and their connector token's, listed and read.
    let list = call(&app, "GET", "/api/v1/recordings", &as_alice, None).await;
    assert_eq!(items(ok(&list)), [tokens.as_str(), own.as_str()]);
    let filtered = call(&app, "GET", &format!("/api/v1/recordings?principal={bob_id}"), &as_alice, None).await;
    assert_eq!(items(ok(&filtered)), Vec::<String>::new());
    for id in [own.as_str(), tokens.as_str()] {
        for tail in ["", "/cast", "/records"] {
            let (status, _, body) = raw(&app, &format!("/api/v1/recordings/{id}{tail}"), &as_alice).await;
            assert_eq!(status, StatusCode::OK, "{id}{tail}: {}", String::from_utf8_lossy(&body));
        }
    }
    // Another's, an unknown and a malformed id: 403 alike, at each operation, its query sound.
    for id in [bobs.as_str(), sps.as_str(), unknown.as_str(), "abc"] {
        for tail in ["", "/cast", "/records", "/records?from_ms=0", "/lines?first=0&count=1"] {
            let a = call(&app, "GET", &format!("/api/v1/recordings/{id}{tail}"), &as_alice, None).await;
            problem(&a, 403, "forbidden", &[]);
            assert_eq!(a.json["detail"], "you may not read this recording", "{a:?}");
        }
    }

    // A service principal: its own alone, by DPoP.
    let uri = "/api/v1/recordings";
    let list = call(&app, "GET", uri, &dpop(&agent, "GET", LOGIN_HOST, uri), None).await;
    assert_eq!(items(ok(&list)), [sps.as_str()]);
    let uri = format!("/api/v1/recordings/{sps}");
    let got = call(&app, "GET", &uri, &dpop(&agent, "GET", LOGIN_HOST, &uri), None).await;
    assert_eq!(ok(&got)["id"], sps.as_str());
    assert_eq!(ok(&got)["who"], "ci");
    for id in [own.as_str(), unknown.as_str()] {
        let uri = format!("/api/v1/recordings/{id}");
        let a = call(&app, "GET", &uri, &dpop(&agent, "GET", LOGIN_HOST, &uri), None).await;
        problem(&a, 403, "forbidden", &[]);
    }
    // No sign-in: 401.
    let a = call(&app, "GET", "/api/v1/recordings", &h(&[("host", LOGIN_HOST), SO]), None).await;
    problem(&a, 401, "unauthenticated", &[]);
}

#[tokio::test]
async fn admins_and_auditors_read_every_recording_and_me_says_so() {
    let (mut state, _root, _sp) = login().await;
    // `[admin] roles` as a config without the table has it.
    let mut config = (*state.config).clone();
    config.targets.admin_roles = vec!["admin".into()];
    state.config = std::sync::Arc::new(config);
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (frank, _) = signed_in(&state, "frank", &["admin"]).await;
    let (quinn, _) = signed_in(&state, "quinn", &["auditor"]).await;
    let boss = principal(&state, "boss", &["admin"]).await;
    let (a, unknown) = (rec_id(0xa), rec_id(0));
    rec(&state, &a, &alice_id, "2026-11-23T10:00:00Z", "terminal", "dev-ssh").await;
    let boss_agent = crate::oauth::testing::TestAgent::new(&state, &boss);
    let app = crate::http::router(state);
    let as_boss = |uri: &str| dpop(&boss_agent, "GET", LOGIN_HOST, uri);

    // Each reads another's recording, and is told 404 for what isn't there.
    let readers: Vec<(&str, Box<Headers<'_>>)> = vec![
        ("frank", Box::new(|_: &str| browser(&frank))),
        ("quinn", Box::new(|_: &str| browser(&quinn))),
        ("boss", Box::new(as_boss)),
    ];
    for (who, headers) in &readers {
        let uri = format!("/api/v1/recordings/{a}");
        let got = call(&app, "GET", &uri, &headers(&uri), None).await;
        assert_eq!(ok(&got)["id"], a.as_str(), "{who}");
        let uri = format!("/api/v1/recordings/{a}/cast");
        let (status, _, _) = raw(&app, &uri, &headers(&uri)).await;
        assert_eq!(status, StatusCode::OK, "{who}");
        let uri = "/api/v1/recordings";
        let list = call(&app, "GET", uri, &headers(uri), None).await;
        assert_eq!(items(ok(&list)), [a.as_str()], "{who}");
        for id in [unknown.as_str(), "abc"] {
            let uri = format!("/api/v1/recordings/{id}");
            let missing = call(&app, "GET", &uri, &headers(&uri), None).await;
            problem(&missing, 404, "not_found", &[]);
        }
        let me = call(&app, "GET", "/api/v1/me", &headers("/api/v1/me"), None).await;
        assert_eq!(ok(&me)["auditor"], true, "{who}");
        assert_eq!(ok(&me)["admin"], *who != "quinn", "{who}");
    }
    // A user who is neither: me says so.
    let me = call(&app, "GET", "/api/v1/me", &browser(&alice), None).await;
    assert_eq!(ok(&me)["auditor"], false);
    assert_eq!(ok(&me)["admin"], false);
    // The old page's routes went: these operations are the only way to a
    // recording, and an admin's cookie reaches nothing at the old paths.
    for uri in [
        "/api/recordings".to_owned(),
        format!("/api/recordings/{a}/cast"),
        format!("/api/recordings/{a}/records"),
        format!("/api/recordings/{a}/lines?first=0&count=1"),
    ] {
        let (status, _, body) = raw(&app, &uri, &browser(&frank)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        assert!(!String::from_utf8_lossy(&body).contains("OUTPUT-OF"), "{uri}");
    }
}

/// A request's headers for its path.
type Headers<'a> = dyn Fn(&str) -> Vec<(&'static str, String)> + 'a;

/// Flips one bit of the seal of a recording's segment 0; a second call puts it back.
fn flip_seal(path: &std::path::Path) {
    let mut b = std::fs::read(path).unwrap();
    let first = 14 + u32::from_be_bytes(b[10..14].try_into().unwrap()) as usize;
    b[first + 4 + 61 + 2] ^= 1;
    std::fs::write(path, b).unwrap();
}

#[tokio::test]
async fn a_recording_reads_with_its_verification_and_a_tampered_one_fails_it() {
    let (state, _dir, _agent) = dev(&[]).await;
    let a = rec_id(0xa);
    rec(&state, &a, "dev", "2026-11-23T10:00:00Z", "terminal", "dev-ssh").await;
    let app = crate::http::router(state.clone());
    let headers = h(&[("host", DEV_HOST)]);
    let uri = format!("/api/v1/recordings/{a}");

    // Verified, none anchored yet.
    let got = call(&app, "GET", &uri, &headers, None).await;
    let got = ok(&got);
    assert_eq!(got["verification"], json!({"ok": true, "error": null, "segments": 1, "anchored_segments": 0, "anchor": null}));
    assert_eq!(got["state"], "complete");
    // Anchored: the anchorer's next tick holds its segment.
    let mut anchorer = crate::anchor::Anchorer::new(
        state.anchors.clone(),
        &state.config.state_dir,
        state.keys.clone(),
        state.db.clone(),
    )
    .unwrap();
    let line = anchorer.tick().await.expect("an anchor");
    let seq = line.anchor.seq;
    let got = call(&app, "GET", &uri, &headers, None).await;
    assert_eq!(
        ok(&got)["verification"],
        json!({"ok": true, "error": null, "segments": 1, "anchored_segments": 1, "anchor": seq})
    );

    // A flipped seal: read with ok false naming segment 0, and its content refused.
    let path = spool_of(&state).join(format!("{a}.rec"));
    flip_seal(&path);
    let got = call(&app, "GET", &uri, &headers, None).await;
    let v = &ok(&got)["verification"];
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"], "segment 0: the seal doesn't open");
    assert_eq!((&v["segments"], &v["anchored_segments"], &v["anchor"]), (&Value::Null, &Value::Null, &Value::Null));
    for tail in ["/cast", "/records"] {
        let a = call(&app, "GET", &format!("{uri}{tail}"), &headers, None).await;
        problem(&a, 409, "recording_invalid", &[]);
        assert_eq!(a.json["detail"], "segment 0: the seal doesn't open");
    }
    // Put back, it verifies again.
    flip_seal(&path);
    let got = call(&app, "GET", &uri, &headers, None).await;
    assert_eq!(ok(&got)["verification"]["ok"], true);
    // Reading a verification isn't a playback.
    assert!(played(&state, &a, 0).await.is_empty());
}

#[tokio::test]
async fn recording_content_answers_in_order_and_audits_each_playback() {
    let (state, _dir, _agent) = dev(&[]).await;
    let (t, d, unknown) = (rec_id(0x7), rec_id(0xd), rec_id(0));
    rec(&state, &t, "dev", "2026-11-23T10:00:00Z", "terminal", "dev-ssh").await;
    rec(&state, &d, "dev", "2026-11-23T10:00:01Z", "desktop", "dev-vnc").await;
    let app = crate::http::router(state.clone());
    let headers = h(&[("host", DEV_HOST)]);

    // The cast: its media type, its attachment, verified asciicast v2.
    let (status, hdrs, body) = raw(&app, &format!("/api/v1/recordings/{t}/cast"), &headers).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(hdrs["content-type"], "application/x-asciicast");
    assert_eq!(hdrs["content-disposition"], format!("attachment; filename=\"{t}.cast\""));
    assert_eq!(hdrs["cache-control"], "no-store");
    let text = String::from_utf8(body).unwrap();
    let head: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(head["version"], 2);
    assert!(text.contains(&format!("OUTPUT-OF-{t}")), "{text}");
    // The records: their media type, the summary first, the end marker last.
    for id in [t.as_str(), d.as_str()] {
        let (status, hdrs, body) = raw(&app, &format!("/api/v1/recordings/{id}/records"), &headers).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(hdrs["content-type"], crate::records::CONTENT);
        let n = u32::from_be_bytes(body[..4].try_into().unwrap()) as usize;
        let summary: Value = serde_json::from_slice(&body[4..4 + n]).unwrap();
        assert_eq!(summary["recording"], id.to_string());
        assert_eq!(summary["format"], 1);
        assert!(body.ends_with(&[0; 13]));
    }
    let (status, _, _) = raw(&app, &format!("/api/v1/recordings/{d}/records?from_ms=0"), &headers).await;
    assert_eq!(status, StatusCode::OK);

    // A desktop's cast is 400 naming the path's id.
    let a = call(&app, "GET", &format!("/api/v1/recordings/{d}/cast"), &headers, None).await;
    problem(&a, 400, "invalid_request", &[("path", "id")]);
    // The query comes before access and the kind: a bad from_ms on an unknown id is 400.
    for (uri, name) in [
        (format!("/api/v1/recordings/{t}/records?from_ms=x"), "from_ms"),
        (format!("/api/v1/recordings/{t}/records?from_ms=-1"), "from_ms"),
        (format!("/api/v1/recordings/{t}/records?from_ms=9007199254740992"), "from_ms"),
        (format!("/api/v1/recordings/{unknown}/records?from_ms=x"), "from_ms"),
        (format!("/api/v1/recordings/{t}/records?x=1"), "x"),
        (format!("/api/v1/recordings/{d}/cast?x=1"), "x"),
        (format!("/api/v1/recordings/{t}?x=1"), "x"),
    ] {
        let a = call(&app, "GET", &uri, &headers, None).await;
        problem(&a, 400, "invalid_request", &[("query", name)]);
    }
    for tail in ["", "/cast", "/records"] {
        let a = call(&app, "GET", &format!("/api/v1/recordings/{unknown}{tail}"), &headers, None).await;
        problem(&a, 404, "not_found", &[]);
    }

    // --dev's browser: a request from another site is refused; a tool's, without the header, isn't.
    for site in ["cross-site", "same-site"] {
        let a = call(&app, "GET", "/api/v1/recordings", &h(&[("host", DEV_HOST), ("sec-fetch-site", site)]), None).await;
        problem(&a, 403, "forbidden", &[]);
    }
    let a = call(&app, "GET", "/api/v1/recordings", &h(&[("host", DEV_HOST), SO]), None).await;
    ok(&a);

    // Each 200 is one recording.played with its format; no failure is.
    assert_eq!(
        played(&state, &t, 2).await,
        [("dev".to_owned(), "cast".to_owned()), ("dev".to_owned(), "records".to_owned())]
    );
    assert_eq!(
        played(&state, &d, 2).await,
        [("dev".to_owned(), "records".to_owned()), ("dev".to_owned(), "records".to_owned())]
    );
    assert!(played(&state, &unknown, 0).await.is_empty());
}

#[tokio::test]
async fn recording_lines_answer_a_live_terminal_and_refuse_the_rest() {
    let (state, _dir, _agent) = dev(&[]).await;
    let (live, ended, agent, desk) = (rec_id(1), rec_id(2), rec_id(3), rec_id(4));
    rec(&state, &live, "dev", "2026-11-23T10:00:00Z", "terminal", "dev-ssh").await;
    rec(&state, &ended, "dev", "2026-11-23T10:00:01Z", "terminal", "dev-ssh").await;
    rec(&state, &agent, "dev", "2026-11-23T10:00:02Z", "agent", "dev-ssh").await;
    rec(&state, &desk, "dev", "2026-11-23T10:00:03Z", "desktop", "dev-vnc").await;
    let pieces = live_history(&state, &live, "dev");
    live_history(&state, &agent, "dev");
    let app = crate::http::router(state.clone());
    let headers = h(&[("host", DEV_HOST)]);
    let lines = |id: &str, q: &str| {
        let (app, uri, headers) = (app.clone(), format!("/api/v1/recordings/{id}/lines{q}"), headers.clone());
        async move { call(&app, "GET", &uri, &headers, None).await }
    };

    // A live terminal's lines, rebuilt by its adapter.
    let got = lines(&live, "?first=1200&count=2").await;
    assert_eq!(
        ok(&got),
        &json!({"recording": live, "first": 1200, "count": 2, "lines": ["L1", "L2"], "complete": false})
    );
    assert!(pieces.load(std::sync::atomic::Ordering::SeqCst) >= 1);
    // The list says it is live.
    let list = call(&app, "GET", "/api/v1/recordings", &headers, None).await;
    let row = ok(&list)["items"].as_array().unwrap().iter().find(|i| i["id"] == live.as_str()).unwrap().clone();
    assert_eq!(row["state"], "live");

    // An agent's (live too), a desktop's and an ended session's: 409 history_unavailable.
    for id in [agent.as_str(), desk.as_str(), ended.as_str()] {
        let a = lines(id, "?first=0&count=1").await;
        problem(&a, 409, "history_unavailable", &[]);
    }
    let a = lines(&ended, "?first=0&count=1").await;
    assert_eq!(
        a.json["detail"],
        format!("session {ended} has ended: play its recording to see every line")
    );
    // The query's rules: 400 naming each.
    for (q, name) in [
        ("?first=0&count=0", "count"),
        ("?first=0&count=1001", "count"),
        ("?first=0", "count"),
        ("?count=1", "first"),
        ("?first=-1&count=1", "first"),
        ("?first=9007199254740992&count=1", "first"),
        ("?first=0&count=1&bogus=1", "bogus"),
        ("?first=0&first=0&count=1", "first"),
    ] {
        let a = lines(&live, q).await;
        problem(&a, 400, "invalid_request", &[("query", name)]);
    }
    let a = lines(&rec_id(0), "?first=0&count=1").await;
    problem(&a, 404, "not_found", &[]);
    // One playback, audited; no refusal is.
    assert_eq!(played(&state, &live, 1).await, [("dev".to_owned(), "lines".to_owned())]);
    assert!(played(&state, &ended, 0).await.is_empty());
    assert!(played(&state, &agent, 0).await.is_empty());
}

/// An embedder's backend (the dev principal, which `[embed]` lists) asks
/// for a playback grant for one recording; the grant reads that recording's records and cast from an
/// origin `[embed]` lists, with CORS, and nothing else: another recording is forbidden, another
/// operation and an unknown grant unauthenticated, and an unlisted origin gets no CORS at all.
#[tokio::test]
async fn a_playback_grant_reads_its_recording_alone_from_a_listed_origin() {
    const LISTED: &str = "http://localhost:8453";
    let (mut state, _dir, agent) = dev(&[]).await;
    let mut config = (*state.config).clone();
    config.targets.embed = Some(crate::config::Embed {
        origins: vec![LISTED.into()],
        principals: vec!["dev".into()],
    });
    state.config = std::sync::Arc::new(config);
    let (t, other, unknown) = (rec_id(0x71), rec_id(0x72), rec_id(0));
    rec(&state, &t, "dev", "2026-11-23T10:00:00Z", "terminal", "dev-ssh").await;
    rec(&state, &other, "dev", "2026-11-23T10:00:01Z", "terminal", "dev-ssh").await;
    let app = crate::http::router(state.clone());
    let mint = |body: Value| {
        let (app, headers) = (app.clone(), dpop(&agent, "POST", DEV_HOST, "/api/v1/embed/playback"));
        async move { call(&app, "POST", "/api/v1/embed/playback", &headers, Some(body.to_string())).await }
    };

    // The grant: for that recording, its URL under the API, for five minutes.
    let a = mint(json!({"recording": t})).await;
    let minted = ok(&a).clone();
    let grant = minted["grant"].as_str().unwrap().to_owned();
    assert_eq!(grant.len(), 43, "{minted}");
    assert_eq!(minted["recording"], t.as_str());
    assert_eq!(minted["url"], format!("https://{DEV_HOST}/api/v1/recordings/{t}"));
    let expires = salsa_control::store::parse_rfc3339(minted["expires_at"].as_str().unwrap()).unwrap();
    let left = expires - salsa_control::store::now();
    assert!((GRANT_TTL_S - 5..=GRANT_TTL_S).contains(&left), "{minted}");
    // Its refusals: the body's shape, and a recording the principal can't play.
    for body in [json!({}), json!({"recording": t, "x": 1}), json!({"recording": 1})] {
        assert_eq!(mint(body).await.status, StatusCode::BAD_REQUEST);
    }
    let a = mint(json!({"recording": unknown})).await;
    assert_eq!((a.status, a.json["error"]["code"].as_str()), (StatusCode::NOT_FOUND, Some("not_found")), "{a:?}");

    let auth = format!("{SCHEME} {grant}");
    let from = |origin: &str, auth: Option<&str>| {
        let mut headers = h(&[("host", DEV_HOST), ("origin", origin), ("sec-fetch-site", "cross-site")]);
        if let Some(auth) = auth {
            headers.push(("authorization", auth.to_owned()));
        }
        headers
    };
    let acao = |hdrs: &HeaderMap| hdrs.get("access-control-allow-origin").map(|v| v.to_str().unwrap().to_owned());
    let options = |path: String, origin: &'static str| {
        let app = app.clone();
        async move {
            let request = Request::builder()
                .method("OPTIONS")
                .uri(path)
                .header("host", DEV_HOST)
                .header("origin", origin)
                .header("access-control-request-method", "GET")
                .header("access-control-request-headers", "authorization")
                .body(Body::empty())
                .unwrap();
            app.oneshot(request).await.unwrap()
        }
    };

    // The preflight: the listed origin may GET with Authorization; another origin may not.
    for tail in ["records", "cast"] {
        let r = options(format!("/api/v1/recordings/{t}/{tail}"), LISTED).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        assert_eq!(acao(r.headers()).as_deref(), Some(LISTED));
        assert_eq!(r.headers()["access-control-allow-methods"], "GET");
        assert_eq!(r.headers()["access-control-allow-headers"], "authorization");
        for origin in ["https://evil.example", "http://localhost:8454"] {
            let r = options(format!("/api/v1/recordings/{t}/{tail}"), origin).await;
            assert_eq!(r.status(), StatusCode::FORBIDDEN);
            assert_eq!(acao(r.headers()), None);
        }
    }
    // Only the routes a grant reads have one.
    let r = options(format!("/api/v1/recordings/{t}"), LISTED).await;
    assert_eq!(acao(r.headers()), None);

    // From the listed origin, the grant reads its recording's records and cast, with CORS.
    let (status, hdrs, body) = raw(&app, &format!("/api/v1/recordings/{t}/records"), &from(LISTED, Some(&auth))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(acao(&hdrs).as_deref(), Some(LISTED));
    assert_eq!(hdrs["content-type"], crate::records::CONTENT);
    assert!(body.ends_with(&[0; 13]));
    let (status, hdrs, body) = raw(&app, &format!("/api/v1/recordings/{t}/cast"), &from(LISTED, Some(&auth))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(acao(&hdrs).as_deref(), Some(LISTED));
    assert!(String::from_utf8(body).unwrap().contains(&format!("OUTPUT-OF-{t}")));
    // A tool's request with no Origin reads it too: the grant is the credential.
    let (status, hdrs, _) = raw(&app, &format!("/api/v1/recordings/{t}/cast"), &h(&[("host", DEV_HOST), ("authorization", &auth)])).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(acao(&hdrs), None);

    // Another recording, with the same grant, is forbidden (and the page may read why).
    for tail in ["records", "cast"] {
        let uri = format!("/api/v1/recordings/{other}/{tail}");
        let (status, hdrs, body) = raw(&app, &uri, &from(LISTED, Some(&auth))).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{}", String::from_utf8_lossy(&body));
        assert_eq!(acao(&hdrs).as_deref(), Some(LISTED));
        let a = call(&app, "GET", &uri, &from(LISTED, Some(&auth)), None).await;
        problem(&a, 403, "forbidden", &[]);
        assert!(a.json["detail"].as_str().unwrap().contains("another recording"), "{a:?}");
    }
    // An unlisted origin, with the grant: refused, with no CORS header.
    for origin in ["https://evil.example", "http://localhost:8454", "null"] {
        let (status, hdrs, _) = raw(&app, &format!("/api/v1/recordings/{t}/records"), &from(origin, Some(&auth))).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{origin}");
        assert_eq!(acao(&hdrs), None, "{origin}");
    }
    // The listed origin with no grant (--dev's browser would be the dev user) is refused.
    let a = call(&app, "GET", &format!("/api/v1/recordings/{t}/records"), &from(LISTED, None), None).await;
    problem(&a, 403, "forbidden", &[]);
    // The listed origin reaches no other operation, grant or not.
    for path in [format!("/api/v1/recordings/{t}"), "/api/v1/recordings".to_owned(), "/api/v1/targets".to_owned()] {
        let (status, hdrs, _) = raw(&app, &path, &from(LISTED, Some(&auth))).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(acao(&hdrs), None, "{path}");
    }
    // Same-origin, a grant reaches no other operation, and an unknown one nothing.
    let a = call(&app, "GET", &format!("/api/v1/recordings/{t}"), &h(&[("host", DEV_HOST), ("authorization", &auth)]), None).await;
    problem(&a, 401, "unauthenticated", &[]);
    let forged = format!("{SCHEME} {}", "A".repeat(43));
    let a = call(&app, "GET", &format!("/api/v1/recordings/{t}/records"), &from(LISTED, Some(&forged)), None).await;
    problem(&a, 401, "unauthenticated", &[]);

    // Each read is the principal's playback, audited as every one is.
    assert_eq!(
        played(&state, &t, 3).await,
        [("dev".to_owned(), "records".to_owned()), ("dev".to_owned(), "cast".to_owned()), ("dev".to_owned(), "cast".to_owned())]
    );
    assert!(played(&state, &other, 0).await.is_empty());

    // A principal [embed] no longer lists: its grants read nothing, and it gets none.
    let mut config = (*state.config).clone();
    config.targets.embed.as_mut().unwrap().principals = vec!["portal".into()];
    state.config = std::sync::Arc::new(config);
    let app = crate::http::router(state.clone());
    let a = call(&app, "GET", &format!("/api/v1/recordings/{t}/records"), &from(LISTED, Some(&auth)), None).await;
    problem(&a, 401, "unauthenticated", &[]);
    let headers = dpop(&agent, "POST", DEV_HOST, "/api/v1/embed/playback");
    let a = call(&app, "POST", "/api/v1/embed/playback", &headers, Some(json!({"recording": t}).to_string())).await;
    assert_eq!(a.status, StatusCode::NOT_FOUND, "{a:?}");
}

/// With 50,000 recordings in the index, the list's first page, each filter and
/// a search read a page and one row from the store, in at most four store calls (the sign-in's
/// session, the caller's roles, the page, who each of its principals is), and open no recording's
/// file.
#[tokio::test]
async fn fifty_thousand_recordings_list_a_page_and_open_no_file() {
    use salsa_control::recordings::{RecordingEnd, RecordingRow};
    use std::sync::atomic::Ordering;
    let (state, _root, _sp) = login().await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (quinn, _) = signed_in(&state, "quinn", &["auditor"]).await;
    // The newest 60 are this node's, in its spool; the rest another node's, alice's every tenth.
    let mut ours = Vec::new();
    for n in 0..60usize {
        let id = rec_id(0x100000 + n as u32);
        let started = format!("2026-12-01T00:{:02}:{:02}Z", n / 60, n % 60);
        let principal = if n % 2 == 0 { alice_id.clone() } else { "u-other".to_owned() };
        rec(&state, &id, &principal, &started, "terminal", "dev-ssh").await;
        ours.push(id);
    }
    let rows: Vec<RecordingRow> = (0..50_000usize - 60)
        .map(|n| RecordingRow {
            id: rec_id(n as u32),
            node: "n2".into(),
            kind: ["terminal", "agent", "desktop"][n % 3].into(),
            target: format!("zz-{:04}", n % 5000),
            principal: if n % 10 == 0 { alice_id.clone() } else { format!("u-other{}", n % 7) },
            user: None,
            started_at: salsa_ipc::time::rfc3339(1_790_000_000 + (n / 2) as i64),
            end: Some(RecordingEnd { complete: true, duration_ms: 1000, bytes: 100 }),
        })
        .collect();
    state.db.run(move |s| s.put_recordings(&rows)).await.unwrap();
    let app = crate::http::router(state.clone());
    let opened = || crate::recording::OPENED.load(Ordering::Relaxed);
    let read = || crate::recordings_api::ROWS_READ.load(Ordering::Relaxed);
    let calls = || state.db.calls();
    // Each answer, with how many files it opened, rows it read and store calls it made.
    let list = |who: &(&'static str, String), q: &str| {
        let (app, headers, uri) = (app.clone(), browser(who), format!("/api/v1/recordings{q}"));
        let (opened0, read0, calls0) = (opened(), read(), calls());
        async move {
            let a = call(&app, "GET", &uri, &headers, None).await;
            (a, opened() - opened0, read() - read0, calls() - calls0)
        }
    };
    let by_alice = format!("?limit=50&principal={alice_id}");
    for (who, q, want) in [
        (&quinn, "?limit=50", 50),
        (&quinn, "?limit=50&target=zz-0042", 10),
        (&quinn, "?limit=50&kind=desktop", 50),
        (&quinn, by_alice.as_str(), 50),
        (&quinn, "?limit=50&since=2026-09-21T15:00:00Z&until=2026-09-21T16:00:00Z", 50),
        (&quinn, "?limit=50&q=zz-4999", 9),
        (&quinn, "?limit=50&q=alice%40example", 50),
        (&alice, "?limit=50", 50),
        (&alice, "?limit=50&kind=agent", 50),
    ] {
        let (a, opened, read, calls) = list(who, q).await;
        let page = ok(&a);
        assert_eq!(page["items"].as_array().unwrap().len(), want, "{q}");
        assert_eq!(opened, 0, "{q}: no recording's file is opened");
        assert!(read <= 51, "{q}: {read} rows read for a page of 50");
        // The sign-in's session, the caller's roles, the page, who its principals are.
        assert!(calls <= 4, "{q}: {calls} store calls");
    }
    // This node's are read from their rows, their files only looked at.
    let (a, ..) = list(&quinn, "?limit=3").await;
    let page = ok(&a);
    assert_eq!(items(page), [ours[59].as_str(), ours[58].as_str(), ours[57].as_str()]);
    assert_eq!(page["items"][0]["state"], "complete");
    assert_eq!(page["items"][0]["duration_ms"], 2500);
    assert_eq!(page["items"][0]["who"], "u-other");
    assert_eq!(page["items"][1]["who"], "alice@example.test");
    // Another node's, as its row says.
    let (a, ..) = list(&quinn, "?limit=1&target=zz-0042").await;
    assert_eq!(ok(&a)["items"][0]["bytes"], 100);
    assert_eq!(ok(&a)["items"][0]["state"], "complete");
}

/// A state directory from before the index, its spool holding a terminal
/// recording, a desktop one and one a crash cut short, is indexed at the start and lists them all,
/// the crashed one incomplete; a start again indexes nothing; one whose file was removed by hand is
/// listed `missing`, and its reads 404 to an auditor; another node's is listed, and opening it
/// here says which node has it; once that node is removed, it is listed `removed`, and opening it
/// says its node was removed.
#[tokio::test]
async fn a_spool_from_before_the_index_lists_at_the_start_and_a_removed_file_is_missing() {
    let (state, _root, _sp) = login().await;
    let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let (bob, _) = signed_in(&state, "bob", &["ops"]).await;
    let (quinn, _) = signed_in(&state, "quinn", &["auditor"]).await;
    let (t, d, crashed) = (rec_id(0x71), rec_id(0x72), rec_id(0x73));
    rec(&state, &t, &alice_id, "2026-11-20T10:00:00Z", "terminal", "dev-ssh").await;
    rec(&state, &d, &alice_id, "2026-11-21T10:00:00Z", "desktop", "ops-vnc").await;
    rec(&state, &crashed, &alice_id, "2026-11-22T10:00:00Z", "terminal", "dev-ssh").await;
    // The crash: the last segment half written.
    let path = spool_of(&state).join(format!("{crashed}.rec"));
    let bytes = std::fs::read(&path).unwrap();
    std::fs::write(&path, &bytes[..bytes.len() - 10]).unwrap();
    // From before the index: the terminal and desktop ones have no row. The crashed one has the
    // row its start wrote, this node's, never ended, and no session runs it.
    let (node, crashed_id, alice_principal) =
        (state.db.node().to_owned(), crashed.clone(), alice_id.clone());
    state
        .db
        .run(move |s| {
            s.execute_batch("DELETE FROM recordings")?;
            s.recording_started(&salsa_control::recordings::RecordingRow {
                id: crashed_id,
                node,
                kind: "terminal".into(),
                target: "dev-ssh".into(),
                principal: alice_principal,
                user: None,
                started_at: "2026-11-22T10:00:00Z".into(),
                end: None,
            })
        })
        .await
        .unwrap();
    let a = call(&crate::http::router(state.clone()), "GET", "/api/v1/recordings", &browser(&quinn), None).await;
    assert_eq!(items(ok(&a)), [crashed.as_str()], "before the start, the index has the crashed one alone");
    assert_eq!(ok(&a)["items"][0]["state"], "live", "its row hasn't ended");
    assert_eq!(crate::recording::catch_up(&state).await.unwrap(), 3);
    assert_eq!(crate::recording::catch_up(&state).await.unwrap(), 0, "once");
    let app = crate::http::router(state.clone());
    let get = |who: &(&'static str, String), uri: String| {
        let (app, headers) = (app.clone(), browser(who));
        async move { call(&app, "GET", &uri, &headers, None).await }
    };
    let a = get(&quinn, "/api/v1/recordings".into()).await;
    let all = ok(&a);
    assert_eq!(items(all), [crashed.as_str(), d.as_str(), t.as_str()]);
    let states: Vec<&str> = all["items"].as_array().unwrap().iter().map(|i| i["state"].as_str().unwrap()).collect();
    assert_eq!(states, ["incomplete", "complete", "complete"]);
    assert_eq!(all["items"][1]["kind"], "desktop");
    assert_eq!(all["items"][2]["who"], "alice@example.test");
    assert_eq!(all["items"][2]["duration_ms"], 2500);

    // Removed by hand: listed missing, the rest as they were; its reads say it isn't there.
    std::fs::remove_file(spool_of(&state).join(format!("{t}.rec"))).unwrap();
    let a = get(&quinn, "/api/v1/recordings".into()).await;
    let all = ok(&a);
    assert_eq!(items(all), [crashed.as_str(), d.as_str(), t.as_str()]);
    assert_eq!(all["items"][2]["state"], "missing");
    assert_eq!(all["items"][1]["state"], "complete");
    let a = get(&quinn, format!("/api/v1/recordings/{t}")).await;
    problem(&a, 404, "not_found", &[]);
    let a = get(&bob, format!("/api/v1/recordings/{t}")).await;
    problem(&a, 403, "forbidden", &[]);

    // Another node's: listed; opened here, it says which node has it, to whoever may play it.
    let other = rec_id(0x74);
    let row = salsa_control::recordings::RecordingRow {
        id: other.clone(),
        node: "node-2".into(),
        kind: "terminal".into(),
        target: "dev-ssh".into(),
        principal: alice_id.clone(),
        user: None,
        started_at: "2026-11-23T10:00:00Z".into(),
        end: Some(salsa_control::recordings::RecordingEnd { complete: true, duration_ms: 9000, bytes: 4321 }),
    };
    state.db.run(move |s| s.put_recording(&row)).await.unwrap();
    let a = get(&alice, "/api/v1/recordings?limit=1".into()).await;
    assert_eq!(items(ok(&a)), [other.as_str()]);
    assert_eq!(ok(&a)["items"][0]["state"], "complete");
    assert_eq!(ok(&a)["items"][0]["bytes"], 4321);
    for path in ["", "/cast", "/records"] {
        let a = get(&alice, format!("/api/v1/recordings/{other}{path}")).await;
        problem(&a, 503, "target_unavailable", &[]);
        assert!(a.json["detail"].as_str().unwrap().contains("is on node node-2"), "{path}: {a:?}");
        let a = get(&bob, format!("/api/v1/recordings/{other}{path}")).await;
        problem(&a, 403, "forbidden", &[]);
    }
    assert_eq!(crate::recording::recording_elsewhere(&state, &other).await.as_deref(), Some("node-2"));

    // Its node removed (salsa node remove), and its file with it: listed `removed`, its size as
    // its row has it; opened here, it says so to whoever may play it, and isn't carried to the
    // node.
    state
        .db
        .run(|s| {
            s.execute_batch(
                "INSERT INTO removed_nodes (id, name, kid, removed_at) VALUES ('dir-2', 'node-2', '', 1796000000000)",
            )
        })
        .await
        .unwrap();
    let a = get(&alice, "/api/v1/recordings?limit=1".into()).await;
    assert_eq!(ok(&a)["items"][0]["state"], "removed");
    assert_eq!(ok(&a)["items"][0]["bytes"], 4321);
    assert_eq!(crate::recording::recording_elsewhere(&state, &other).await, None);
    for path in ["", "/cast", "/records"] {
        let a = get(&alice, format!("/api/v1/recordings/{other}{path}")).await;
        problem(&a, 404, "not_found", &[]);
        let detail = a.json["detail"].as_str().unwrap();
        assert!(detail.contains("was on node node-2, which was removed"), "{path}: {a:?}");
        let a = get(&bob, format!("/api/v1/recordings/{other}{path}")).await;
        problem(&a, 403, "forbidden", &[]);
    }
}

/// The start's catch-up doesn't hold the edge's readiness up: a spool it can't index within its
/// wait goes on being indexed while the edge serves. And a store that fails (the index unreadable,
/// then unwritable, as a busy store is) is tried again until it answers, not given up at its first
/// error.
#[tokio::test]
async fn the_start_s_catch_up_serves_on_and_tries_a_failing_store_again() {
    let (state, _root, _sp) = login().await;
    let (quinn, _) = signed_in(&state, "quinn", &["auditor"]).await;
    let (_, alice_id) = signed_in(&state, "alice", &["ops"]).await;
    let ids = [rec_id(0x81), rec_id(0x82), rec_id(0x83)];
    for (i, id) in ids.iter().enumerate() {
        rec(&state, id, &alice_id, &format!("2026-11-2{i}T10:00:00Z"), "terminal", "dev-ssh").await;
    }
    let sql = |q: &'static str| {
        let db = state.db.clone();
        async move { db.run(move |s| s.execute_batch(q)).await.unwrap() }
    };
    // From before the index; and a store that refuses every write of a row, whose index can't be
    // read either.
    sql("DELETE FROM recordings;
         CREATE TRIGGER refuse_rows BEFORE INSERT ON recordings BEGIN SELECT RAISE(ABORT, 'busy'); END;
         ALTER TABLE recordings RENAME TO recordings_away;")
    .await;
    let wait = std::time::Duration::from_millis(200);
    let t0 = std::time::Instant::now();
    assert_eq!(crate::recording::catch_up_at_start(&state, wait).await, None, "it goes on");
    assert!(t0.elapsed() < std::time::Duration::from_secs(2), "the start waited {:?}", t0.elapsed());

    // The index readable again, its rows still refused: tried again, and nothing listed yet.
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    sql("ALTER TABLE recordings_away RENAME TO recordings;").await;
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let app = crate::http::router(state.clone());
    let a = call(&app, "GET", "/api/v1/recordings", &browser(&quinn), None).await;
    assert_eq!(items(ok(&a)), Vec::<String>::new());

    // The store answers: every recording is listed, without another start.
    sql("DROP TRIGGER refuse_rows;").await;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let a = call(&app, "GET", "/api/v1/recordings", &browser(&quinn), None).await;
        if items(ok(&a)).len() == 3 {
            let mut want: Vec<&str> = ids.iter().map(String::as_str).collect();
            want.reverse();
            assert_eq!(items(ok(&a)), want);
            break;
        }
        assert!(std::time::Instant::now() < deadline, "not indexed: {a:?}");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}
