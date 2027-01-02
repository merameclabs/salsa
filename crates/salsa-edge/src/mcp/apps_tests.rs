//! MCP Apps on the server: the UI client test, what discover,
//! `tools/list` and `resources/*` offer each client, the live view resource and its AUTHORITY,
//! `live_view_ticket`, the embed's `lease`, and the app-only tools' definitions.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{HeaderMap, StatusCode};
use http_body_util::BodyExt;
use salsa_control::Principal;
use salsa_proto::control::LeaseState;
use serde_json::{Value, json};

use super::tools::{self, Ctx, Reply};
use super::*;
use crate::AppState;
use crate::desktop_mcp_tests::{ok, refused};
use crate::lease::Op;

const DEV_HOST: &str = "127.0.0.1:8443";
/// A service principal: its sessions are in no page.
const SP: &str = "sp-0123456789abcdef01234567";
const HTML: &str = "<!doctype html><title>live view</title><script type=\"module\">1</script>";

fn ui_caps() -> Value {
    json!({"extensions": {"io.modelcontextprotocol/ui": {"mimeTypes": ["text/html;profile=mcp-app"]}}})
}

/// `--dev` with dev-ssh and desk, whose web root has the live view when `html` is given.
async fn dev_state(dir: &std::path::Path, html: Option<&str>) -> AppState {
    if let Some(html) = html {
        std::fs::create_dir_all(dir.join("mcp-app")).unwrap();
        std::fs::write(dir.join("mcp-app/live-view.html"), html).unwrap();
    }
    let config = crate::EdgeConfig {
        web_root: Some(dir.to_path_buf()),
        state_dir: dir.join("state"),
        dev: true,
        listen: "127.0.0.1:8443".parse().unwrap(),
        ..crate::EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let state = crate::test_state(config, supervisor).await;
    let _ = state.public.set(format!("https://{DEV_HOST}"));
    state
}

/// One JSON-RPC request through `dispatch`, as a client declaring `caps`, with `Host: host`: the
/// HTTP status and the response message.
async fn rpc(
    state: &AppState,
    principal: Principal,
    caps: &Value,
    host: &str,
    method: &str,
    params: Value,
) -> (StatusCode, Value) {
    rpc_with(
        state,
        principal,
        caps,
        method,
        params,
        &[("host", Some(host))],
    )
    .await
}

/// [`rpc`], with `changes` to the headers a well-formed request has.
async fn rpc_with(
    state: &AppState,
    principal: Principal,
    caps: &Value,
    method: &str,
    mut params: Value,
    changes: &[(&str, Option<&str>)],
) -> (StatusCode, Value) {
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": VERSION,
        "io.modelcontextprotocol/clientCapabilities": caps,
    });
    let request = Request {
        id: json!(1),
        method: method.to_owned(),
        params,
    };
    let headers = super::tests::headers(&request, changes);
    match dispatch(state.clone(), principal, &headers, request, false) {
        Ok(Answer::Result(result)) => (StatusCode::OK, rpc_result(json!(1), result)),
        Ok(Answer::Call(call)) => {
            // Boxed: a test's body awaits many of these, and a debug build keeps each call's
            // future in its stack frame, which overflowed the test thread's 2 MiB.
            let response = Box::pin(call.respond(json!(1), None)).await;
            let status = response.status();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            (status, serde_json::from_slice(&body).unwrap())
        }
        Err(e) => (e.status, e.body(Some(&json!(1)))),
    }
}

/// An MCP call as `principal`: its whole result.
async fn call(state: &AppState, principal: Principal, tool: &'static str, args: Value) -> Value {
    let ctx = Ctx {
        state: state.clone(),
        principal,
        cap: tools::MAX_WAIT,
        tracker: Arc::new(Mutex::new(tools::Track::default())),
        opened: None,
        call: None,
        elicit: None,
        retry: confirm::Retry::default(),
        authority: DEV_HOST.into(),
        metered: true,
    };
    match tools::call(&ctx, tool, args.as_object().unwrap().clone()).await {
        Reply::Complete(v) => v,
        other => panic!("not a complete result: {other:?}"),
    }
}

fn line(result: &Value) -> String {
    result["content"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|c| c["type"] == "text")
        .unwrap()["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn names(list: &Value) -> Vec<String> {
    list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect()
}

fn jwk() -> Value {
    salsa_devkit::ticket::PopKey::generate().jwk()
}

/// Who gets a result's `structuredContent`: a client that asks in its `_meta` or by the header,
/// and a UI client for the results that its live view reads. No tool declares an `outputSchema`,
/// which would promise it to every client.
#[tokio::test]
async fn structured_content_is_for_who_asks_and_for_the_live_view() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path(), Some(HTML)).await;
    let kept = |tool: &str, caps: Value, meta: Value, header: Option<&str>| {
        let mut params = json!({"name": tool, "arguments": {}, "_meta": {
            "io.modelcontextprotocol/protocolVersion": VERSION,
            "io.modelcontextprotocol/clientCapabilities": caps,
        }});
        params["_meta"]["salsa/structuredContent"] = meta;
        let request = Request {
            id: json!(1),
            method: "tools/call".to_owned(),
            params,
        };
        let headers = super::tests::headers(&request, &[("salsa-structured-content", header)]);
        match dispatch(state.clone(), Principal::Dev, &headers, request, false) {
            Ok(Answer::Call(call)) => call.structured,
            _ => panic!("{tool} isn't a call"),
        }
    };
    for tool in tools::NAMES {
        assert!(!kept(tool, json!({}), Value::Null, None), "{tool}");
        assert!(!kept(tool, json!({}), json!(false), Some("0")), "{tool}");
        assert!(!kept(tool, json!({}), json!("true"), None), "{tool}");
        assert!(kept(tool, json!({}), json!(true), None), "{tool}");
        assert!(kept(tool, json!({}), Value::Null, Some("true")), "{tool}");
        let linked = ["session_open", "request_human"].contains(&tool);
        assert_eq!(kept(tool, ui_caps(), Value::Null, None), linked, "{tool}");
    }
    for tool in apps::APP_NAMES {
        assert!(kept(tool, ui_caps(), Value::Null, None), "{tool}");
    }
    assert!(!TOOLS.contains("outputSchema"));
    assert!(!apps::APP_TOOLS.contains("outputSchema"));
}

#[tokio::test]
async fn mcp_apps_are_offered_only_to_ui_clients() {
    // The test: the extension's mimeTypes hold the app type.
    assert!(apps::ui_client(Some(&ui_caps())));
    for caps in [
        json!({}),
        json!({"extensions": {}}),
        json!({"extensions": {"io.modelcontextprotocol/ui": {}}}),
        json!({"extensions": {"io.modelcontextprotocol/ui": {"mimeTypes": "text/html;profile=mcp-app"}}}),
        json!({"extensions": {"io.modelcontextprotocol/ui": {"mimeTypes": ["text/html"]}}}),
        json!({"io.modelcontextprotocol/ui": {"mimeTypes": ["text/html;profile=mcp-app"]}}),
    ] {
        assert!(!apps::ui_client(Some(&caps)), "{caps}");
    }
    assert!(!apps::ui_client(None));

    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path(), Some(HTML)).await;
    let (agent, _) = state.agents.insert_watched_desk("dev", "desk");
    let h = agent.handle.clone();
    let plain = json!({});
    let ui = ui_caps();

    // Without the capability: as before.
    let (_, d) = rpc(
        &state,
        Principal::Dev,
        &plain,
        DEV_HOST,
        "server/discover",
        json!({}),
    )
    .await;
    assert_eq!(d["result"]["capabilities"], json!({"tools": {}}));
    let (_, list) = rpc(
        &state,
        Principal::Dev,
        &plain,
        DEV_HOST,
        "tools/list",
        json!({}),
    )
    .await;
    assert_eq!(list["result"]["tools"], *TOOL_LIST, "the file, exactly");
    for method in ["resources/list", "resources/read"] {
        let (status, r) = rpc(
            &state,
            Principal::Dev,
            &plain,
            DEV_HOST,
            method,
            json!({"uri": apps::URI}),
        )
        .await;
        assert_eq!(
            (status, &r["error"]["code"]),
            (StatusCode::NOT_FOUND, &json!(-32601))
        );
        assert_eq!(
            r["error"]["message"],
            format!(
                "method {method:?} isn't served: Salsa speaks MCP 2026-07-28 (stateless), and serves server/discover, tools/list and tools/call"
            )
        );
    }
    // A method nobody is served: the answer names what this request is, a UI client's
    // resources too.
    let (status, r) = rpc(
        &state,
        Principal::Dev,
        &ui,
        DEV_HOST,
        "prompts/list",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        r["error"]["message"],
        "method \"prompts/list\" isn't served: Salsa speaks MCP 2026-07-28 (stateless), and serves server/discover, tools/list, tools/call, resources/list and resources/read"
    );
    for (tool, args) in [
        ("live_view_ticket", json!({"handle": h, "jwk": jwk()})),
        ("lease", json!({"handle": h, "op": "pause"})),
    ] {
        let (status, r) = rpc(
            &state,
            Principal::Dev,
            &plain,
            DEV_HOST,
            "tools/call",
            json!({"name": tool, "arguments": args}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(r["error"]["code"], -32602);
        assert_eq!(r["error"]["message"], format!("Unknown tool: {tool}"));
        // The same answer without the handle's header, as for any unknown name: the headers'
        // check doesn't tell an app-only tool from no tool (it answered -32020).
        let no_header = [("host", Some(DEV_HOST)), ("mcp-param-handle", None)];
        for name in [tool, "no_such_tool"] {
            let params = json!({"name": name, "arguments": {"handle": h}});
            let (status, r) = rpc_with(
                &state,
                Principal::Dev,
                &plain,
                "tools/call",
                params,
                &no_header,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{name}: {r}");
            assert_eq!(r["error"]["code"], -32602, "{name}: {r}");
            assert_eq!(r["error"]["message"], format!("Unknown tool: {name}"));
        }
        // A UI client's call of it needs the header, as any tool's with a handle does.
        let params = json!({"name": tool, "arguments": {"handle": h}});
        let (_, r) = rpc_with(
            &state,
            Principal::Dev,
            &ui,
            "tools/call",
            params,
            &no_header,
        )
        .await;
        assert_eq!(r["error"]["code"], -32020, "{tool}: {r}");
    }
    // A runner's own tool is no tool to any MCP client, a UI client's included.
    for client in [&plain, &ui] {
        let args = json!({"handle": h, "to": "a@example.test", "text": "hi"});
        let (status, r) = rpc(
            &state,
            Principal::Dev,
            client,
            DEV_HOST,
            "tools/call",
            json!({"name": "message_person", "arguments": args}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(r["error"]["message"], "Unknown tool: message_person", "{r}");
    }
    assert!(agent.lease.agents(), "nothing paused it");

    // With it: resources, the linked tools' _meta, and the app-only tools last.
    let (_, d) = rpc(
        &state,
        Principal::Dev,
        &ui,
        DEV_HOST,
        "server/discover",
        json!({}),
    )
    .await;
    assert_eq!(
        d["result"]["capabilities"],
        json!({"tools": {}, "resources": {}})
    );
    let (_, list) = rpc(
        &state,
        Principal::Dev,
        &ui,
        DEV_HOST,
        "tools/list",
        json!({}),
    )
    .await;
    let mut want: Vec<String> = TOOL_LIST
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect();
    want.extend(["live_view_ticket".to_owned(), "lease".to_owned()]);
    assert_eq!(names(&list), want);
    let tools_seen = list["result"]["tools"].as_array().unwrap();
    for (tool, file) in tools_seen.iter().zip(TOOL_LIST.as_array().unwrap()) {
        let mut tool = tool.clone();
        let linked = ["session_open", "request_human"].contains(&tool["name"].as_str().unwrap());
        if linked {
            let keys: Vec<&String> = tool.as_object().unwrap().keys().collect();
            assert_eq!(
                keys,
                [
                    "name",
                    "title",
                    "description",
                    "inputSchema",
                    "annotations",
                    "_meta"
                ]
            );
            assert_eq!(
                tool.as_object_mut().unwrap().shift_remove("_meta").unwrap(),
                json!({"ui": {"resourceUri": "ui://salsa/live-view"}})
            );
        }
        assert_eq!(&tool, file, "otherwise as the file has it");
    }
    let app_tools: Value = serde_json::from_str(apps::APP_TOOLS).unwrap();
    assert_eq!(
        &tools_seen[tools_seen.len() - 2..],
        app_tools.as_array().unwrap()
    );
    // The model-visible part stays within the tools' budget.
    let model: Vec<&Value> = tools_seen
        .iter()
        .filter(|t| t.pointer("/_meta/ui/visibility") != Some(&json!(["app"])))
        .collect();
    let size = complete(json!({"tools": model, "ttlMs": TTL_MS, "cacheScope": "private"}))
        .to_string()
        .len();
    assert!(size <= 32_768, "{size} bytes");
    let (status, r) = rpc(
        &state,
        Principal::Dev,
        &ui,
        DEV_HOST,
        "resources/list",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(r["result"]["resultType"], "complete");
    assert!(r["result"]["_meta"]["io.modelcontextprotocol/serverInfo"].is_object());
    let (_, r) = rpc(
        &state,
        Principal::Dev,
        &ui,
        DEV_HOST,
        "tools/call",
        json!({"name": "live_view_ticket", "arguments": {"handle": h, "jwk": jwk()}}),
    )
    .await;
    assert_eq!(r["result"]["isError"], false, "{r}");

    // A connector token may call none of the app-only tools: it never sees them.
    let connector = Principal::Connector(Box::new(salsa_control::ConnectorPrincipal::new(
        salsa_control::oauth::connector::ConnectorToken {
            id: "ct-0123456789abcdef01234567".into(),
            user_id: "u-0123456789abcdef01234567".into(),
            name: "demo".into(),
            audience: DEV_HOST.into(),
            tools: salsa_control::oauth::connector::TOOLS
                .iter()
                .map(|t| (*t).to_owned())
                .collect(),
            targets: vec!["dev-ssh".into()],
            created_at: 0,
            expires_at: i64::MAX,
            last_used_at: None,
        },
    )));
    let (_, list) = rpc(&state, connector, &ui, DEV_HOST, "tools/list", json!({})).await;
    let seen = names(&list);
    assert!(
        !seen.iter().any(|n| apps::APP_NAMES.contains(&n.as_str())),
        "{seen:?}"
    );
    assert!(!seen.contains(&"request_human".to_owned()), "{seen:?}");
}

#[tokio::test]
async fn the_live_view_resource_declares_its_wss_origin() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path(), Some(HTML)).await;
    let ui = ui_caps();
    let read = |state: &AppState, host: &str, uri: Value| {
        let (state, host) = (state.clone(), host.to_owned());
        let ui = ui.clone();
        async move {
            rpc(
                &state,
                Principal::Dev,
                &ui,
                &host,
                "resources/read",
                json!({ "uri": uri }),
            )
            .await
        }
    };

    // resources/list, exactly.
    let (_, r) = rpc(
        &state,
        Principal::Dev,
        &ui,
        DEV_HOST,
        "resources/list",
        json!({}),
    )
    .await;
    let mut result = r["result"].clone();
    result.as_object_mut().unwrap().remove("_meta");
    assert_eq!(
        result,
        json!({"resultType": "complete", "resources": [{"uri": "ui://salsa/live-view",
            "name": "live-view", "title": "Salsa live view",
            "description": "A live view of an agent's desktop session, with Pause and Take over.",
            "mimeType": "text/html;profile=mcp-app"}], "ttlMs": 3_600_000, "cacheScope": "private"})
    );

    // The file, byte for byte; --dev's AUTHORITY is the request's Host.
    let (_, r) = read(&state, "127.0.0.1:9443", json!("ui://salsa/live-view")).await;
    let contents = r["result"]["contents"].as_array().unwrap();
    assert_eq!(contents.len(), 1);
    assert_eq!(
        contents[0],
        json!({"uri": "ui://salsa/live-view", "mimeType": "text/html;profile=mcp-app", "text": HTML,
            "_meta": {"ui": {"csp": {"connectDomains": ["wss://127.0.0.1:9443"]}, "prefersBorder": true}}})
    );
    let (_, r) = read(&state, "localhost:8443", json!("ui://salsa/live-view")).await;
    assert_eq!(
        r["result"]["contents"][0]["_meta"]["ui"]["csp"]["connectDomains"],
        json!(["wss://localhost:8443"])
    );
    // A Host that isn't host[:port]: the listen address.
    for bad in ["user@evil.example", "evil.example:0", "a b", "x\"y"] {
        let (_, r) = read(&state, bad, json!("ui://salsa/live-view")).await;
        assert_eq!(
            r["result"]["contents"][0]["_meta"]["ui"]["csp"]["connectDomains"],
            json!(["wss://127.0.0.1:8443"]),
            "{bad}"
        );
    }
    // An unknown URI is -32002; a URI that isn't a string -32602.
    let (status, r) = read(&state, DEV_HOST, json!("ui://salsa/other")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(r["error"]["code"], -32002);
    assert_eq!(r["error"]["message"], "unknown resource: ui://salsa/other");
    let (_, r) = read(&state, DEV_HOST, json!(5)).await;
    assert_eq!(r["error"]["code"], -32602);

    // A salsa without the file: -32603.
    let bare = tempfile::tempdir().unwrap();
    let without = dev_state(bare.path(), None).await;
    let (_, r) = read(&without, DEV_HOST, json!("ui://salsa/live-view")).await;
    assert_eq!(r["error"]["code"], -32603);
    assert_eq!(
        r["error"]["message"],
        "this salsa has no live view built in"
    );

    // Login mode: the public URL's host, with its port unless it is 443.
    for (public, authority) in [
        ("https://salsa.example.com", "salsa.example.com"),
        ("https://salsa.example.com:443", "salsa.example.com"),
        ("https://salsa.example.com:8444", "salsa.example.com:8444"),
    ] {
        let state = login_state(public).await;
        assert_eq!(
            apps::authority(&state, &{
                let mut h = HeaderMap::new();
                h.insert("host", "evil.example".parse().unwrap());
                h
            }),
            authority,
            "{public}"
        );
    }
}

async fn login_state(public: &str) -> AppState {
    let dir = tempfile::tempdir().unwrap().keep();
    let settings = salsa_control::oidc::Settings {
        issuer: "https://127.0.0.1:9/dex".into(),
        client_id: "salsa".into(),
        client_secret: salsa_control::oidc::ClientSecret::new(b"s".to_vec()),
        scopes: vec!["openid".into()],
        extra_roots: Vec::new(),
    };
    let config = crate::EdgeConfig {
        web_root: Some(dir.clone()),
        state_dir: dir.join("state"),
        public_url: Some(public.into()),
        targets: crate::config::Config {
            oidc: Some(crate::config::Oidc(Arc::new(settings))),
            ..crate::config::Config::default()
        },
        dev: false,
        ..crate::EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    crate::test_state(config, supervisor).await
}

#[tokio::test]
async fn live_view_ticket_answers_desktops_and_ssh_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path(), Some(HTML)).await;
    let (desk, played) = state.agents.insert_watched_desk("dev", "desk");
    let (ssh, _) = state.agents.insert_fake("dev", "", "dev-ssh");
    let key = salsa_devkit::ticket::PopKey::generate();

    // A desktop: a view ticket bound to the key, for the dev agent, at /swp/live.
    let result = call(
        &state,
        Principal::Dev,
        "live_view_ticket",
        json!({"handle": desk.handle, "jwk": key.jwk()}),
    )
    .await;
    let sc = ok(&result).clone();
    let keys: Vec<&String> = sc.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "handle",
            "kind",
            "ticket",
            "url",
            "edge",
            "expires_at",
            "watch_url"
        ]
    );
    assert_eq!(sc["handle"], desk.handle);
    assert_eq!(sc["kind"], desk.kind);
    assert_eq!(sc["url"], format!("wss://{DEV_HOST}/swp/live"));
    assert_eq!(sc["edge"], state.tickets.edge());
    assert_eq!(
        sc["watch_url"],
        format!(
            "https://{DEV_HOST}/app/sessions/{}?kind=desktop",
            desk.handle
        )
    );
    let ticket = sc["ticket"].as_str().unwrap();
    let claims = salsa_control::ticket::claims_unverified(ticket);
    assert_eq!(
        (&claims["act"], &claims["sid"], &claims["sub"]),
        (&json!("view"), &json!(desk.handle), &json!("dev"))
    );
    let expires = salsa_control::store::parse_rfc3339(sc["expires_at"].as_str().unwrap()).unwrap();
    let now = salsa_control::store::now();
    assert!((now..=now + 61).contains(&expires), "{expires} {now}");
    let accepted = state.tickets.accept(Some(ticket)).unwrap();
    assert_eq!(
        accepted.jwk.thumbprint(),
        salsa_control::ticket::Jwk::from_value(&key.jwk())
            .unwrap()
            .thumbprint()
    );
    // The line has no ticket; the content nowhere.
    let l = line(&result);
    assert_eq!(
        l,
        format!(
            "handle={} kind={} url=wss://{DEV_HOST}/swp/live expires_at={}",
            desk.handle,
            desk.kind,
            sc["expires_at"].as_str().unwrap()
        )
    );
    assert!(!result["content"].to_string().contains(ticket));

    // A service principal's desktop: a ticket as any, and no page to watch it in.
    let (theirs, _played) = state.agents.insert_watched_desk(SP, "desk");
    let result = call(
        &state,
        Principal::Service(SP.into()),
        "live_view_ticket",
        json!({"handle": theirs.handle, "jwk": key.jwk()}),
    )
    .await;
    let sc = ok(&result);
    assert!(sc["ticket"].is_string(), "{sc}");
    assert_eq!(sc["url"], format!("wss://{DEV_HOST}/swp/live"));
    assert_eq!(sc["watch_url"], Value::Null);

    // An ssh session: kind ssh, nothing minted.
    let result = call(
        &state,
        Principal::Dev,
        "live_view_ticket",
        json!({"handle": ssh.handle, "jwk": key.jwk()}),
    )
    .await;
    assert_eq!(
        *ok(&result),
        json!({"handle": ssh.handle, "kind": "ssh", "ticket": null, "url": null, "edge": null,
            "expires_at": null, "watch_url": format!("https://{DEV_HOST}/app/inbox")})
    );
    assert_eq!(
        line(&result),
        format!("handle={} kind=ssh url=null expires_at=null", ssh.handle)
    );

    // Another run's session is session_expired; a bad key invalid_request.
    let result = call(
        &state,
        Principal::Dev,
        "live_view_ticket",
        json!({"handle": desk.handle, "jwk": key.jwk(), "run_id": "other-run/lane"}),
    )
    .await;
    refused(&result, "session_expired");
    let mut with_d = key.jwk();
    with_d["d"] = json!("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA");
    for bad in [
        with_d,
        json!({"kty": "EC", "crv": "P-384", "x": "a", "y": "b"}),
        json!("not a key"),
    ] {
        let result = call(
            &state,
            Principal::Dev,
            "live_view_ticket",
            json!({"handle": desk.handle, "jwk": bad}),
        )
        .await;
        refused(&result, "invalid_request");
    }
    let result = call(
        &state,
        Principal::Dev,
        "live_view_ticket",
        json!({"handle": desk.handle}),
    )
    .await;
    refused(&result, "invalid_request");

    // Every lease state allows it.
    let (conn, link) = crate::hub::testing::Conn::new();
    let watcher = played
        .hub
        .join("jkt".into(), link, salsa_proto::control::Egress::V)
        .await
        .unwrap();
    for step in 0..3 {
        match step {
            1 => {
                desk.lease.op(Op::Pause, "dev").await;
            }
            2 => {
                desk.lease
                    .take_over("dev", &watcher.viewer_id)
                    .await
                    .unwrap();
            }
            _ => {}
        }
        let result = call(
            &state,
            Principal::Dev,
            "live_view_ticket",
            json!({"handle": desk.handle, "jwk": key.jwk()}),
        )
        .await;
        assert!(ok(&result)["ticket"].is_string(), "step {step}");
    }
    drop(conn);
}

#[tokio::test]
async fn the_embeds_lease_only_stops_the_agent() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path(), Some(HTML)).await;
    let (agent, played) = state.agents.insert_watched_desk("dev", "desk");
    let h = agent.handle.clone();
    let lease = |op: &str| {
        let (state, h, op) = (state.clone(), h.clone(), op.to_owned());
        async move {
            call(
                &state,
                Principal::Dev,
                "lease",
                json!({"handle": h, "op": op}),
            )
            .await
        }
    };

    // While agent: either op pauses, the caller the actor; the result and its line.
    let result = lease("pause").await;
    assert_eq!(
        *ok(&result),
        json!({"handle": h, "lease": {"state": "paused", "epoch": 1},
            "watch_url": format!("https://{DEV_HOST}/app/sessions/{h}?kind=desktop")})
    );
    assert_eq!(line(&result), format!("handle={h} lease=paused epoch=1"));
    // While paused: nothing changes, for either op.
    for op in ["pause", "take_over"] {
        let result = lease(op).await;
        assert_eq!(
            ok(&result)["lease"],
            json!({"state": "paused", "epoch": 1}),
            "{op}"
        );
    }
    // A person's hand-back, then take_over pauses again.
    agent.lease.op(Op::HandBack, "dev").await;
    let result = lease("take_over").await;
    assert_eq!(ok(&result)["lease"], json!({"state": "paused", "epoch": 3}));
    // While person: nothing changes.
    let (conn, link) = crate::hub::testing::Conn::new();
    let watcher = played
        .hub
        .join("jkt".into(), link, salsa_proto::control::Egress::V)
        .await
        .unwrap();
    agent
        .lease
        .take_over("dev", &watcher.viewer_id)
        .await
        .unwrap();
    for op in ["pause", "take_over"] {
        let result = lease(op).await;
        assert_eq!(
            ok(&result)["lease"],
            json!({"state": "person", "epoch": 4}),
            "{op}"
        );
    }
    assert_eq!(agent.lease.view().state, LeaseState::Person);
    // Other ops are invalid_request.
    for op in ["hand_back", "released", ""] {
        refused(&lease(op).await, "invalid_request");
    }
    drop(conn);
    // The audit says pause, by the caller.
    state.audit.written().await;
    let entries: Vec<(String, Value)> = state
        .db
        .run(|s| s.audit_entries(0))
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "session.lease")
        .map(|e| (e.actor, e.detail))
        .collect();
    assert_eq!(entries[0].0, "dev");
    assert_eq!(entries[0].1["op"], "pause");
    assert_eq!(entries[2].1["op"], "pause");

    // A service principal's session is in no page, so no one could end a pause: neither op
    // makes one.
    let (theirs, _played) = state.agents.insert_watched_desk(SP, "desk");
    for op in ["pause", "take_over"] {
        let result = call(
            &state,
            Principal::Service(SP.into()),
            "lease",
            json!({"handle": theirs.handle, "op": op}),
        )
        .await;
        refused(&result, "precondition_failed");
        assert!(line(&result).contains("no one could hand it back"), "{op}");
    }
    assert_eq!(theirs.lease.view().state, LeaseState::Agent);
    assert_eq!(theirs.lease.view().epoch, 0);
}

#[tokio::test]
async fn the_embeds_lease_stops_an_act_in_progress_first() {
    let dir = tempfile::tempdir().unwrap();
    let desk = salsa_control::inventory::TargetInput {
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
        name: "desk".into(),
        kind: salsa_control::inventory::TargetKind::Ssh,
        host: Some("127.0.0.1".into()),
        port: Some(22),
        url: None,
        headers: Vec::new(),
        user: "u".into(),
        host_key_sha256: Some("SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg".into()),
        host_ca: None,
        max_sessions: None,
        sudo_path: None,
        password_ref: None,
        osc52: None,
        osc8_schemes: None,
        roles: Vec::new(),
        tags: Vec::new(),
    }
    .check()
    .unwrap()
    .target;
    let config = crate::EdgeConfig {
        web_root: Some(dir.path().to_path_buf()),
        state_dir: dir.path().join("state"),
        targets: crate::config::Config {
            targets: vec![desk],
            ..crate::config::Config::default()
        },
        dev: true,
        ..crate::EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let state = crate::test_state(config, supervisor).await;
    let (agent, played) = state.agents.insert_desk("dev", "", "desk", false);
    let h = agent.handle.clone();
    let act = {
        let (state, h) = (state.clone(), h.clone());
        tokio::spawn(async move {
            call(
                &state,
                Principal::Dev,
                "act",
                json!({"handle": h, "return": "none", "actions": [
                    {"type": "key_down", "key": "a"}, {"type": "wait", "ms": 5000}]}),
            )
            .await
        })
    };
    let start = std::time::Instant::now();
    while !played
        .got()
        .contains(&crate::desktop::testing::Got::K(u32::from('a'), true))
    {
        assert!(
            start.elapsed() < Duration::from_secs(5) && !act.is_finished(),
            "the key never went down"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let result = call(
        &state,
        Principal::Dev,
        "lease",
        json!({"handle": h, "op": "take_over"}),
    )
    .await;
    assert_eq!(ok(&result)["lease"]["state"], "paused");
    // The act had stopped and released its key before the op answered.
    assert!(
        played
            .got()
            .contains(&crate::desktop::testing::Got::K(u32::from('a'), false))
    );
    let result = act.await.unwrap();
    refused(&result, "paused");
}

#[test]
fn app_tool_definitions_follow_the_rules() {
    let tools: Value = serde_json::from_str(apps::APP_TOOLS).unwrap();
    let tools = tools.as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, apps::APP_NAMES);
    let table = [
        (
            "Get a live view ticket",
            json!({"readOnlyHint": true, "openWorldHint": false}),
            vec!["handle", "jwk"],
            vec!["run_id"],
        ),
        (
            "Stop the agent",
            json!({"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}),
            vec!["handle", "op"],
            vec!["run_id"],
        ),
    ];
    for (tool, (title, annotations, required, optional)) in tools.iter().zip(table) {
        let name = tool["name"].as_str().unwrap();
        let keys: Vec<&String> = tool.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            [
                "name",
                "title",
                "description",
                "inputSchema",
                "annotations",
                "_meta"
            ],
            "{name}"
        );
        assert_eq!(tool["title"], title);
        assert_eq!(tool["annotations"], annotations);
        assert_eq!(
            tool["_meta"],
            json!({"ui": {"resourceUri": "ui://salsa/live-view", "visibility": ["app"]}})
        );
        let description = tool["description"].as_str().unwrap();
        assert!((1..=2000).contains(&description.len()), "{name}");
        let schema = tool["inputSchema"].as_object().unwrap();
        let keys: Vec<&String> = schema.keys().collect();
        assert_eq!(
            keys,
            ["type", "properties", "required", "additionalProperties"]
        );
        assert_eq!(schema["additionalProperties"], false);
        let mut headers = Vec::new();
        super::tests::walk_schema(&tool["inputSchema"], name, &mut headers);
        assert_eq!(headers, [format!("{name}.handle")], "{name}");
        let mut handle = schema["properties"]["handle"].clone();
        handle.as_object_mut().unwrap().remove("description");
        assert_eq!(
            handle,
            json!({"type": "string", "pattern": "^sh-[0-9a-f]{24}$", "x-mcp-header": "Handle"})
        );
        let mut props: Vec<&str> = schema["properties"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        let mut want: Vec<&str> = required.iter().chain(&optional).copied().collect();
        props.sort_unstable();
        want.sort_unstable();
        assert_eq!(props, want, "{name}");
        assert_eq!(schema["required"], json!(required), "{name}");
        assert_eq!(
            schema["properties"]["run_id"]["pattern"],
            "^([A-Za-z0-9._:-]{1,64}/)?[A-Za-z0-9._:-]{1,64}$"
        );
        assert!(tools::has_handle(name));
    }
    // The key: exactly a P-256 public JWK.
    let jwk = &tools[0]["inputSchema"]["properties"]["jwk"];
    assert_eq!(jwk["required"], json!(["kty", "crv", "x", "y"]));
    assert_eq!(jwk["additionalProperties"], false);
    assert_eq!(
        tools[1]["inputSchema"]["properties"]["op"]["enum"],
        json!(["pause", "take_over"])
    );
    for word in ["$ref", "$defs", "allOf", "anyOf", "oneOf"] {
        assert!(!apps::APP_TOOLS.contains(word), "{word}");
    }
}

#[tokio::test]
async fn the_live_view_ticket_is_never_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let state = dev_state(dir.path(), Some(HTML)).await;
    let (agent, _) = state.agents.insert_watched_desk("dev", "desk");
    let h = agent.handle.clone();
    for (tool, args, recorded) in [
        (
            "live_view_ticket",
            json!({"handle": h, "jwk": jwk()}),
            false,
        ),
        ("lease", json!({"handle": h, "op": "pause"}), true),
    ] {
        let mut params = json!({"name": tool, "arguments": args});
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": VERSION,
            "io.modelcontextprotocol/clientCapabilities": ui_caps(),
        });
        let request = Request {
            id: json!(1),
            method: "tools/call".into(),
            params,
        };
        let headers = super::tests::headers(&request, &[]);
        let Ok(Answer::Call(mut call)) =
            dispatch(state.clone(), Principal::Dev, &headers, request, false)
        else {
            panic!("{tool}: not a call");
        };
        let head = crate::calls::Head::mcp(
            &axum::http::Method::POST,
            &"/mcp".parse().unwrap(),
            &headers,
            call.tool,
            &json!(1),
            None,
            None,
        );
        let recording = call.recording(head, axum::body::Bytes::from_static(b"{}"));
        assert_eq!(recording.is_some(), recorded, "{tool}");
    }
}
