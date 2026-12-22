//! The authorization server and the agents' tokens across the nodes of one
//! instance. Each node is an edge of its own (its memory, its keys) on the one store, as
//! `just dev-cluster`'s are; each request goes to another node, as a load balancer may send it.

use axum::http::StatusCode;
use salsa_devkit::agent::{ath, proof, random_jti};
use serde_json::json;

use super::connector_tests::minted;
use super::hosted_tests::{
    allow, authorize, client, code_form, code_of, consent_api, mcp, query, request_id, token, user,
};
use super::tests::{LOGIN_HOST, TokenRequest, login_node, login_state, now, send};

const HB: &str = "https://app-b.example/cb";

/// Three nodes of one instance: the first is [`login_state`]'s (ops-box, lab-box, the principal
/// ci), and its principal's key and id.
async fn three(
    dir: &std::path::Path,
) -> ([crate::AppState; 3], salsa_devkit::ticket::PopKey, String) {
    let (one, key, sp) = login_state(&dir.join("1")).await;
    let store = one.identity.store.file().unwrap().to_path_buf();
    let two = login_node(&dir.join("2"), &store, "n2").await;
    let three = login_node(&dir.join("3"), &store, "n3").await;
    ([one, two, three], key, sp)
}

/// An MCP host's authorization: held at node 1, read at node 2, decided at node 3; its code
/// exchanged at node 1 and refused again at node 2; its client token taken at node 2, refreshed
/// at node 3. A connector token made through node 1 is taken at node 3.
#[tokio::test]
async fn an_authorization_and_its_tokens_cross_the_nodes() {
    let dir = tempfile::tempdir().unwrap();
    let ([one, two, three], _, _) = three(dir.path()).await;
    let (alice, _) = user(&one, "alice", &["ops"]).await;
    client(&one, "app-b", "App B", &[HB]).await;
    let [a1, a2, a3] = [one, two, three].map(crate::http::router);

    let id = request_id(&authorize(&a1, &query("app-b", HB, &[])).await);
    let read = consent_api(&a2, &alice, &id, None).await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);
    assert_eq!(read.json()["state"], "consent", "{}", read.body);
    // Read again at node 3: the same answer, bound to alice.
    let again = consent_api(&a3, &alice, &id, None).await;
    assert_eq!(again.json(), read.json());
    let decided = consent_api(&a3, &alice, &id, allow()).await;
    assert_eq!(decided.status, StatusCode::OK, "{}", decided.body);
    // Decided once: a second decision, at another node, finds no request.
    let twice = consent_api(&a1, &alice, &id, allow()).await;
    assert_eq!(twice.status, StatusCode::NOT_FOUND, "{}", twice.body);
    let code = code_of(decided.json()["location"].as_str().unwrap(), HB);

    let answer = token(&a1, &code_form(&code, "app-b", HB), &[]).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let access = answer.json()["access_token"].as_str().unwrap().to_owned();
    let refresh = answer.json()["refresh_token"].as_str().unwrap().to_owned();
    let bearer = format!("Bearer {access}");
    let answer = mcp(&a2, &[&bearer], "tools/list", json!({})).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);

    let form = [
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh.as_str()),
        ("client_id", "app-b"),
    ];
    let refreshed = token(&a3, &form, &[]).await;
    assert_eq!(refreshed.status, StatusCode::OK, "{}", refreshed.body);
    let bearer = format!(
        "Bearer {}",
        refreshed.json()["access_token"].as_str().unwrap()
    );
    let answer = mcp(&a1, &[&bearer], "tools/list", json!({})).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);

    // The code again, at node 2: a replay, which ends the grant on every node.
    let replayed = token(&a2, &code_form(&code, "app-b", HB), &[]).await;
    assert_eq!(
        replayed.status,
        StatusCode::BAD_REQUEST,
        "{}",
        replayed.body
    );
    assert_eq!(
        replayed.json()["error"],
        "invalid_grant",
        "{}",
        replayed.body
    );
    let answer = mcp(&a3, &[&bearer], "tools/list", json!({})).await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{}", answer.body);

    // A connector token made through node 1 drives node 3's /mcp.
    let (connector, _) = minted(&a1, &alice, "nightly", &["shell_run"], &["ops-box"]).await;
    let answer = mcp(
        &a3,
        &[&format!("Bearer {connector}")],
        "tools/list",
        json!({}),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
}

/// A service principal's DPoP token made at node 1 is taken at node 2; its proof sent again to
/// node 3 is a replay; its client assertion sent again to node 2 is one too.
#[tokio::test]
async fn a_dpop_token_is_taken_anywhere_and_a_proof_once() {
    let dir = tempfile::tempdir().unwrap();
    let ([one, two, three], key, _) = three(dir.path()).await;
    let [a1, a2, a3] = [one, two, three].map(crate::http::router);

    let request = TokenRequest::new(LOGIN_HOST, "ci", &key);
    let once = request.assertion();
    let mut first = TokenRequest::new(LOGIN_HOST, "ci", &key);
    first.assertion = Some(once.clone());
    let answer = first.send(&a1).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let access = answer.json()["access_token"].as_str().unwrap().to_owned();
    let mut replayed = TokenRequest::new(LOGIN_HOST, "ci", &key);
    replayed.assertion = Some(once);
    let answer = replayed.send(&a2).await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{}", answer.body);
    assert_eq!(answer.json()["error"], "invalid_client", "{}", answer.body);

    let url = format!("https://{LOGIN_HOST}/api/v1/sessions");
    let auth = format!("DPoP {access}");
    let p = proof(&key, "GET", &url, now(), &random_jti(), Some(&ath(&access)));
    let get = |app: &axum::Router, p: &str| {
        let (app, auth, p) = (app.clone(), auth.clone(), p.to_owned());
        async move {
            send(
                &app,
                "GET",
                "/api/v1/sessions",
                &[("host", LOGIN_HOST), ("authorization", &auth), ("dpop", &p)],
                b"",
            )
            .await
        }
    };
    let answer = get(&a2, &p).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let answer = get(&a3, &p).await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{}", answer.body);
    let www = answer.headers["www-authenticate"].to_str().unwrap();
    assert!(www.contains("invalid_dpop_proof"), "{www}");
    // A fresh proof at node 3: taken.
    let fresh = proof(&key, "GET", &url, now(), &random_jti(), Some(&ath(&access)));
    let answer = get(&a3, &fresh).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
}

/// An embed playback grant, a Teams link code and a held call's `requestState`, each made at one
/// node, read at another; a link code is used once, at any node.
#[tokio::test]
async fn grants_link_codes_and_request_states_cross_the_nodes() {
    let dir = tempfile::tempdir().unwrap();
    let ([one, two, three], _, _) = three(dir.path()).await;
    // Each node's sealing key, as its start takes it from its keys process: the instance's.
    for node in [&one, &two, &three] {
        let key = node.keys.edge_key().await.unwrap();
        assert!(node.sealer.set_key(key.expose()));
    }

    let grant = crate::embed::playback::Grant {
        principal: salsa_control::Principal::Service("sp-0123456789abcdef01234567".into()),
        recording: "s-1".into(),
    };
    let (secret, _) = one.grants.issue(grant.clone()).unwrap();
    assert_eq!(two.grants.find(&secret), Some(grant.clone()));
    assert_eq!(
        three.grants.find(&secret),
        Some(grant),
        "a grant reads until it ends"
    );
    assert_eq!(
        two.file_grants.find(&secret),
        None,
        "a playback grant isn't a file grant"
    );

    let code = one.teams.codes.code("u-a");
    // The store can't be searched for a code of 40 bits: no row is found by its SHA-256, and the
    // person's row doesn't hold it in the clear.
    let sha =
        |text: &str| -> [u8; 32] { <sha2::Sha256 as sha2::Digest>::digest(text.as_bytes()).into() };
    let (by_sha, waiting) = {
        let (code_sha, person_sha) = (sha(&code.code), sha("u-a"));
        one.db
            .run(move |s| {
                Ok((
                    s.held_get("teams-code", &code_sha)?,
                    s.held_get("teams-waiting", &person_sha)?,
                ))
            })
            .await
            .unwrap()
    };
    assert_eq!(by_sha, None);
    let (body, _) = waiting.expect("the person's code is held");
    assert!(
        !body
            .windows(code.code.len())
            .any(|w| w == code.code.as_bytes()),
        "a link code is sealed in the store"
    );
    assert_eq!(two.teams.codes.waiting("u-a"), Some(code.clone()));
    assert_eq!(three.teams.codes.redeem(&code.code), Some("u-a".into()));
    assert_eq!(one.teams.codes.redeem(&code.code), None, "used once");
    assert_eq!(two.teams.codes.waiting("u-a"), None);
    let replaced = two.teams.codes.code("u-b");
    let next = three.teams.codes.code("u-b");
    assert_eq!(
        one.teams.codes.redeem(&replaced.code),
        None,
        "replaced at another node"
    );
    assert_eq!(one.teams.codes.redeem(&next.code), Some("u-b".into()));

    let call = crate::approvals::Binding {
        principal: "sp-0123456789abcdef01234567".into(),
        run: "r-1".into(),
        handle: "h-1".into(),
        tool: "shell_run",
        args: "ab".repeat(32),
    };
    let exp = salsa_control::store::now_ms() + 60_000;
    let plain = crate::mcp::state::Plain::new("a-1", &call, exp, crate::mcp::state::Mode::Url);
    let sealed = one.sealer.seal(&plain);
    let now = salsa_control::store::now_ms();
    assert_eq!(two.sealer.open(&json!(sealed), &call, now), Ok(plain));
}

/// What a restart of a node keeps, as the operator's guide ("Tokens") and the API reference's
/// embed grants say: a service principal's DPoP token and an embed playback grant that node 2
/// made are taken by node 2 started again in its place, on signing keys of its own. A restart ends
/// neither; removing the principal, or the grant's five minutes, does.
#[tokio::test]
async fn a_restarted_node_takes_the_tokens_and_grants_it_made() {
    let dir = tempfile::tempdir().unwrap();
    let ([one, two, three], key, _) = three(dir.path()).await;
    let store = one.identity.store.file().unwrap().to_path_buf();
    drop((one, three));
    let key2 = two.keys.edge_key().await.unwrap();
    assert!(two.sealer.set_key(key2.expose()));
    let grant = crate::embed::playback::Grant {
        principal: salsa_control::Principal::Service("sp-0123456789abcdef01234567".into()),
        recording: "s-1".into(),
    };
    let (secret, _) = two.grants.issue(grant.clone()).unwrap();
    let answer = TokenRequest::new(LOGIN_HOST, "ci", &key)
        .send(&crate::http::router(two.clone()))
        .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let access = answer.json()["access_token"].as_str().unwrap().to_owned();
    drop(two);

    let again = login_node(&dir.path().join("2"), &store, "n2").await;
    let key2 = again.keys.edge_key().await.unwrap();
    assert!(again.sealer.set_key(key2.expose()));
    assert_eq!(
        again.grants.find(&secret),
        Some(grant),
        "a grant outlives a restart"
    );
    let url = format!("https://{LOGIN_HOST}/api/v1/sessions");
    let p = proof(&key, "GET", &url, now(), &random_jti(), Some(&ath(&access)));
    let answer = send(
        &crate::http::router(again),
        "GET",
        "/api/v1/sessions",
        &[
            ("host", LOGIN_HOST),
            ("authorization", &format!("DPoP {access}")),
            ("dpop", &p),
        ],
        b"",
    )
    .await;
    assert_eq!(
        answer.status,
        StatusCode::OK,
        "a token outlives a restart of the node that made it: {}",
        answer.body
    );
}
