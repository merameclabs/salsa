//! `POST /mcp` for clients of an older MCP ([`crate::mcp::older`]), in process and in login mode:
//! the handshake, what each request gets, whose token is taken, and where a call goes when
//! another node holds its session.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::connector_tests::minted;
use super::hosted_tests::{tool_result, user};
use super::tests::{Answer, LOGIN_HOST, furnish, login_config, login_state, send};
use crate::AppState;

/// What `app` answers `body` with `authorization`, from a client whose `MCP-Protocol-Version` is
/// `version`, if it sends one.
async fn older(app: &Router, version: Option<&str>, authorization: &str, body: &Value) -> Answer {
    let mut headers = vec![
        ("host", LOGIN_HOST),
        ("content-type", "application/json"),
        ("accept", "text/event-stream, application/json"),
        ("authorization", authorization),
    ];
    headers.extend(version.map(|v| ("mcp-protocol-version", v)));
    send(app, "POST", "/mcp", &headers, body.to_string().as_bytes()).await
}

fn rpc(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params})
}

/// VS Code's `initialize`, asking for `version`.
fn initialize(version: &str) -> Value {
    rpc(
        "initialize",
        json!({"protocolVersion": version,
            "capabilities": {"roots": {}, "elicitation": {"form": {}, "url": {}},
                "extensions": {"io.modelcontextprotocol/ui": {"mimeTypes": ["text/html;profile=mcp-app"]}}},
            "clientInfo": {"name": "Visual Studio Code", "version": "1.142.0"}}),
    )
}

/// The handshake is answered with nothing kept; the tools are the token's; a result has none of
/// the members 2026-07-28 added; and what the client says it can do changes nothing.
#[tokio::test]
async fn an_older_client_is_served_its_tools() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _, _) = login_state(dir.path()).await;
    let (alice, _) = user(&state, "alice", &["ops"]).await;
    let app = crate::http::router(state.clone());
    let (token, _) = minted(&app, &alice, "code", &["shell_run"], &["ops-box"]).await;
    let bearer = format!("Bearer {token}");

    for (asked, answered) in [
        ("2025-11-25", "2025-11-25"),
        ("2025-06-18", "2025-06-18"),
        ("2024-11-05", "2025-11-25"),
        ("2027-01-01", "2025-11-25"),
    ] {
        let answer = older(&app, None, &bearer, &initialize(asked)).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
        assert!(!answer.headers.contains_key("mcp-session-id"));
        let result = &answer.json()["result"];
        assert_eq!(result["protocolVersion"], answered, "{asked}");
        assert_eq!(result["capabilities"], json!({"tools": {}}));
        assert_eq!(result["serverInfo"]["name"], "salsa");
        assert!(
            result["instructions"]
                .as_str()
                .unwrap()
                .contains("session_open")
        );
    }
    let v = Some("2025-11-25");
    let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    assert_eq!(
        older(&app, v, &bearer, &note).await.status,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        older(&app, v, &bearer, &rpc("ping", json!({})))
            .await
            .json()["result"],
        json!({})
    );

    // Its tools, with no params too, and none of the live view's however it asks.
    let ui = json!({"_meta": {"io.modelcontextprotocol/clientCapabilities":
        {"extensions": {"io.modelcontextprotocol/ui": {"mimeTypes": ["text/html;profile=mcp-app"]}}}}});
    for list in [
        json!({"jsonrpc": "2.0", "id": 7, "method": "tools/list"}),
        rpc("tools/list", ui),
    ] {
        let answer = older(&app, v, &bearer, &list).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
        let result = &answer.json()["result"];
        let names: Vec<_> = result["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| &t["name"])
            .collect();
        assert_eq!(names, ["session_open", "session_close", "shell_run"]);
        for member in ["resultType", "ttlMs", "cacheScope"] {
            assert!(result.get(member).is_none(), "{member}");
        }
    }

    // A call: its error is the tool's, its progress a stream, and the answer the same in it.
    let call = |meta: Value| {
        rpc(
            "tools/call",
            json!({"name": "session_open", "_meta": meta,
            "arguments": {"target": "lab-box", "open_key": "k"}}),
        )
    };
    let answer = older(&app, v, &bearer, &call(json!({}))).await;
    let result = &answer.json()["result"];
    assert!(result.get("structuredContent").is_none(), "{result}");
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("error code=not_found ") && text.contains("ops-box (ssh)"));
    let asks = json!({"salsa/structuredContent": true});
    let answer = older(&app, v, &bearer, &call(asks.clone())).await;
    let (failed, said) = tool_result(&answer);
    assert!(failed && said["code"] == "not_found", "{said}");
    assert!(
        said["message"].as_str().unwrap().contains("ops-box (ssh)"),
        "{said}"
    );
    assert!(answer.json()["result"].get("resultType").is_none());
    let mut asks_and_waits = asks;
    asks_and_waits["progressToken"] = json!(1);
    let streamed = older(&app, v, &bearer, &call(asks_and_waits)).await;
    assert!(streamed.body.starts_with("data: "), "{}", streamed.body);
    assert!(streamed.body.contains("ops-box (ssh)") && !streamed.body.contains("resultType"));

    // What it isn't served: under 200, since a 404 says to it that its session ended.
    for (method, says) in [
        ("resources/list", "isn't served"),
        ("server/discover", "isn't served"),
        ("tools/call", "params.name"),
    ] {
        let answer = older(&app, v, &bearer, &rpc(method, json!({}))).await;
        assert_eq!(answer.status, StatusCode::OK, "{method}");
        let error = answer.json()["error"]["message"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(error.contains(says), "{method}: {error}");
    }
    let get = send(
        &app,
        "GET",
        "/mcp",
        &[("host", LOGIN_HOST), ("authorization", &bearer)],
        b"",
    )
    .await;
    assert_eq!(get.status, StatusCode::METHOD_NOT_ALLOWED);
    // VS Code sends no version after the handshake either: served as any older client. One that
    // names 2026-07-28 in its body and not in the header isn't one.
    let answer = older(&app, None, &bearer, &rpc("tools/list", json!({}))).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    assert_eq!(
        answer.json()["result"]["tools"].as_array().unwrap().len(),
        3
    );
    let now = json!({"_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {}}});
    let answer = older(&app, None, &bearer, &rpc("tools/list", now)).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert!(
        answer.body.contains("the version that params._meta names"),
        "{}",
        answer.body
    );
}

/// No token and a bad one are refused before a byte of the body is read.
#[tokio::test]
async fn an_older_client_s_token_comes_before_its_body() {
    let dir = tempfile::tempdir().unwrap();
    let (state, _, _) = login_state(dir.path()).await;
    let app = crate::http::router(state.clone());
    let unknown = format!("Bearer salsa_ct_{}", "A".repeat(43));
    for (authorization, status) in [
        (None, StatusCode::UNAUTHORIZED),
        (Some(unknown.as_str()), StatusCode::UNAUTHORIZED),
        (Some("Bearer not-a-token"), StatusCode::UNAUTHORIZED),
        (Some("DPoP x"), StatusCode::UNAUTHORIZED),
    ] {
        let read = Arc::new(AtomicBool::new(false));
        let seen = read.clone();
        let body = Body::from_stream(futures_util::stream::once(async move {
            seen.store(true, Ordering::SeqCst);
            Ok::<_, std::io::Error>(Bytes::from_static(b"{}"))
        }));
        let mut request = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header("host", LOGIN_HOST)
            .header("mcp-protocol-version", "2025-06-18");
        if let Some(authorization) = authorization {
            request = request.header("authorization", authorization);
        }
        let answer = app
            .clone()
            .oneshot(request.body(body).unwrap())
            .await
            .unwrap();
        assert_eq!(answer.status(), status, "{authorization:?}");
        assert!(
            !read.load(Ordering::SeqCst),
            "{authorization:?}: its body was read"
        );
    }
}

/// A DPoP-bound token is refused to an older client, with what to run instead; and a body that
/// names its version is 2026-07-28's, refused as it always was when its header isn't that one.
#[tokio::test]
async fn an_older_client_has_no_dpop_bound_token() {
    let dir = tempfile::tempdir().unwrap();
    let config = crate::EdgeConfig {
        state_dir: dir.path().join("state"),
        dev: true,
        ..crate::EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let mut state = crate::test_state(config, supervisor).await;
    let _ = state.public.set(format!("https://{LOGIN_HOST}"));
    let agent = super::testing::TestAgent::dev(&mut state);
    let app = crate::http::router(state.clone());
    let named = |version: &str| {
        rpc(
            "tools/list",
            json!({"_meta": {"io.modelcontextprotocol/protocolVersion": version,
                "io.modelcontextprotocol/clientCapabilities": {}}}),
        )
    };
    let instead = "salsa mcp --agent-file FILE";
    for (version, body, code, says) in [
        (
            Some("2025-11-25"),
            rpc("tools/list", json!({})),
            -32600,
            instead,
        ),
        (None, initialize("2025-11-25"), -32600, instead),
        (
            Some("2025-11-25"),
            named("2026-07-28"),
            -32020,
            "differs from params._meta",
        ),
        (
            Some("2025-11-25"),
            named("2025-11-25"),
            -32022,
            "isn't supported",
        ),
        (None, named("2026-07-28"), -32020, "is missing"),
    ] {
        let credentials = agent.headers("POST", LOGIN_HOST, "/mcp");
        let mut headers = vec![("host", LOGIN_HOST), ("content-type", "application/json")];
        headers.extend(
            credentials
                .iter()
                .map(|(name, value)| (*name, value.as_str())),
        );
        headers.extend(version.map(|v| ("mcp-protocol-version", v)));
        let answer = send(&app, "POST", "/mcp", &headers, body.to_string().as_bytes()).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.body);
        let error = &answer.json()["error"];
        assert_eq!(error["code"], code, "{version:?} {body}: {error}");
        assert!(error["message"].as_str().unwrap().contains(says), "{error}");
    }
}

/// Node `i` in login mode, serving, on the store of `dir`'s node 1.
async fn login_node(dir: &std::path::Path, i: usize) -> AppState {
    let root = dir.join(i.to_string());
    let store = dir.join("1/state").join(salsa_control::store::DB_FILE);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut config = login_config(&root);
    config.listen = listener.local_addr().unwrap();
    config.targets.store.location = Some(salsa_control::store::Location::File(store));
    config.targets.node.name = Some(format!("n{i}"));
    // As many calls as the test makes that count: one counted on both nodes is one too many.
    config.targets.limits.calls_per_minute = 4;
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let keys = crate::keys::in_process_at(&root.join("keys-dir")).await;
    let mut state = crate::test_state_with(config, supervisor, keys).await;
    let nodes = crate::relay_tests::Nodes(state.db.clone());
    state.relay = Arc::new(crate::relay::Relay::new(Some(Arc::new(nodes))).unwrap());
    let edge = crate::Edge::with_state(state.clone(), listener, None)
        .await
        .unwrap();
    tokio::spawn(edge.serve(std::future::pending()));
    state
}

/// An older client's call that reaches another node than its session's is carried there, once its
/// token is checked, by the tool and the handle in its body: that node answers it, and it is
/// counted and decided once. A refused token is carried nowhere.
#[tokio::test]
async fn an_older_client_s_call_is_carried_by_its_body() {
    let dir = tempfile::tempdir().unwrap();
    let n1 = login_node(dir.path(), 1).await;
    let n2 = login_node(dir.path(), 2).await;
    furnish(&n1).await;
    for n in [&n1, &n2] {
        n.limits.set_others_up(1);
    }
    let (alice, alice_id) = user(&n1, "alice", &["ops"]).await;
    let app = crate::http::router(n2.clone());
    let (token, _) = minted(&app, &alice, "code", &["shell_run"], &["ops-box"]).await;
    let bearer = format!("Bearer {token}");
    let handle = "sh-0123456789abcdef01234567";
    let place = salsa_control::nodes::AgentPlace {
        handle: handle.into(),
        principal: alice_id,
        run: String::new(),
        open_key: Some("k".into()),
        target: "ops-box".into(),
        idle_ttl_ms: 600_000,
        created: 1,
    };
    n1.db.run(move |s| s.place_agent(&place)).await.unwrap();

    let run = |handle: &str| {
        rpc(
            "tools/call",
            json!({"name": "shell_run",
            "arguments": {"handle": handle, "command": "true"}}),
        )
    };
    let open = rpc(
        "tools/call",
        json!({"name": "session_open",
        "arguments": {"target": "ops-box", "open_key": "k"}}),
    );
    let v = Some("2025-11-25");
    let elsewhere = run("sh-ffffffffffffffffffffffff");
    let (good, bad) = (bearer.as_str(), "Bearer not-a-token");
    for (what, version, authorization, body, status, carried) in [
        ("a call", v, good, &run(handle), StatusCode::OK, 1),
        (
            "a call with no version",
            None,
            good,
            &run(handle),
            StatusCode::OK,
            1,
        ),
        ("an open", v, good, &open, StatusCode::OK, 1),
        (
            "a call no node holds",
            v,
            good,
            &elsewhere,
            StatusCode::OK,
            0,
        ),
        (
            "a refused token",
            v,
            bad,
            &run(handle),
            StatusCode::UNAUTHORIZED,
            0,
        ),
    ] {
        let (logs, _guard) = crate::testlog::Logs::capture();
        let answer = older(&app, version, authorization, body).await;
        assert_eq!(answer.status, status, "{what}: {}", answer.body);
        let text = logs.text();
        let times = text
            .matches("carrying an MCP call to its session's node")
            .count();
        assert_eq!(times, carried, "{what}: {text}");
        // Each node that takes the request in says so: this one, and the one it is carried to.
        assert_eq!(
            text.matches("mcp request").count(),
            1 + carried,
            "{what}: {text}"
        );
        if status == StatusCode::OK {
            let result = &answer.json()["result"];
            assert!(
                result.is_object() && result.get("resultType").is_none(),
                "{what}: {result}"
            );
            assert!(!answer.body.contains("rate_limited"), "{what}: {result}");
        }
    }
    // The open is the one call that gets as far as the policy.
    for n in [&n1, &n2] {
        n.audit.written().await;
    }
    let entries = n1.db.run(|s| s.audit_entries(0)).await.unwrap();
    let decided: Vec<_> = entries
        .iter()
        .filter(|e| e.action == "policy.decided")
        .map(|e| e.subject.as_str())
        .collect();
    assert_eq!(decided, ["ops-box"]);
}
