//! The relay's link between two nodes, each an edge of its own in this process on
//! one store: proven both ways, a request carried over it, and every request that says it is
//! relayed refused on a connection no node's bound hello marked: none, a hello signed by no node's
//! key, one bound to another connection, and a removed node's. And where an agent's call goes.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, Uri};
use hyper_util::rt::TokioIo;
use salsa_ipc::keys::{HELLO_BINDING_BYTES, NodeHello, RELAY_EXPORTER_LABEL};
use serde_json::Value;

use crate::oauth::cimd::{Dialing, Egress};
use crate::relay::{self, Relay};
use crate::{AppState, Edge, EdgeConfig};

const HELLO: &str = "[[target]]\nname = \"hello\"\nkind = \"ssh\"\nhost = \"127.0.0.1\"\nport = 9\n\
    user = \"nobody\"\n\
    host_key_sha256 = \"SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"\n";

/// The dialer's `Node`, in this process: the address in the node's row, dialed as it is.
pub(crate) struct Nodes(pub(crate) crate::db::Db);

impl Egress for Nodes {
    fn dial<'a>(&'a self, _host: &'a str, _port: u16) -> Dialing<'a> {
        Box::pin(async { Err(crate::oauth::cimd::refused_for_tests("not here")) })
    }

    fn node<'a>(&'a self, name: &'a str) -> Dialing<'a> {
        Box::pin(async move {
            let n = name.to_owned();
            let row = self.0.run(move |s| s.node(&n)).await.ok().flatten();
            let Some(row) = row.filter(|r| !r.gone) else {
                return Err(crate::oauth::cimd::refused_for_tests("no such node up"));
            };
            tokio::net::TcpStream::connect(&row.address)
                .await
                .map_err(|e| crate::oauth::cimd::refused_for_tests(&e.to_string()))
        })
    }
}

/// A WebTransport certificate for `n`, which serves none of its own, with its node's QUIC keys.
fn webtransport(n: &AppState) -> Arc<crate::quic::Certificates> {
    let keys = crate::quic::QuicKeys::load_or_create(&n.config.state_dir).unwrap();
    crate::quic::Certificates::new(Arc::new(salsa_control::oidc::SystemClock), keys).unwrap()
}

/// Node `i` of an instance whose store is `dir`'s node 1's, serving on a port of its own, with
/// keys of its own.
async fn node(dir: &std::path::Path, i: usize) -> AppState {
    node_with(dir, i, "").await
}

/// [`node`], with `toml` added to its config.
async fn node_with(dir: &std::path::Path, i: usize, toml: &str) -> AppState {
    node_serving(dir, i, toml, false).await
}

/// [`node_with`]; `quic`: its tickets offer WebTransport.
async fn node_serving(dir: &std::path::Path, i: usize, toml: &str, quic: bool) -> AppState {
    let store = dir.join("1/state").join(salsa_control::store::DB_FILE);
    let root = dir.join(i.to_string());
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut targets = crate::config::Config::parse(&format!("{HELLO}{toml}"), &root).unwrap();
    targets.store.location = Some(salsa_control::store::Location::File(store));
    targets.node.name = Some(format!("n{i}"));
    let config = EdgeConfig {
        listen: listener.local_addr().unwrap(),
        web_root: Some(root.clone()),
        state_dir: root.join("state"),
        targets,
        dev: true,
        ..EdgeConfig::default()
    };
    let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
    let keys = crate::keys::in_process_at(&root.join("keys-dir")).await;
    let mut state = crate::test_state_with(config, supervisor, keys).await;
    state.relay = Arc::new(Relay::new(Some(Arc::new(Nodes(state.db.clone())))).unwrap());
    if quic {
        state.webtransport = Some(webtransport(&state));
    }
    let edge = Edge::with_state(state.clone(), listener, None)
        .await
        .unwrap();
    tokio::spawn(edge.serve(std::future::pending()));
    state
}

/// A TLS connection to `state`'s node as a relay's: HTTP/1.1 on it, and its binding.
async fn raw(state: &AppState) -> (hyper::client::conn::http1::SendRequest<Body>, String) {
    let tcp = tokio::net::TcpStream::connect(state.config.listen)
        .await
        .unwrap();
    let connector = Relay::new(None).unwrap().connector();
    let name = rustls::pki_types::ServerName::try_from("salsa-node").unwrap();
    let tls = connector.connect(name, tcp).await.unwrap();
    let mut out = [0u8; HELLO_BINDING_BYTES];
    tls.get_ref()
        .1
        .export_keying_material(&mut out, RELAY_EXPORTER_LABEL, None)
        .unwrap();
    let (send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
        .await
        .unwrap();
    tokio::spawn(conn);
    (send, salsa_ipc::hex(&out))
}

/// `request` on `send`: its status and JSON body.
async fn ask(
    send: &mut hyper::client::conn::http1::SendRequest<Body>,
    request: Request<Body>,
) -> (StatusCode, Value) {
    send.ready().await.unwrap();
    let answer = send.send_request(request).await.unwrap();
    let status = answer.status();
    let bytes = http_body_util::BodyExt::collect(answer.into_body())
        .await
        .unwrap()
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A relayed request: `GET /version` from a client at 192.0.2.7.
fn relayed() -> Request<Body> {
    Request::get("/version")
        .header("host", "salsa.test")
        .header(relay::RELAY_HEADER, "192.0.2.7:4321")
        .body(Body::empty())
        .unwrap()
}

/// An SWP connection is carried once its first message names a session elsewhere, by the task
/// its upgrade runs on, after its request was answered: the relay's header still says the
/// address the client's request came from, which the session's node counts its unproven
/// connections by.
#[tokio::test]
async fn a_carried_upgrade_says_its_client_s_address() {
    let peer: std::net::SocketAddr = "192.0.2.7:4321".parse().unwrap();
    let uri: Uri = "/ws".parse().unwrap();
    let upgrade = crate::PEER
        .scope(crate::Peer(peer), async {
            relay::Upgrade::of(&uri, &axum::http::HeaderMap::new()).unwrap()
        })
        .await;
    let request = tokio::spawn(async move { upgrade.request(false).body(Body::empty()).unwrap() })
        .await
        .unwrap();
    assert_eq!(request.headers()[relay::RELAY_HEADER], "192.0.2.7:4321");
}

/// `hello`, signed by `sign`, as `POST /cluster/hello`'s request.
fn hello_request(hello: &NodeHello, signature: &[u8]) -> Request<Body> {
    Request::post("/cluster/hello")
        .header("host", "salsa.test")
        .header("content-type", "application/json")
        .body(Body::from(relay::hello_json(hello, signature).to_string()))
        .unwrap()
}

fn hello_from(from: &str, binding: &str) -> NodeHello {
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).unwrap();
    NodeHello {
        from: from.into(),
        to: "n1".into(),
        at_ms: salsa_control::store::now_ms() as i64,
        nonce: salsa_ipc::hex(&nonce),
        binding: Some(binding.into()),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_link_is_proven_both_ways_and_a_relayed_request_needs_a_node_s_bound_hello() {
    let dir = tempfile::tempdir().unwrap();
    let n1 = node(dir.path(), 1).await;
    let n2 = node(dir.path(), 2).await;

    // A link from node 2 to node 1, each proven to the other, carries a request and its answer.
    let answer = relay::forward(
        &n2,
        "n1",
        &Method::GET,
        &Uri::from_static("/version"),
        &axum::http::HeaderMap::new(),
        Body::empty(),
    )
    .await;
    let status = answer.status();
    if status != StatusCode::OK {
        let body = http_body_util::BodyExt::collect(answer.into_body())
            .await
            .map(|b| String::from_utf8_lossy(&b.to_bytes()).into_owned())
            .unwrap_or_default();
        panic!("the first forward answered {status}: {body}");
    }

    // A relayed request on a connection no hello marked: refused before any route.
    let (mut send, binding) = raw(&n1).await;
    let (status, body) = ask(&mut send, relayed()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], "not_a_node", "{body}");

    // A hello signed by no node's key, bound to this connection: refused, and the connection is
    // still no node's.
    let random = ring::signature::Ed25519KeyPair::from_seed_unchecked(&[9; 32]).unwrap();
    let forged = hello_from("n2", &binding);
    let (status, body) = ask(
        &mut send,
        hello_request(&forged, random.sign(&forged.message()).as_ref()),
    )
    .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("bad_signature"))
    );
    let (status, body) = ask(&mut send, relayed()).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("not_a_node"))
    );

    // Node 2's own hello, bound to another connection: refused; on this one, taken, and the
    // connection's relayed requests are then served.
    let (mut other, theirs) = raw(&n1).await;
    let elsewhere = hello_from("n2", &theirs);
    let signature = n2.keys.sign_hello(&elsewhere).await.unwrap();
    let (status, body) = ask(&mut send, hello_request(&elsewhere, &signature)).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("not_bound")),
        "{body}"
    );
    let (status, answer) = ask(&mut other, hello_request(&elsewhere, &signature)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    // The answer is node 1's, to node 2, bound to the same connection.
    assert_eq!(
        (&answer["from"], &answer["to"], &answer["binding"]),
        (&Value::from("n1"), &Value::from("n2"), &Value::from(theirs))
    );
    let (status, body) = ask(&mut other, relayed()).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Node 2 removed: its hellos are refused, so it makes no link, and carries nothing.
    n1.db
        .run(|s| Ok(s.node_remove("n2", true)?.is_ok()))
        .await
        .unwrap();
    let refused = relay::connect(&n2, "n1").await.err().expect("no link");
    assert!(
        matches!(&refused, relay::Failed::Refused(why) if why.contains("removed")),
        "{refused}"
    );
    let (mut fourth, binding) = raw(&n1).await;
    let removed = hello_from("n2", &binding);
    let signature = n2.keys.sign_hello(&removed).await.unwrap();
    let (status, body) = ask(&mut fourth, hello_request(&removed, &signature)).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("removed")),
        "{body}"
    );
    let (status, body) = ask(&mut fourth, relayed()).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("not_a_node"))
    );
}

/// The dialing end takes only the answer to its own hello on its own connection: node 1's, to it,
/// with its nonce and its binding, signed by node 1's key. Node 1's answer on another connection,
/// an unbound one (`salsa-dev node hello`'s form), its own hello sent back, and one signed by no
/// node's key are each refused, so nothing of a person's crosses a link they came on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_takes_only_the_answer_to_its_own_hello_on_its_own_connection() {
    let dir = tempfile::tempdir().unwrap();
    let n1 = node(dir.path(), 1).await;
    let n2 = node(dir.path(), 2).await;
    let binding = "ab".repeat(HELLO_BINDING_BYTES);
    let ours = hello_from("n2", &binding);
    let from_n1 = |binding: Option<String>| NodeHello {
        from: "n1".into(),
        to: "n2".into(),
        at_ms: salsa_control::store::now_ms() as i64,
        nonce: ours.nonce.clone(),
        binding,
    };
    let signed = async |hello: &NodeHello, by: &AppState| {
        relay::hello_json(hello, &by.keys.sign_hello(hello).await.unwrap())
    };

    let good = from_n1(Some(binding.clone()));
    relay::check_answer(&n2, &ours, &signed(&good, &n1).await)
        .await
        .expect("node 1's bound answer is taken");

    let refused = async |answer: Value, why: &str| {
        let got = relay::check_answer(&n2, &ours, &answer).await;
        assert!(
            matches!(&got, Err(relay::Failed::Refused(_))),
            "{why}: {got:?}"
        );
    };
    let other = from_n1(Some("cd".repeat(HELLO_BINDING_BYTES)));
    refused(signed(&other, &n1).await, "bound to another connection").await;
    let unbound = from_n1(None);
    refused(signed(&unbound, &n1).await, "unbound").await;
    refused(signed(&ours, &n2).await, "its own hello, sent back").await;
    let random = ring::signature::Ed25519KeyPair::from_seed_unchecked(&[9; 32]).unwrap();
    refused(
        relay::hello_json(&good, random.sign(&good.message()).as_ref()),
        "signed by no node's key",
    )
    .await;
}

/// Who is attached to a node's sessions (`POST /cluster/live`) is told over a link alone: a
/// connection no node's hello marked is refused, and a link is answered with the sessions the node
/// holds, so one it doesn't hold is left out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn who_is_attached_is_told_over_a_node_s_link_alone() {
    let dir = tempfile::tempdir().unwrap();
    let n1 = node(dir.path(), 1).await;
    let n2 = node(dir.path(), 2).await;
    let asked = || {
        Request::post("/cluster/live")
            .header("host", "salsa.test")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"sessions": ["s-0123456789abcdef01234567"]}"#,
            ))
            .unwrap()
    };

    let (mut send, _) = raw(&n1).await;
    let (status, body) = ask(&mut send, asked()).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("not_a_node")),
        "{body}"
    );

    let (mut link, binding) = raw(&n1).await;
    let hello = hello_from("n2", &binding);
    let signature = n2.keys.sign_hello(&hello).await.unwrap();
    let (status, body) = ask(&mut link, hello_request(&hello, &signature)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = ask(&mut link, asked()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, serde_json::json!({"sessions": {}, "agents": {}}));

    let held = relay::participants(&n2, "n1", &["s-0123456789abcdef01234567".to_owned()])
        .await
        .expect("node 1 answers over a link");
    assert!(
        held.sessions.is_empty() && held.agents.is_empty(),
        "{held:?}"
    );
}

/// An agent's place in the store, as node `node`'s open wrote it.
async fn place(state: &AppState, handle: &str, open_key: Option<&str>) {
    let place = salsa_control::nodes::AgentPlace {
        handle: handle.into(),
        principal: "dev".into(),
        run: String::new(),
        open_key: open_key.map(str::to_owned),
        target: "hello".into(),
        idle_ttl_ms: 600_000,
        created: 1,
    };
    state.db.run(move |s| s.place_agent(&place)).await.unwrap();
}

/// A request to `path` with `headers`, and `body`.
fn agent_request(path: &str, headers: &[(&str, &str)]) -> (Method, Uri, axum::http::HeaderMap) {
    let mut map = axum::http::HeaderMap::new();
    for (name, value) in headers {
        map.insert(
            axum::http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
            value.parse().unwrap(),
        );
    }
    (Method::POST, path.parse().unwrap(), map)
}

/// An agent's call on a session another node holds is carried there, with its credentials, before
/// this node authenticates it (that node's answer is the call's); an open with an `open_key` that
/// node holds, too. A call with no credentials, one already relayed, one on a session no node
/// places, or one that names this node's, is this node's. When the session's node is gone, the
/// call is this node's again: MCP's answers as a session it doesn't hold, REST's
/// `session_expired`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_s_call_is_carried_to_the_node_its_session_is_on() {
    let dir = tempfile::tempdir().unwrap();
    let n1 = node(dir.path(), 1).await;
    let n2 = node(dir.path(), 2).await;
    let handle = "sh-0123456789abcdef01234567";
    place(&n1, handle, Some("k")).await;

    assert_eq!(
        relay::agent_elsewhere(&n2, handle).await.as_deref(),
        Some("n1")
    );
    assert_eq!(relay::agent_elsewhere(&n1, handle).await, None);
    assert_eq!(
        relay::agent_elsewhere(&n2, "sh-ffffffffffffffffffffffff").await,
        None
    );
    assert_eq!(
        relay::open_elsewhere(&n2, "", Some("k"), None).await,
        Some(relay::Carry::To("n1".into()))
    );
    assert_eq!(
        relay::open_elsewhere(&n2, "run-1", Some("k"), None).await,
        None
    );
    assert_eq!(relay::open_elsewhere(&n1, "", Some("k"), None).await, None);

    let mcp = |handle: &str, credentials: bool, relayed: bool| {
        let mut headers = vec![("mcp-name", "observe"), ("mcp-param-handle", handle)];
        if credentials {
            headers.push(("authorization", "DPoP not-a-token"));
        }
        if relayed {
            headers.push(("salsa-relay", "192.0.2.1:1"));
        }
        agent_request("/mcp", &headers)
    };
    let body = || Body::from(r#"{"jsonrpc":"2.0","id":7,"method":"tools/call"}"#);
    // Carried: node 1 answers, and refuses the token itself.
    let (method, uri, headers) = mcp(handle, true, false);
    let answer = crate::mcp::carry(&n2, &method, &uri, &headers, body())
        .await
        .expect("carried to node 1");
    assert_eq!(answer.status(), StatusCode::UNAUTHORIZED);
    for (h, credentials, relayed) in [
        (handle, false, false),
        (handle, true, true),
        ("sh-ffffffffffffffffffffffff", true, false),
    ] {
        let (method, uri, headers) = mcp(h, credentials, relayed);
        assert!(
            crate::mcp::carry(&n2, &method, &uri, &headers, body())
                .await
                .is_err(),
            "{h} credentials={credentials} relayed={relayed} is node 2's"
        );
    }
    let (method, uri, headers) = mcp(handle, true, false);
    assert!(
        crate::mcp::carry(&n1, &method, &uri, &headers, body())
            .await
            .is_err()
    );
    let open = br#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"session_open","arguments":{"target":"hello","open_key":"k"}}}"#;
    let length = open.len().to_string();
    let (method, uri, headers) = agent_request(
        "/mcp",
        &[
            ("mcp-name", "session_open"),
            ("authorization", "DPoP not-a-token"),
            ("content-length", &length),
        ],
    );
    let answer = crate::mcp::carry(&n2, &method, &uri, &headers, Body::from(&open[..]))
        .await
        .expect("an open with node 1's open_key is carried there");
    assert_eq!(answer.status(), StatusCode::UNAUTHORIZED);

    let rest = |path: &str| {
        agent_request(
            &format!("/api/v1/sessions/{handle}/{path}"),
            &[("authorization", "DPoP x")],
        )
    };
    let (method, uri, headers) = rest("observe");
    let carried = crate::api::carry(&n2, &method, &uri, &headers, Body::empty())
        .await
        .expect("carried to node 1")
        .expect("node 1's answer");
    assert_eq!(carried.status(), StatusCode::UNAUTHORIZED);

    // Node 1 gone: the call is node 2's, which says the session expired.
    n2.db
        .run(|s| s.set_node_seen_for_test("n1", 1))
        .await
        .unwrap();
    let (method, uri, headers) = mcp(handle, true, false);
    assert!(
        crate::mcp::carry(&n2, &method, &uri, &headers, body())
            .await
            .is_err()
    );
    let (method, uri, headers) = rest("observe");
    let refused = crate::api::carry(&n2, &method, &uri, &headers, Body::empty())
        .await
        .expect("node 2 answers");
    assert_eq!(
        refused.expect_err("session_expired").code,
        crate::api::Code::SessionExpired
    );
    assert_eq!(relay::open_elsewhere(&n2, "", Some("k"), None).await, None);
}

/// An agent's REST call on a session whose node is up by the store but can't be linked to is
/// 503 `busy` in the agents' error body, and retryable: the session is still there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_s_call_to_a_node_that_doesn_t_answer_is_busy() {
    use axum::response::IntoResponse as _;
    let dir = tempfile::tempdir().unwrap();
    let n1 = node(dir.path(), 1).await;
    let mut n2 = node(dir.path(), 2).await;
    n2.relay = Arc::new(Relay::new(Some(Arc::new(Silent(Nodes(n2.db.clone()), "n1")))).unwrap());
    let handle = "sh-0123456789abcdef01234567";
    place(&n1, handle, None).await;

    let (method, uri, headers) = agent_request(
        &format!("/api/v1/sessions/{handle}/observe"),
        &[("authorization", "DPoP x")],
    );
    let refused = crate::api::carry(&n2, &method, &uri, &headers, Body::empty())
        .await
        .expect("node 2 answers")
        .expect_err("node 1 didn't answer");
    assert_eq!(refused.code, crate::api::Code::Busy);
    let answer = refused.into_response();
    assert_eq!(answer.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = axum::body::to_bytes(answer.into_body(), 4096)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["error"]["code"], "busy");
    assert_eq!(body["error"]["retryable"], true);
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("didn't answer"),
        "{body}"
    );
}

/// A request of `--dev`'s browser's (the dev user) to `state`'s router: its status and JSON body.
async fn dev_call(
    state: &AppState,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    use tower::ServiceExt;
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("host", state.config.listen.to_string())
        .header("content-type", "application/json")
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
        .unwrap();
    let answer = crate::http::router(state.clone())
        .oneshot(request)
        .await
        .unwrap();
    let status = answer.status();
    let bytes = http_body_util::BodyExt::collect(answer.into_body())
        .await
        .unwrap()
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A run that node 1 drives is listed by node 2 from the store, its events followed
/// there within a second of happening; a command sent to node 2 (a message, a stop) is carried to
/// node 1, which acts on it; and once it has ended, any node answers for it from the store.
#[tokio::test]
async fn a_run_is_listed_followed_and_steered_through_another_node() {
    let dir = tempfile::tempdir().unwrap();
    let n1 = node(dir.path(), 1).await;
    let n2 = node(dir.path(), 2).await;
    let spec = crate::runs::Spec {
        task: "Print salsa".into(),
        target: "hello".into(),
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
    let run = n1
        .runs
        .started_for_test(&n1, "dev", spec, crate::runs::State::Asking)
        .await;
    assert_eq!(
        relay::run_elsewhere(&n2, &run.id).await.as_deref(),
        Some("n1")
    );
    assert_eq!(relay::run_elsewhere(&n1, &run.id).await, None);

    // Node 2 lists it, as node 1 says it is.
    let (status, list) = dev_call(&n2, "GET", "/api/v1/runs", None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["items"][0]["id"], run.id.as_str());
    assert_eq!(list["items"][0]["state"], "asking");
    assert_eq!(list["next_cursor"], Value::Null);

    // A follower on node 2 hears node 1's next event within a second.
    let events = format!("/api/v1/runs/{}/events", run.id);
    let (_, first) = dev_call(&n2, "GET", &events, None).await;
    let after = first["after"].as_u64().unwrap();
    let follower = {
        let (n2, uri) = (n2.clone(), format!("{events}?after={after}&wait_ms=20000"));
        tokio::spawn(async move {
            let answer = dev_call(&n2, "GET", &uri, None).await;
            (answer, std::time::Instant::now())
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let said = std::time::Instant::now();
    run.event_for_test("model", "Which file?");
    let ((status, heard), at) = follower.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{heard}");
    assert_eq!(heard["events"][0]["text"], "Which file?");
    assert!(
        at - said < std::time::Duration::from_secs(1),
        "{:?}",
        at - said
    );

    // A message sent to node 2 is node 1's run's.
    let messages = format!("/api/v1/runs/{}/messages", run.id);
    let (status, event) = dev_call(
        &n2,
        "POST",
        &messages,
        Some(serde_json::json!({"text": "notes.txt"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{event}");
    assert_eq!(event["kind"], "message");
    let (mine, _) = run.events_after(None, std::time::Duration::ZERO).await;
    assert_eq!(mine.last().unwrap()["text"], "notes.txt");

    // A stop sent to node 2 stops it on node 1. Nothing drives it, so it ends as its driver would.
    let stop = format!("/api/v1/runs/{}/stop", run.id);
    let stopping = {
        let (n2, stop) = (n2.clone(), stop.clone());
        tokio::spawn(async move { dev_call(&n2, "POST", &stop, None).await })
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while run.stop_asked_by().is_none() {
        assert!(
            std::time::Instant::now() < deadline,
            "the stop reached node 1"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(run.stop_asked_by().as_deref(), Some("dev"));
    run.end_for_test();
    let (status, stopped) = stopping.await.unwrap();
    assert_eq!(
        (status, &stopped["state"]),
        (StatusCode::OK, &Value::from("done"))
    );

    // Ended, it is answered from the store by any node: its stop is its end, a message is
    // refused as late, and its events are read there.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let (_, list) = dev_call(&n2, "GET", "/api/v1/runs", None).await;
        if list["items"][0]["state"] == "done" {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{list}");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(relay::run_elsewhere(&n2, &run.id).await, None);
    let (status, again) = dev_call(&n2, "POST", &stop, None).await;
    assert_eq!(
        (status, &again["state"]),
        (StatusCode::OK, &Value::from("done"))
    );
    let (status, late) = dev_call(
        &n2,
        "POST",
        &messages,
        Some(serde_json::json!({"text": "more"})),
    )
    .await;
    assert_eq!(
        (status, &late["code"]),
        (StatusCode::PRECONDITION_FAILED, &Value::from("stale")),
        "{late}"
    );
    let (status, all) = dev_call(&n2, "GET", &events, None).await;
    assert_eq!(status, StatusCode::OK);
    let texts: Vec<&str> = all["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["text"].as_str())
        .collect();
    assert_eq!(texts, ["Print salsa", "Which file?", "notes.txt"]);
    let (status, none) = dev_call(&n2, "GET", "/api/v1/runs/ru-nosuchrun0000/events", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{none}");
}

/// A ticket to watch an agent's session another node holds (a run's desktop, by its
/// handle) is offered no WebTransport, which the relay doesn't carry, so the page watches over WSS,
/// carried; on the session's own node the ticket keeps it.
#[tokio::test]
async fn a_ticket_to_an_agent_s_session_elsewhere_offers_no_webtransport() {
    use salsa_control::ticket::{Attachment, Launch};
    let dir = tempfile::tempdir().unwrap();
    let mut n1 = node(dir.path(), 1).await;
    let mut n2 = node(dir.path(), 2).await;
    for n in [&mut n1, &mut n2] {
        n.webtransport = Some(webtransport(n));
    }
    let handle = "sh-00112233445566778899aabb";
    place(&n1, handle, None).await;
    let watch = |session: &str| Launch {
        principal: salsa_control::Principal::Dev,
        attachment: Attachment::Join {
            session: session.into(),
        },
        login: None,
        unlisted: false,
    };
    let offered = |state: AppState, launch: Launch| async move {
        let mut answer = serde_json::json!({"webtransport": {"certificate_hashes": ["x"]}});
        crate::tickets::route(&state, &launch.attachment, &mut answer, true, None).await;
        answer["webtransport"].clone()
    };
    assert_eq!(offered(n2.clone(), watch(handle)).await, Value::Null);
    assert_eq!(
        offered(n2.clone(), watch(&format!("{handle}/j-1"))).await,
        Value::Null,
        "one of its jobs"
    );
    assert!(offered(n1.clone(), watch(handle)).await.is_object());
    assert!(
        offered(n2.clone(), watch("sh-ffffffffffffffffffffffff"))
            .await
            .is_object()
    );
}

/// A page's launch that joins or resumes a session another node holds is carried to that node,
/// as pages send it: with the page's key, redeemed in the same request. Its ticket offers no
/// WebTransport unless that node has its own URL: on the instance's it could reach any node.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_launch_with_the_page_s_key_is_carried_to_the_session_s_node() {
    use salsa_control::audit::Event;
    let session = "s-0123456789abcdef01234567";
    let jwk = || {
        use salsa_control::oauth::client::ClientKey;
        let key = ClientKey::from_pkcs8(&ClientKey::generate_pkcs8()).unwrap();
        key.jwk().to_value()
    };
    for own in ["", "[node]\nurl = \"https://n1.salsa.example:8443\"\n"] {
        let dir = tempfile::tempdir().unwrap();
        let n1 = node_serving(dir.path(), 1, own, true).await;
        let n2 = node_serving(dir.path(), 2, "", true).await;
        let _hub = crate::hub::Hub::register_live(&n1.sessions, session, "dev", "hello", 1, vec![]);
        n1.db
            .run(move |s| {
                s.audit_append(
                    "dev",
                    session,
                    &Event::SessionOpened {
                        kind: "terminal",
                        target: "hello".into(),
                        ssh_user: String::new(),
                        handle: None,
                        user: None,
                    },
                    1,
                )
            })
            .await
            .unwrap();
        for body in [
            serde_json::json!({"join": session}),
            serde_json::json!({"join": session, "jwk": jwk()}),
            serde_json::json!({"resume": session, "viewer": "v-1", "jwk": jwk()}),
        ] {
            let keyed = body.get("jwk").is_some();
            for n in [&n1, &n2] {
                let (_, before) = n.relay.carried();
                let (status, answer) =
                    dev_call(n, "POST", "/api/v1/launches", Some(body.clone())).await;
                assert!(status.is_success(), "{body}: {status} {answer}");
                let (_, after) = n.relay.carried();
                let from_afar = n.identity.name == "n2";
                assert_eq!(after - before, u64::from(from_afar), "{body}");
                let ticket = &answer["ticket"];
                assert_eq!(ticket.is_object(), keyed, "{answer}");
                if keyed {
                    let offered = ticket["webtransport"].is_object();
                    assert_eq!(offered, !from_afar || !own.is_empty(), "{ticket}");
                }
            }
        }
    }
}

/// A ticket to a session on a node with its own URL names that URL, with the
/// certificate that node's QUIC serves, and the instance's to fall back to: from the session's own
/// node (its `[node] url`) and from another (the store's). A node with none, or gone, is reached
/// through the instance's URL and the relay, as before.
#[tokio::test]
async fn a_ticket_names_the_session_s_node_s_own_url_and_the_instance_s_to_fall_back_to() {
    use salsa_control::nodes::NodeUrl;
    use salsa_control::ticket::Attachment;
    let dir = tempfile::tempdir().unwrap();
    let mut n1 = node_with(
        dir.path(),
        1,
        "[node]\nurl = \"https://N1.salsa.example:8443\"\n",
    )
    .await;
    let mut n2 = node(dir.path(), 2).await;
    for n in [&mut n1, &mut n2] {
        n.webtransport = Some(webtransport(n));
    }
    let sha = |n: &AppState| n.webtransport.as_ref().unwrap().sha256();
    let (on1, on2) = ("sh-00112233445566778899aabb", "sh-ffeeddccbbaa998877665544");
    place(&n1, on1, None).await;
    place(&n2, on2, None).await;
    const INSTANCE: &str = "wss://salsa.example/swp";
    let routed = |state: AppState, session: &str| {
        let attachment = Attachment::Join {
            session: session.into(),
        };
        async move {
            let mut answer =
                serde_json::json!({"webtransport": {"certificate_hashes": [sha(&state)]}});
            crate::tickets::route(
                &state,
                &attachment,
                &mut answer,
                true,
                Some(INSTANCE.into()),
            )
            .await;
            answer
        }
    };
    let direct = |hash: Value| {
        serde_json::json!({
            "url": "wss://n1.salsa.example:8443/swp",
            "fallback_url": INSTANCE,
            "webtransport": hash,
        })
    };
    // On its own node: its own URL and certificate.
    assert_eq!(
        routed(n1.clone(), on1).await,
        direct(serde_json::json!({"certificate_hashes": [sha(&n1)]}))
    );
    // From another: n1 started before its WebTransport did, so the store has no certificate.
    assert_eq!(routed(n2.clone(), on1).await, direct(Value::Null));
    let (id, url) = (
        n1.identity.id.clone(),
        NodeUrl {
            url: "https://n1.salsa.example:8443".into(),
            webtransport: Some(sha(&n1)),
        },
    );
    let written = n2
        .db
        .run(move |s| s.node_url_set("n1", &id, Some(&url)))
        .await
        .unwrap();
    assert!(written);
    assert_eq!(
        routed(n2.clone(), on1).await,
        direct(serde_json::json!({"certificate_hashes": [sha(&n1)]}))
    );
    // n2 has no URL: the instance's, over WSS, carried.
    let relayed = serde_json::json!({"url": INSTANCE, "fallback_url": null, "webtransport": null});
    assert_eq!(routed(n1.clone(), on2).await, relayed);
    // n1 gone (and beating no more): so is its URL.
    n1.shutdown.cancel();
    n2.db
        .run(|s| s.set_node_seen_for_test("n1", 0))
        .await
        .unwrap();
    assert_eq!(routed(n2.clone(), on1).await, relayed);
}

/// A node gone silent is given up by one of the others, though two try at
/// once. That one closes its sessions `node_lost` and drives its runs from the store, each once,
/// with a `resumed` event; the node given up writes nothing of a run again, its beat is refused,
/// and it stops, its audit forgetting the sessions the other closed.
#[tokio::test]
async fn a_node_given_up_has_one_other_drive_its_runs_and_writes_none_of_them() {
    use salsa_control::audit::Event;
    let dir = tempfile::tempdir().unwrap();
    let n1 = node(dir.path(), 1).await;
    let n2 = node(dir.path(), 2).await;
    let n3 = node(dir.path(), 3).await;
    let spec = crate::runs::Spec {
        task: "Print salsa".into(),
        target: "hello".into(),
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
    let run = n1
        .runs
        .started_for_test(&n1, "dev", spec, crate::runs::State::Asking)
        .await;
    run.event_for_test("model", "Which file?");
    run.kept_now(&n1.db).await.unwrap();
    n1.db
        .run(|s| {
            s.audit_append(
                "dev",
                "s-n1",
                &Event::SessionOpened {
                    kind: "terminal",
                    target: "hello".into(),
                    ssh_user: String::new(),
                    handle: None,
                    user: None,
                },
                1,
            )
        })
        .await
        .unwrap();

    // Silent for 20 s: node 2 and node 3 both try to give it up, and one does.
    let at = n2.db.run(|s| s.store_clock_ms()).await.unwrap();
    n2.db
        .run(move |s| s.set_node_seen_for_test("n1", at - 20_000))
        .await
        .unwrap();
    let lost_after = salsa_control::nodes::GONE_AFTER;
    tokio::join!(
        crate::cluster::give_up_silent(&n2, at, 0, lost_after),
        crate::cluster::give_up_silent(&n3, at, 0, lost_after),
    );
    let holders: Vec<&AppState> = [&n2, &n3]
        .into_iter()
        .filter(|n| n.runs.holds(&run.id))
        .collect();
    assert_eq!(holders.len(), 1, "one node drives the run");
    let driver = holders[0].identity.name.clone();
    let id = run.id.clone();
    let listed = n2
        .db
        .run(move |s| s.run_listed(&id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(listed.node.as_deref(), Some(driver.as_str()));
    let id = run.id.clone();
    let kinds = |n: &AppState| {
        let (db, id) = (n.db.clone(), id.clone());
        async move {
            let kept = db.run(move |s| s.kept_run(&id)).await.unwrap().unwrap();
            kept.events
                .iter()
                .filter_map(|(_, e)| serde_json::from_str::<Value>(e).ok())
                .filter_map(|e| e["kind"].as_str().map(str::to_owned))
                .collect::<Vec<_>>()
        }
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !kinds(&n2).await.contains(&"resumed".to_owned()) {
        assert!(
            std::time::Instant::now() < deadline,
            "{:?}",
            kinds(&n2).await
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    // Its session is closed once, node_lost.
    let closes = n2
        .db
        .run(|s| s.audit_find(&Default::default(), None, true, 1000))
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "session.closed" && e.subject == "s-n1")
        .map(|e| e.detail["reason"].clone())
        .collect::<Vec<_>>();
    assert_eq!(closes, [Value::from("node_lost")]);
    // A resume of it is told the session ended with its node; of another's, nothing.
    use salsa_control::Principal;
    assert!(crate::swp::lost_to(&n3, &Principal::Dev, "s-n1").await);
    assert!(!crate::swp::lost_to(&n3, &Principal::User("u-other".into()), "s-n1").await);

    // Node 1 still holds the run in memory: what it says now isn't written, and its write fails.
    run.event_for_test("model", "late");
    let refused = run.kept_now(&n1.db).await.unwrap_err().to_string();
    assert!(refused.contains("driven by the node"), "{refused}");
    let after = kinds(&n2).await;
    assert_eq!(
        after.iter().filter(|k| *k == "resumed").count(),
        1,
        "{after:?}"
    );
    let texts = {
        let (db, id) = (n2.db.clone(), run.id.clone());
        let kept = db.run(move |s| s.kept_run(&id)).await.unwrap().unwrap();
        kept.events
            .iter()
            .filter_map(|(_, e)| serde_json::from_str::<Value>(e).ok())
            .filter_map(|e| e["text"].as_str().map(str::to_owned))
            .collect::<Vec<_>>()
    };
    assert!(!texts.contains(&"late".to_owned()), "{texts:?}");

    // Its beat is refused as given up; it stops.
    let (name, node_id) = (n1.identity.name.clone(), n1.identity.id.clone());
    let beat = n1
        .db
        .run(move |s| s.node_beat(&name, &node_id, 0, Default::default()))
        .await
        .unwrap();
    assert_eq!(beat, salsa_control::nodes::Beat::GivenUp);
    crate::cluster::given_up(&n1);
    assert!(n1.trust.given_up.is_cancelled());
}

/// A WebSocket to `state`'s node at `path`, as a Salsa client opens one: TLS, and its token.
async fn client_ws(
    state: &AppState,
    path: &str,
    token: &str,
) -> tokio_tungstenite::WebSocketStream<tokio_rustls::client::TlsStream<tokio::net::TcpStream>> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let tcp = tokio::net::TcpStream::connect(state.config.listen)
        .await
        .unwrap();
    let name = rustls::pki_types::ServerName::try_from("salsa-node").unwrap();
    let tls = Relay::new(None)
        .unwrap()
        .connector()
        .connect(name, tcp)
        .await
        .unwrap();
    let mut request = format!("wss://{}{path}", state.config.listen)
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    tokio_tungstenite::client_async(request, tls)
        .await
        .unwrap()
        .0
}

/// The next stream asked for on a client's link, within 5 s of the message before. Only pings and
/// the server's certificate, named ([`crate::tls::name_to_clients`]), may come before it.
async fn next_open<S>(link: &mut tokio_tungstenite::WebSocketStream<S>) -> Value
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;
    loop {
        let m = tokio::time::timeout(std::time::Duration::from_secs(5), link.next())
            .await
            .expect("a message within 5 s")
            .expect("the link open")
            .unwrap();
        if let Message::Text(text) = m {
            let said: Value = serde_json::from_str(&text).unwrap();
            if said.get("open").is_some() {
                return said;
            }
            assert!(said["certificate"]["sha256"].is_string(), "{said}");
        }
    }
}

/// The close code a client's link ends with, within 5 s.
async fn closed_with<S>(link: &mut tokio_tungstenite::WebSocketStream<S>) -> Option<u16>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match tokio::time::timeout_at(deadline, link.next()).await {
            Ok(Some(Ok(Message::Close(frame)))) => return frame.map(|f| u16::from(f.code)),
            Ok(Some(Ok(_))) => {}
            _ => return None,
        }
    }
}

/// A Salsa client linked to node 1 is reached from node 2. Node 2's open goes to
/// node 1, which sends it down the link; the stream, dialed back to node 1, is carried to node 2,
/// whose id it names, and carries bytes both ways. A client's `failed` on node 1's link reaches
/// node 2's open. A second link of the same enrolment on node 2 ends node 1's (4002), and an
/// enrolment through node 1 then ends node 2's (4001), each through the clients' events within
/// 5 s. `POST /cluster/client` with no node's hello is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_linked_to_one_node_is_reached_from_another() {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message;
    let dir = tempfile::tempdir().unwrap();
    let n1 = node(dir.path(), 1).await;
    let n2 = node(dir.path(), 2).await;
    let entry = crate::salsa_client::tests::client_entry("box");
    let token = n1
        .db
        .run(move |s| {
            s.add_target(&entry, true, 1)
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            let now = salsa_control::store::now();
            let code = s.client_code("box", "u-admin", now)?.unwrap();
            Ok(s.enrol_client(&code.code.display(), "pc", now)?.unwrap())
        })
        .await
        .unwrap()
        .token
        .to_string();

    let mut link = client_ws(&n1, "/client/link", &token).await;
    let placed = {
        let db = n2.db.clone();
        move || {
            let db = db.clone();
            async move {
                db.run(|s| s.client_link_node("box"))
                    .await
                    .unwrap()
                    .map(|(n, _)| n)
            }
        }
    };
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while placed().await.as_deref() != Some("n1") {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the link wasn't placed"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    // Node 2 opens a desktop stream: asked on node 1's link, dialed back to node 1, carried to 2.
    let opening = {
        let n2 = n2.clone();
        tokio::spawn(async move {
            crate::salsa_client::open_elsewhere(&n2, "box", crate::salsa_client::Stream::Desktop)
                .await
        })
    };
    let open = next_open(&mut link).await;
    let id = open["open"].as_str().unwrap().to_owned();
    assert!(id.ends_with(".n2"), "{open}");
    assert!(open.get("stream").is_none(), "{open}");
    let mut back = client_ws(&n1, &format!("/client/stream/{id}"), &token).await;
    let mut ws = opening.await.unwrap().unwrap().ws;
    back.send(Message::Binary(b"RFB 003.008\n".to_vec().into()))
        .await
        .unwrap();
    match ws.recv().await {
        Some(Ok(axum::extract::ws::Message::Binary(b))) => assert_eq!(&b[..], b"RFB 003.008\n"),
        other => panic!("node 2's stream got {other:?}"),
    }
    ws.send(axum::extract::ws::Message::Binary(b"back".to_vec().into()))
        .await
        .unwrap();
    loop {
        use futures_util::StreamExt;
        match back.next().await {
            Some(Ok(Message::Binary(b))) => {
                assert_eq!(&b[..], b"back");
                break;
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            other => panic!("the client's stream got {other:?}"),
        }
    }

    // A shell the client can't open: its word on node 1's link reaches node 2's open.
    let opening = {
        let n2 = n2.clone();
        tokio::spawn(async move {
            crate::salsa_client::open_elsewhere(&n2, "box", crate::salsa_client::Stream::Shell)
                .await
                .map(|_| ())
        })
    };
    let open = next_open(&mut link).await;
    assert_eq!(open["stream"], "ssh", "{open}");
    let failed = serde_json::json!({"failed": open["open"], "message": "no sshd here"});
    link.send(Message::Text(failed.to_string().into()))
        .await
        .unwrap();
    let e = opening.await.unwrap().unwrap_err();
    assert!(e.contains("no sshd here"), "{e}");

    // No node's hello: refused.
    let (mut send, _) = raw(&n1).await;
    let (status, body) = ask(
        &mut send,
        Request::post("/cluster/client")
            .header("host", "salsa.test")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"target": "box", "open": "st-1.n2"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("not_a_node")),
        "{body}"
    );

    // One link for a target: a second on node 2 ends node 1's.
    let mut second = client_ws(&n2, "/client/link", &token).await;
    assert_eq!(
        closed_with(&mut link).await,
        Some(crate::salsa_client::CLOSE_REPLACED)
    );
    // Enrolled again through node 1: node 2's link is shut out.
    n1.db
        .run(|s| {
            let now = salsa_control::store::now();
            let code = s.client_code("box", "u-admin", now)?.unwrap();
            s.enrol_client(&code.code.display(), "pc2", now)
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        closed_with(&mut second).await,
        Some(crate::salsa_client::CLOSE_REMOVED)
    );
}

/// A VNC desktop target, and the frame budget's `desktops`.
fn desk(desktops: u32) -> String {
    format!(
        "[[target]]\nname = \"desk\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\nport = 9\n\n\
         [budget]\ndesktops = {desktops}\n"
    )
}

/// Waits until the store says node `name` has `desktops` left.
async fn room_is(state: &AppState, name: &str, desktops: u32) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let n = name.to_owned();
        let row = state.db.run(move |s| s.node(&n)).await.unwrap();
        if row
            .as_ref()
            .is_some_and(|r| !r.gone && r.desktops == desktops)
        {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{name}'s room never {desktops}: {row:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// A desktop a full node has no room for opens on the node up with the most
/// room, as their rows say, each written as its room changes: a person's (its launch offered no
/// WebTransport, which the relay doesn't carry), an agent's open, a run's start. A terminal, or a
/// node with room, keeps its own; with every node up full, the open is this node's, refused as
/// every node's; a gone node is given nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_desktop_a_full_node_has_no_room_for_opens_on_the_node_with_the_most() {
    use salsa_control::ticket::{Attachment, Launch};
    let dir = tempfile::tempdir().unwrap();
    let mut n1 = node_with(dir.path(), 1, &desk(1)).await;
    let n2 = node_with(dir.path(), 2, &desk(2)).await;
    let n3 = node_with(dir.path(), 3, &desk(1)).await;
    n1.webtransport = Some(webtransport(&n1));
    for n in [&n1, &n2, &n3] {
        crate::cluster::beat(n);
    }
    room_is(&n1, "n2", 2).await;
    room_is(&n1, "n3", 1).await;
    // n1 has room: its desktops are its own.
    assert_eq!(placement_of(&n1, "desk").await, None);
    let _full = n1.budget.admit("u").unwrap();
    let open = |target: &str| Launch {
        principal: salsa_control::Principal::Dev,
        attachment: Attachment::Open {
            target: target.into(),
        },
        login: None,
        unlisted: false,
    };
    let offered = |state: AppState, launch: Launch| async move {
        let mut answer = serde_json::json!({"webtransport": {"certificate_hashes": ["x"]}});
        crate::tickets::route(&state, &launch.attachment, &mut answer, true, None).await;
        answer["webtransport"].clone()
    };
    let run = |body: &str| {
        let (state, body) = (n1.clone(), body.to_owned());
        async move { relay::run_desktop_elsewhere(&state, body.as_bytes()).await }
    };
    // n1 is full: its desktops go to n2, which has the most room, then n3.
    assert_eq!(placement_of(&n1, "desk").await.as_deref(), Some("n2"));
    assert_eq!(offered(n1.clone(), open("desk")).await, Value::Null);
    let both = vec!["n2".to_owned(), "n3".to_owned()];
    assert_eq!(
        relay::open_elsewhere(&n1, "", None, Some("desk")).await,
        Some(relay::Carry::Place(both.clone()))
    );
    assert_eq!(run(r#"{"task":"t","target":"desk"}"#).await, both);
    assert_eq!(
        run(r#"{"task":"t","targets":["hello","desk"]}"#).await,
        both
    );
    // A terminal takes no place: its open is n1's, and keeps WebTransport.
    assert_eq!(placement_of(&n1, "hello").await, None);
    assert!(offered(n1.clone(), open("hello")).await.is_object());
    assert_eq!(
        relay::open_elsewhere(&n1, "", None, Some("hello")).await,
        None
    );
    assert!(run(r#"{"task":"t","target":"hello"}"#).await.is_empty());
    // More targets than a run may have: this node's to refuse, read no further.
    let many = vec!["desk"; crate::runs_api::MAX_TARGETS + 1];
    let body = serde_json::json!({"task": "t", "targets": many}).to_string();
    assert!(run(&body).await.is_empty());
    assert!(run("not a run").await.is_empty());
    // A node with room keeps its own.
    assert_eq!(placement_of(&n2, "desk").await, None);
    // n2 takes two desktops: its row says so at once, and n1's next goes to n3.
    let taken = [n2.budget.admit("u").unwrap(), n2.budget.admit("u").unwrap()];
    room_is(&n1, "n2", 0).await;
    assert_eq!(placement_of(&n1, "desk").await.as_deref(), Some("n3"));
    // n3 full too: every node up is full, and the open is n1's.
    let more = n3.budget.admit("u").unwrap();
    room_is(&n1, "n3", 0).await;
    assert_eq!(placement_of(&n1, "desk").await, None);
    assert!(offered(n1.clone(), open("desk")).await.is_object());
    let refused = n1.budget.admit("u").unwrap_err();
    let words = crate::placement::at_capacity(&n1.db, &refused).await;
    assert!(words.starts_with("every node of the instance"), "{words}");
    // One of n2's closes: the next is n2's again.
    drop(taken);
    room_is(&n1, "n2", 2).await;
    assert_eq!(placement_of(&n1, "desk").await.as_deref(), Some("n2"));
    // n2 gone: given nothing, though its row has room.
    let id = n2.identity.id.clone();
    n1.db.run(move |s| s.node_stopped("n2", &id)).await.unwrap();
    assert_eq!(placement_of(&n1, "desk").await, None);
    drop(more);
    room_is(&n1, "n3", 1).await;
    assert_eq!(placement_of(&n1, "desk").await.as_deref(), Some("n3"));
}

/// The first node a desktop on `target` opened through `state`'s node is carried to, if any.
async fn placement_of(state: &AppState, target: &str) -> Option<String> {
    crate::placement::desktop_nodes(state, target)
        .await
        .into_iter()
        .next()
}

/// While another node is up, an agent's `[limits] sessions` and
/// `calls_per_minute` hold for the instance: its sessions and opens on every node counted, and its
/// calls out of one bucket, whichever node takes them. A node alone counts its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_s_limits_hold_across_the_nodes() {
    let limits = "[limits]\nsessions = 2\ncalls_per_minute = 6\n";
    let dir = tempfile::tempdir().unwrap();
    let n1 = node_with(dir.path(), 1, limits).await;
    let n2 = node_with(dir.path(), 2, limits).await;
    for n in [&n1, &n2] {
        n.limits.set_others_up(1);
    }
    let a = n1.limits.open_anywhere(&n1.agents, "dev").await.unwrap();
    let b = n2.limits.open_anywhere(&n2.agents, "dev").await.unwrap();
    let refused = n2
        .limits
        .open_anywhere(&n2.agents, "dev")
        .await
        .unwrap_err();
    assert_eq!(refused.code, crate::api::Code::RateLimited);
    assert_eq!(refused.limited.unwrap().limit, "sessions");
    assert!(n1.limits.open_anywhere(&n1.agents, "dev").await.is_err());
    // Another agent's are its own.
    let _other = n1.limits.open_anywhere(&n1.agents, "sp-1").await.unwrap();
    // One ends: its claim goes, and the next opens on either node.
    drop(a);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    let c = loop {
        if let Ok(c) = n2.limits.open_anywhere(&n2.agents, "dev").await {
            break c;
        }
        assert!(tokio::time::Instant::now() < deadline, "a's claim stayed");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    assert!(n1.limits.open_anywhere(&n1.agents, "dev").await.is_err());
    drop((b, c));

    // Calls: 6 a minute through both nodes, not 6 on each.
    for i in 0..6 {
        let n = if i % 2 == 0 { &n1 } else { &n2 };
        n.limits.call_anywhere("dev").await.unwrap();
    }
    for n in [&n1, &n2] {
        let e = n.limits.call_anywhere("dev").await.unwrap_err();
        assert_eq!(e.limited.unwrap().limit, "calls_per_minute");
    }
    // Alone, a node counts its own: its bucket is full.
    n1.limits.set_others_up(0);
    n1.limits.call_anywhere("dev").await.unwrap();
}

/// The dialer's `Node` of [`Nodes`], but one node's link can't be made: a node gone silent, not
/// yet gone.
struct Silent(Nodes, &'static str);

impl Egress for Silent {
    fn dial<'a>(&'a self, host: &'a str, port: u16) -> Dialing<'a> {
        self.0.dial(host, port)
    }

    fn node<'a>(&'a self, name: &'a str) -> Dialing<'a> {
        if name == self.1 {
            return Box::pin(async { Err(crate::oauth::cimd::refused_for_tests("silent")) });
        }
        self.0.node(name)
    }
}

/// Writes node `state`'s row as a beat would, saying it has `desktops` and `units` left whatever
/// its ledger has: a row one change behind.
async fn row_says(state: &AppState, desktops: u32, units: u32) {
    let (name, id) = (state.identity.name.clone(), state.identity.id.clone());
    let clock = state.identity.clock_ms();
    let room = salsa_control::nodes::Room {
        sessions: 0,
        desktops,
        encode_units: units,
    };
    state
        .db
        .run(move |s| s.node_beat(&name, &id, clock, room))
        .await
        .unwrap();
}

/// The rows are a hint, each node's ledger the truth. A desktop opened
/// through a full node is carried to the nodes with room in turn: one whose row says it has room
/// but whose ledger has none answers so before the open is authenticated, a node the link can't
/// reach is passed over, and the next with room takes it, holding a place for it that the open,
/// and nothing else, takes. A person's (its SWP connection), an agent's (MCP and REST) and a
/// run's start alike. No node with room left: the open is this node's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_desktop_open_a_node_has_no_room_for_goes_to_the_next_node_with_room() {
    use crate::oauth::cimd::Egress as _;
    let dir = tempfile::tempdir().unwrap();
    let mut n1 = node_with(dir.path(), 1, &desk(1)).await;
    let n2 = node_with(dir.path(), 2, &desk(1)).await;
    let n3 = node_with(dir.path(), 3, &desk(1)).await;
    let n4 = node_with(dir.path(), 4, &desk(1)).await;
    // n1's link to n4 can't be made.
    n1.relay = Arc::new(Relay::new(Some(Arc::new(Silent(Nodes(n1.db.clone()), "n4")))).unwrap());
    assert!(Silent(Nodes(n1.db.clone()), "n4").node("n4").await.is_err());
    let _n1_full = n1.budget.admit("u").unwrap();
    // n2's row says a place is left, though its ledger has none (an open on it a moment ago);
    // n4's too, and it is silent. n3 has room, and the least of the three.
    let _n2_full = n2.budget.admit("u").unwrap();
    row_says(&n2, 1, 999).await;
    row_says(&n4, 1, 500).await;
    row_says(&n3, 1, 1).await;
    let order = crate::placement::desktop_nodes(&n1, "desk").await;
    assert_eq!(order, ["n2", "n4", "n3"]);

    // An agent's open, MCP: carried past n2 (no room) and n4 (no link) to n3, which holds a place
    // and then refuses the token itself.
    let open = br#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"session_open","arguments":{"target":"desk"}}}"#;
    let length = open.len().to_string();
    let (method, uri, headers) = agent_request(
        "/mcp",
        &[
            ("mcp-name", "session_open"),
            ("authorization", "DPoP not-a-token"),
            ("content-length", &length),
        ],
    );
    let bytes = axum::body::Bytes::from_static(open);
    let (node, answer) = relay::carry_placed(&n1, &order, &method, &uri, &headers, &bytes)
        .await
        .expect("a node with room took it");
    assert_eq!(node, "n3");
    let answer = answer.expect("n3's answer");
    assert_eq!(answer.status(), StatusCode::UNAUTHORIZED);
    assert!(!crate::placement::no_room(answer.headers()));
    // The same through mcp::carry: n3's answer, not n2's refusal.
    let answer = crate::mcp::carry(&n1, &method, &uri, &headers, Body::from(&open[..]))
        .await
        .expect("carried");
    assert_eq!(answer.status(), StatusCode::UNAUTHORIZED);
    // Its place went with the request: n3 has its room back.
    assert_eq!(n3.budget.room().0, 1);
    // n2 alone: no node took it, and the open is n1's.
    let n2_only = ["n2".to_owned()];
    assert!(
        relay::carry_placed(&n1, &n2_only, &method, &uri, &headers, &bytes)
            .await
            .is_none()
    );

    // REST's open: the same.
    let rest = br#"{"target":"desk"}"#;
    let length = rest.len().to_string();
    let (method, uri, headers) = agent_request(
        "/api/v1/sessions",
        &[
            ("authorization", "DPoP not-a-token"),
            ("content-length", &length),
        ],
    );
    let answer = crate::api::carry(&n1, &method, &uri, &headers, Body::from(&rest[..]))
        .await
        .expect("carried")
        .expect("n3's answer");
    assert_eq!(answer.status(), StatusCode::UNAUTHORIZED);

    // A run's start: n3 takes it, and answers it itself (a run names its provider).
    let start = br#"{"task":"t","target":"desk"}"#;
    let (method, uri, headers) = agent_request(
        "/api/v1/runs",
        &[
            ("host", &n1.config.listen.to_string()),
            ("content-type", "application/json"),
        ],
    );
    let (node, answer) = relay::carry_placed(
        &n1,
        &order,
        &method,
        &uri,
        &headers,
        &axum::body::Bytes::from_static(start),
    )
    .await
    .expect("a node with room took it");
    assert_eq!(node, "n3");
    let answer = answer.unwrap();
    assert_eq!(answer.status(), StatusCode::BAD_REQUEST, "{answer:?}");

    // A person's: the SWP upgrade, carried past n2 and n4 to n3, which holds a place for the
    // connection's open while it lasts, and nothing else takes it.
    let mut upgrade_headers = axum::http::HeaderMap::new();
    upgrade_headers.insert("host", n1.config.listen.to_string().parse().unwrap());
    let upgrade = relay::Upgrade::of(&"/swp".parse().unwrap(), &upgrade_headers).unwrap();
    let (node, remote) = relay::open_ws_placed(&n1, &order, &upgrade)
        .await
        .expect("n3 took the connection");
    assert_eq!(node, "n3");
    assert_eq!(n3.budget.room().0, 0, "a place held for the connection");
    assert!(n3.budget.admit("u").is_err());
    let (node, answer) = relay::carry_placed(&n1, &order, &method, &uri, &headers, &bytes)
        .await
        .map_or((String::new(), true), |(n, _)| (n, false));
    assert!(answer, "no node had room left, yet {node} took an open");
    assert!(relay::open_ws_placed(&n1, &order, &upgrade).await.is_none());
    // The connection ends: its place goes with it.
    drop(remote);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while n3.budget.room().0 == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the place outlived the connection"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// A recording's reads are carried to the node whose spool has it: node 2
/// answers node 1's recording as node 1 does. Node 1's file and anchor log, which another node's
/// `salsa recording` reads (`POST /cluster/recording`), are given over a link alone, with the
/// anchor key's public key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recording_is_read_through_any_node_and_its_file_over_a_link_alone() {
    use base64::Engine as _;
    let dir = tempfile::tempdir().unwrap();
    let n1 = node(dir.path(), 1).await;
    let n2 = node(dir.path(), 2).await;
    let id = "s-00000000000000000000c1c1";
    crate::http::tests::recording_of(
        &n1,
        id,
        "dev",
        "2026-12-10T12:00:00Z",
        "terminal",
        "hello",
        &[(1000, salsa_rec::kind::OUTPUT, b"ON-NODE-1\r\n".to_vec())],
    )
    .await;
    let spooled = |state: &AppState| {
        salsa_rec::recording_path(&crate::recording::spool_dir(&state.config.state_dir), id)
    };
    assert!(spooled(&n1).exists() && !spooled(&n2).exists());

    // Node 2 reads it as node 1 does: verified there, its cast and records, and its lines (an ended
    // session's: 409 `history_unavailable` from node 1, where node 2 alone would say 503).
    let get = |state: &AppState, path: String| {
        let (state, path) = (state.clone(), path);
        async move {
            let url = format!("https://{}{path}", state.config.listen);
            let request = Request::get(&path)
                .header("host", state.config.listen.to_string())
                .header("origin", url.trim_end_matches(&path).to_owned())
                .header("sec-fetch-site", "same-origin")
                .body(Body::empty())
                .unwrap();
            let (mut send, _) = raw(&state).await;
            send.ready().await.unwrap();
            let answer = send.send_request(request).await.unwrap();
            let status = answer.status();
            let bytes = http_body_util::BodyExt::collect(answer.into_body())
                .await
                .unwrap()
                .to_bytes();
            (status, bytes)
        }
    };
    for (path, want) in [
        (format!("/api/v1/recordings/{id}"), StatusCode::OK),
        (format!("/api/v1/recordings/{id}/cast"), StatusCode::OK),
        (format!("/api/v1/recordings/{id}/records"), StatusCode::OK),
        (
            format!("/api/v1/recordings/{id}/lines?first=0&count=1"),
            StatusCode::CONFLICT,
        ),
        // A terminal's has no display checkpoint: its node says so (this one would say where it
        // is).
        (
            format!("/api/v1/recordings/{id}/checkpoint?at_ms=0"),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let (s1, b1) = get(&n1, path.clone()).await;
        let (s2, b2) = get(&n2, path.clone()).await;
        assert_eq!(s1, want, "{path} at node 1: {b1:?}");
        assert_eq!((s2, &b2), (s1, &b1), "{path} at node 2");
    }

    // Its file, asked with no node's hello: refused.
    let asked = |part: &str| {
        Request::post("/cluster/recording")
            .header("host", "salsa.test")
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::json!({"recording": id, "part": part}).to_string(),
            ))
            .unwrap()
    };
    let (mut send, _) = raw(&n1).await;
    let (status, body) = ask(&mut send, asked("file")).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("not_a_node")),
        "{body}"
    );

    // Over node 2's link: the file as it is in node 1's spool, and the anchor log with its key.
    let (mut link, binding) = raw(&n1).await;
    let hello = hello_from("n2", &binding);
    let signature = n2.keys.sign_hello(&hello).await.unwrap();
    let (status, body) = ask(&mut link, hello_request(&hello, &signature)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    link.ready().await.unwrap();
    let answer = link.send_request(asked("file")).await.unwrap();
    assert_eq!(answer.status(), StatusCode::OK);
    let file = http_body_util::BodyExt::collect(answer.into_body())
        .await
        .unwrap()
        .to_bytes();
    assert_eq!(file.as_ref(), std::fs::read(spooled(&n1)).unwrap());
    link.ready().await.unwrap();
    let answer = link.send_request(asked("anchors")).await.unwrap();
    assert_eq!(answer.status(), StatusCode::OK);
    let key = answer
        .headers()
        .get(crate::ANCHOR_KEY_HEADER)
        .and_then(|v| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(v.as_bytes())
                .ok()
        })
        .expect("the anchor key's public key");
    assert_eq!(key, n1.keys.anchor_key().await.unwrap());
    let (status, body) = ask(&mut link, asked("nothing")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let gone = Request::post("/cluster/recording")
        .header("host", "salsa.test")
        .header("content-type", "application/json")
        .body(Body::from(
            r#"{"recording": "s-000000000000000000000000", "part": "file"}"#,
        ))
        .unwrap();
    let (status, body) = ask(&mut link, gone).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::NOT_FOUND, Some("not_found")),
        "{body}"
    );
}

/// What reaches a drained node and is new goes to a node that serves. An open of a
/// terminal is carried to the serving node, a run's start is forwarded there (and answered by
/// it), and a place another node asks of the drained one is refused as no room. Undrained, all
/// three are its own again. A drained node with no other serving keeps its opens.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_reaches_a_drained_node_and_is_new_goes_to_a_node_that_serves() {
    use crate::app_api::Op;
    use crate::runs_api::RunOp;
    let dir = tempfile::tempdir().unwrap();
    let n1 = node(dir.path(), 1).await;
    let n2 = node(dir.path(), 2).await;
    let start = br#"{"task":"t","target":"hello"}"#;
    let length = start.len().to_string();
    let run_start = |n: &AppState| {
        let (method, uri, headers) = agent_request(
            "/api/v1/runs",
            &[
                ("host", &n.config.listen.to_string()),
                ("content-type", "application/json"),
                ("content-length", &length),
            ],
        );
        let n = n.clone();
        async move {
            crate::relay::carry_api(
                &n,
                &Op::Run(RunOp::Create),
                &method,
                &uri,
                &headers,
                Body::from(&start[..]),
            )
            .await
        }
    };
    // A place n2 asks of n1 for a run's start, and whether n1 took it.
    let placed = |n2: &AppState| {
        let (method, uri, headers) = agent_request(
            "/api/v1/runs",
            &[
                ("host", &n2.config.listen.to_string()),
                ("content-type", "application/json"),
            ],
        );
        let n2 = n2.clone();
        async move {
            relay::carry_placed(
                &n2,
                &["n1".to_owned()],
                &method,
                &uri,
                &headers,
                &axum::body::Bytes::from_static(start),
            )
            .await
            .map(|(node, _)| node)
        }
    };
    // Serving: its own, and it holds a place another asks of it.
    assert_eq!(placed(&n2).await.as_deref(), Some("n1"));
    assert_eq!(crate::placement::carry_open(&n1, "hello").await, None);
    assert!(
        run_start(&n1).await.is_err(),
        "a serving node's run is its own"
    );

    n1.trust.draining.send_replace(true);
    assert!(!crate::placement::room_here(&n1));
    assert_eq!(
        crate::placement::carry_open(&n1, "hello").await,
        Some(relay::Carry::To("n2".into()))
    );
    let answer = run_start(&n1)
        .await
        .expect("a drained node's run start is carried");
    // n2 answered it: a run that names no provider is refused there.
    assert_eq!(answer.status(), StatusCode::BAD_REQUEST, "{answer:?}");
    // A place another node asks of the drained one: refused as no room, so it is the asker's.
    assert!(placed(&n2).await.is_none(), "a drained node held a place");
    // n2 drained too: no node serves, and n1 keeps what reaches it.
    n2.db
        .run(|s| s.node_drain("n2", "frank", true))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(crate::placement::carry_open(&n1, "hello").await, None);

    n1.trust.draining.send_replace(false);
    assert!(run_start(&n1).await.is_err(), "undrained, its own again");
}

/// A file address works at any node: a computer that opens it at node 2 gets a file of the
/// session on node 1, and sends one back, with every byte through both nodes as it comes; and
/// closed, it is over at both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_address_is_carried_to_the_session_s_node_both_ways() {
    use crate::files::session::{Kind, Played, SessionFiles, Whose};
    use salsa_control::audit::Event;
    use salsa_proto::files::FilesMessage;
    use serde_json::json;
    const SESSION: &str = "s-0123456789abcdef01234567";
    const SIZE: usize = 5 * 1024 * 1024 + 1;

    async fn at(
        state: &AppState,
        method: &str,
        path: &str,
        body: Body,
    ) -> axum::response::Response {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("host", state.config.listen.to_string())
            .header("accept", "*/*")
            .header("content-type", "application/json")
            .body(body)
            .unwrap();
        let answer = tower::ServiceExt::oneshot(crate::http::router(state.clone()), request);
        answer.await.unwrap()
    }
    async fn all(answer: axum::response::Response) -> Vec<u8> {
        let body = http_body_util::BodyExt::collect(answer.into_body()).await;
        body.unwrap().to_bytes().to_vec()
    }

    let dir = tempfile::tempdir().unwrap();
    let n1 = node(dir.path(), 1).await;
    let mut n2 = node(dir.path(), 2).await;
    // The nodes of an instance have one key for what the store holds.
    n2.db = n1.db.clone();
    let _hub = crate::hub::Hub::register_live(&n1.sessions, SESSION, "dev", "hello", 1, vec![]);
    let whose = Whose {
        actor: "dev".into(),
        session: SESSION.into(),
        user: None,
        target: "hello".into(),
        kind: Kind::Vnc,
    };
    let (files, played) = SessionFiles::played(n1.files_setup(), whose, false);
    let Played {
        adapter: _adapter,
        says: _says,
        mut page,
    } = played;
    {
        let mut hubs = n1.sessions.lock().unwrap();
        let hub = hubs.get_mut(SESSION).unwrap();
        hub.opener = Some(Arc::new(salsa_control::Principal::Dev));
        hub.files = Some(files);
    }
    let opened = Event::SessionOpened {
        kind: "vnc",
        target: "hello".into(),
        ssh_user: String::new(),
        handle: None,
        user: None,
    };
    let written = n1
        .db
        .run(move |s| s.audit_append("dev", SESSION, &opened, 1));
    written.await.unwrap();

    let api = |path: &str| format!("/api/v1/live-sessions/{SESSION}/{path}");
    let (status, made) = dev_call(&n2, "POST", &api("link"), None).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let url = made["url"].as_str().unwrap();
    let path = url[url.find("/f/").unwrap()..].to_owned();
    assert_eq!(
        at(&n2, "GET", &path, Body::empty()).await.status(),
        StatusCode::OK
    );

    // To the remote: node 2 is asked by both, the page and the remote.
    let data: Vec<u8> = (0..SIZE).map(|i| (i / 251 + i) as u8).collect();
    let body = json!({"direction": "upload", "way": "link",
        "files": [{"name": "a b.bin", "size": SIZE}]});
    let (status, t) = dev_call(&n2, "POST", &api("transfers"), Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{t}");
    let read = tokio::spawn({
        let (n2, path) = (n2.clone(), format!("{path}/get"));
        async move { all(at(&n2, "GET", &path, Body::empty()).await).await }
    });
    let part = api(&format!(
        "transfers/{}/files/0?offset=",
        t["id"].as_str().unwrap()
    ));
    while !read.is_finished() {
        let message = tokio::time::timeout(std::time::Duration::from_millis(50), page.recv());
        let Ok(Some(FilesMessage::Wanted { offset, until, .. })) = message.await else {
            continue;
        };
        // As the page does it: each answer says how far to go on.
        let (mut from, mut until) = (offset, until);
        while from < until {
            let end = until.min(from + (1 << 20));
            let piece = data[from as usize..end as usize].to_vec();
            let put = at(&n2, "POST", &format!("{part}{from}"), piece.into()).await;
            assert!(put.status().is_success(), "{}", put.status());
            let answer: Value = serde_json::from_slice(&all(put).await).unwrap();
            (from, until) = (end, answer["until"].as_u64().unwrap());
        }
    }
    assert!(read.await.unwrap() == data);

    // And back.
    let put = tokio::spawn({
        let (n2, path, data) = (n2.clone(), format!("{path}/back.bin"), data.clone());
        async move { at(&n2, "PUT", &path, data.into()).await.status() }
    });
    let offer = loop {
        match page.recv().await.unwrap() {
            FilesMessage::Copied { offer, .. } => break offer,
            _ => continue,
        }
    };
    let body = json!({"direction": "download", "way": "link", "offer": offer});
    let (status, t) = dev_call(&n2, "POST", &api("transfers"), Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{t}");
    let got = at(&n2, "GET", t["url"].as_str().unwrap(), Body::empty()).await;
    assert!(all(got).await == data);
    assert_eq!(put.await.unwrap(), StatusCode::OK);

    let (status, _) = dev_call(&n2, "POST", &api("link/close"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    for n in [&n1, &n2] {
        let over = at(n, "GET", &path, Body::empty()).await;
        assert_eq!(over.status(), StatusCode::NOT_FOUND);
    }
}
