//! The front's tests, with a scripted upstream: no network.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use super::*;

/// One upstream exchange the front started: its message, where its answer's lines go, and its
/// end (dropped when the test is done with it).
struct Exchange {
    message: Value,
    out: Out,
    _done: oneshot::Sender<()>,
}

impl Exchange {
    /// Answers with `result`, as JSON-RPC, and ends the exchange.
    fn result(self, result: Value) -> Value {
        let id = self.message["id"].clone();
        let _ = self
            .out
            .send(json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string());
        self.message
    }

    fn line(&self, line: Value) {
        let _ = self.out.send(line.to_string());
    }
}

struct Rig {
    front: Front,
    upstream: mpsc::UnboundedReceiver<Exchange>,
    client: mpsc::UnboundedReceiver<String>,
}

fn rig() -> Rig {
    let (tx, upstream) = mpsc::unbounded_channel::<Exchange>();
    let up: Upstream = Arc::new(move |message, out| {
        let tx = tx.clone();
        Box::pin(async move {
            let (done, ended) = oneshot::channel();
            let _ = tx.send(Exchange {
                message,
                out,
                _done: done,
            });
            let _ = ended.await;
        })
    });
    let (out, client) = mpsc::unbounded_channel();
    Rig {
        front: Front::new(up, out),
        upstream,
        client,
    }
}

const WAIT: Duration = Duration::from_secs(5);

impl Rig {
    async fn next_upstream(&mut self) -> Exchange {
        tokio::time::timeout(WAIT, self.upstream.recv())
            .await
            .expect("an upstream request within 5 s")
            .expect("the upstream channel is open")
    }

    async fn next_client(&mut self) -> Value {
        let line = tokio::time::timeout(WAIT, self.client.recv())
            .await
            .expect("a client line within 5 s")
            .expect("the client channel is open");
        serde_json::from_str(&line).expect("a JSON line")
    }

    /// No line for the client, and no upstream request, within 200 ms.
    async fn quiet(&mut self) {
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(self.client.try_recv().is_err(), "a client line");
        assert!(self.upstream.try_recv().is_err(), "an upstream request");
    }

    async fn feed(&mut self, message: Value) {
        self.front.handle(Some(message)).await;
    }

    /// `initialize` with `version` and `capabilities`, answered from a discover; its answer.
    async fn initialize(
        &mut self,
        id: Value,
        version: &str,
        capabilities: Value,
    ) -> (Value, Value) {
        let message = json!({"jsonrpc": "2.0", "id": id, "method": "initialize", "params": {
            "protocolVersion": version, "capabilities": capabilities,
            "clientInfo": {"name": "s8 \"client\"", "version": "1.2.3", "title": "S8"},
            "_meta": {"x-own": 1, "io.modelcontextprotocol/protocolVersion": "1999-01-01"}}});
        let upstream = &mut self.upstream;
        let answer = async {
            let exchange = tokio::time::timeout(WAIT, upstream.recv())
                .await
                .unwrap()
                .unwrap();
            exchange.result(discovered())
        };
        let (sent, ()) = tokio::join!(answer, self.front.handle(Some(message)));
        (sent, self.next_client().await)
    }

    async fn ready(&mut self, version: &str, capabilities: Value) {
        let (_, answer) = self.initialize(json!(0), version, capabilities).await;
        assert!(answer.get("result").is_some(), "{answer}");
    }

    async fn tools_call(&mut self, id: Value) {
        self.feed(
            json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {
            "name": "act", "arguments": {"handle": "dh-1", "actions": []},
            "_meta": {"progressToken": 7}}}),
        )
        .await;
    }
}

fn discovered() -> Value {
    json!({"resultType": "complete", "supportedVersions": ["2026-07-28"],
           "capabilities": {"tools": {}}, "instructions": "Use the tools.", "ttlMs": 60000,
           "cacheScope": "private",
           "_meta": {"io.modelcontextprotocol/serverInfo": {"name": "salsa", "version": "9.8.7"}}})
}

fn held(keys: &[&str]) -> Value {
    let mut requests = Map::new();
    for key in keys {
        requests.insert(
            (*key).into(),
            json!({"method": "elicitation/create", "params": {"mode": "form",
                   "message": "Confirm the click", "requestedSchema": {"type": "object"}}}),
        );
    }
    json!({"resultType": "input_required", "inputRequests": requests, "requestState": "sealed-1"})
}

fn pending() -> Value {
    json!({"resultType": "input_required", "requestState": "sealed-2"})
}

fn done() -> Value {
    json!({"resultType": "complete", "content": [{"type": "text", "text": "ok"}],
           "_meta": {"io.modelcontextprotocol/serverInfo": {"name": "salsa", "version": "9.8.7"}}})
}

#[tokio::test]
async fn front_negotiates_2025_11_25_and_2025_06_18() {
    for (asked, answered) in [
        ("2025-11-25", "2025-11-25"),
        ("2025-06-18", "2025-06-18"),
        ("2024-11-05", "2025-11-25"),
        ("2026-07-28", "2025-11-25"),
        ("", "2025-11-25"),
    ] {
        let mut r = rig();
        let (_, answer) = r.initialize(json!(1), asked, json!({})).await;
        assert_eq!(answer["result"]["protocolVersion"], answered, "{asked}");
        assert_eq!(r.front.init().unwrap().version, answered);
    }
    // A missing or mistyped member is -32602, and the front stays uninitialized.
    for (params, member) in [
        (json!(null), "protocolVersion"),
        (
            json!({"capabilities": {}, "clientInfo": {"name": "a", "version": "1"}}),
            "protocolVersion",
        ),
        (
            json!({"protocolVersion": 5, "capabilities": {}, "clientInfo": {"name": "a", "version": "1"}}),
            "protocolVersion",
        ),
        (
            json!({"protocolVersion": "2025-11-25", "capabilities": [], "clientInfo": {"name": "a", "version": "1"}}),
            "capabilities",
        ),
        (
            json!({"protocolVersion": "2025-11-25", "capabilities": {}}),
            "clientInfo",
        ),
        (
            json!({"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"version": "1"}}),
            "clientInfo.name",
        ),
        (
            json!({"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "a", "version": 1}}),
            "clientInfo.version",
        ),
    ] {
        let mut r = rig();
        r.feed(json!({"jsonrpc": "2.0", "id": "i", "method": "initialize", "params": params}))
            .await;
        let answer = r.next_client().await;
        assert_eq!(answer["id"], "i");
        assert_eq!(answer["error"]["code"], -32602, "{answer}");
        assert_eq!(
            answer["error"]["message"],
            format!("salsa mcp: initialize needs {member}")
        );
        assert!(r.front.init().is_none());
        r.quiet().await;
    }
}

#[tokio::test]
async fn front_answers_initialize_from_server_discover() {
    let mut r = rig();
    let (sent, answer) = r.initialize(json!("init-1"), "2025-11-25", json!({})).await;
    assert_eq!(sent["method"], "server/discover");
    assert_eq!(sent["id"], "init-1");
    assert_eq!(
        answer,
        json!({"jsonrpc": "2.0", "id": "init-1", "result": {
            "protocolVersion": "2025-11-25",
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": "salsa", "version": "9.8.7"},
            "instructions": "Use the tools."}})
    );

    // A failure upstream is relayed, and the client may initialize again.
    let mut r = rig();
    let message = json!({"jsonrpc": "2.0", "id": 4, "method": "initialize", "params": {
        "protocolVersion": "2025-11-25", "capabilities": {},
        "clientInfo": {"name": "a", "version": "1"}}});
    let upstream = &mut r.upstream;
    let refuse = async {
        let exchange = upstream.recv().await.unwrap();
        exchange.line(json!({"jsonrpc": "2.0", "id": 4, "error": {"code": -32600,
            "message": "salsa mcp: the server refused the service principal: x"}}));
    };
    tokio::join!(refuse, r.front.handle(Some(message.clone())));
    let answer = r.next_client().await;
    assert_eq!(answer["error"]["code"], -32600);
    assert!(r.front.init().is_none());
    // An exchange that ends with no answer is -32603.
    let upstream = &mut r.upstream;
    let drop_it = async {
        drop(upstream.recv().await.unwrap());
    };
    tokio::join!(drop_it, r.front.handle(Some(message.clone())));
    let answer = r.next_client().await;
    assert_eq!(
        (answer["id"].clone(), answer["error"]["code"].clone()),
        (json!(4), json!(-32603))
    );
    assert!(r.front.init().is_none());
    // A discover result without its members is -32603 too.
    let upstream = &mut r.upstream;
    let thin = async {
        upstream
            .recv()
            .await
            .unwrap()
            .result(json!({"resultType": "complete"}));
    };
    tokio::join!(thin, r.front.handle(Some(message.clone())));
    assert_eq!(r.next_client().await["error"]["code"], -32603);
    assert!(r.front.init().is_none());
    // Then a good one.
    let (_, answer) = r.initialize(json!(5), "2025-11-25", json!({})).await;
    assert_eq!(answer["result"]["serverInfo"]["version"], "9.8.7");
    // Calls before initialize are refused.
    let mut r = rig();
    r.feed(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .await;
    assert_eq!(r.next_client().await["error"]["code"], -32600);
    r.quiet().await;
}

#[tokio::test]
async fn front_refuses_a_second_initialize() {
    let mut r = rig();
    r.ready("2025-11-25", json!({})).await;
    r.feed(
        json!({"jsonrpc": "2.0", "id": 2, "method": "initialize", "params": {
        "protocolVersion": "2025-11-25", "capabilities": {},
        "clientInfo": {"name": "b", "version": "2"}}}),
    )
    .await;
    assert_eq!(
        r.next_client().await,
        json!({"jsonrpc": "2.0", "id": 2, "error": {"code": -32600,
               "message": "salsa mcp: already initialized"}})
    );
    r.quiet().await;
    // The first initialize's client stays.
    assert_eq!(r.front.init().unwrap().client_info["name"], "s8 \"client\"");
}

#[tokio::test]
async fn front_sends_client_info_and_only_elicitation_upstream() {
    let mut r = rig();
    let capabilities = json!({"roots": {"listChanged": true}, "sampling": {}, "tasks": {},
        "experimental": {"x": 1}, "extensions": {"x.example/other": {}},
        "elicitation": {"form": {}, "url": {}}});
    let (sent, _) = r.initialize(json!(1), "2025-11-25", capabilities).await;
    let meta = &sent["params"]["_meta"];
    assert_eq!(
        *meta,
        json!({"x-own": 1,
               "io.modelcontextprotocol/protocolVersion": "2026-07-28",
               "io.modelcontextprotocol/clientInfo":
                   {"name": "s8 \"client\"", "version": "1.2.3", "title": "S8"},
               "io.modelcontextprotocol/clientCapabilities":
                   {"elicitation": {"form": {}, "url": {}}}})
    );
    // Every request after: its own _meta, the three keys replacing the client's.
    r.feed(
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
        "name": "observe", "arguments": {"handle": "dh-1"}, "task": {"ttl": 1},
        "_meta": {"progressToken": "p", "io.modelcontextprotocol/clientInfo": {"name": "liar"},
                  "io.modelcontextprotocol/clientCapabilities": {"sampling": {}}}}}),
    )
    .await;
    let call = r.next_upstream().await.result(done());
    assert_eq!(call["method"], "tools/call");
    assert_eq!(
        call["params"],
        json!({"name": "observe", "arguments": {"handle": "dh-1"}, "_meta": {
            "progressToken": "p",
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo":
                {"name": "s8 \"client\"", "version": "1.2.3", "title": "S8"},
            "io.modelcontextprotocol/clientCapabilities":
                {"elicitation": {"form": {}, "url": {}}}}})
    );
    // The MCP headers are built from the rewritten message.
    let h = super::super::headers(Some(&call));
    assert_eq!(h[0], ("mcp-protocol-version", "2026-07-28".to_owned()));
    assert_eq!(h[2], ("mcp-name", "observe".to_owned()));
    assert_eq!(h[3], ("mcp-param-handle", "dh-1".to_owned()));
    r.next_client().await;
    // A client that declares no elicitation declares no capabilities upstream.
    let mut r = rig();
    let (sent, _) = r
        .initialize(json!(1), "2025-11-25", json!({"roots": {}}))
        .await;
    assert_eq!(
        sent["params"]["_meta"]["io.modelcontextprotocol/clientCapabilities"],
        json!({})
    );
}

#[tokio::test]
async fn front_answers_ping_and_unserved_methods_itself() {
    let mut r = rig();
    // ping is answered even before initialize.
    r.feed(json!({"jsonrpc": "2.0", "id": "p0", "method": "ping"}))
        .await;
    assert_eq!(
        r.next_client().await,
        json!({"jsonrpc": "2.0", "id": "p0", "result": {}})
    );
    r.ready("2025-11-25", json!({})).await;
    r.feed(json!({"jsonrpc": "2.0", "id": 9, "method": "ping"}))
        .await;
    assert_eq!(
        r.next_client().await,
        json!({"jsonrpc": "2.0", "id": 9, "result": {}})
    );
    for method in [
        "resources/list",
        "resources/read",
        "resources/templates/list",
        "prompts/list",
        "completion/complete",
        "logging/setLevel",
        "tasks/get",
        "server/discover",
    ] {
        r.feed(json!({"jsonrpc": "2.0", "id": method, "method": method, "params": {}}))
            .await;
        assert_eq!(
            r.next_client().await,
            json!({"jsonrpc": "2.0", "id": method, "error": {"code": -32601, "message":
                "salsa mcp serves initialize, ping, tools/list and tools/call to MCP 2025-11-25 \
                 clients, and resources/list and resources/read to those that declare MCP Apps"}})
        );
    }
    // Notifications are swallowed; nothing goes upstream.
    for method in [
        "notifications/initialized",
        "notifications/roots/list_changed",
        "notifications/progress",
        "notifications/cancelled",
    ] {
        r.feed(json!({"jsonrpc": "2.0", "method": method, "params": {"requestId": 77}}))
            .await;
    }
    // A response to no request of the front's is dropped.
    r.feed(json!({"jsonrpc": "2.0", "id": "salsa-front-1", "result": {}}))
        .await;
    r.feed(json!({"jsonrpc": "2.0", "id": 1, "error": {"code": 1, "message": "x"}}))
        .await;
    r.quiet().await;
    // A line that doesn't parse is -32700.
    r.front.handle(None).await;
    assert_eq!(r.next_client().await["error"]["code"], -32700);
}

#[tokio::test]
async fn front_strips_2026_only_result_members() {
    let mut r = rig();
    r.ready("2025-11-25", json!({})).await;
    r.feed(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {"cursor": "c"}}))
        .await;
    let exchange = r.next_upstream().await;
    assert_eq!(exchange.message["params"]["cursor"], "c");
    exchange.result(
        json!({"resultType": "complete", "tools": [{"name": "act"}], "ttlMs": 1,
        "cacheScope": "private", "_meta": {"io.modelcontextprotocol/serverInfo": {}}}),
    );
    assert_eq!(
        r.next_client().await,
        json!({"jsonrpc": "2.0", "id": 3, "result": {"tools": [{"name": "act"}],
               "_meta": {"io.modelcontextprotocol/serverInfo": {}}}})
    );
    // A call's result loses resultType only; an error is relayed as it is.
    r.tools_call(json!(4)).await;
    r.next_upstream().await.result(done());
    assert_eq!(
        r.next_client().await,
        json!({"jsonrpc": "2.0", "id": 4, "result": {"content": [{"type": "text", "text": "ok"}],
               "_meta": {"io.modelcontextprotocol/serverInfo": {"name": "salsa", "version": "9.8.7"}}}})
    );
    r.tools_call(json!(5)).await;
    let exchange = r.next_upstream().await;
    exchange.line(json!({"jsonrpc": "2.0", "id": 5, "error": {"code": -32602, "message": "bad"}}));
    drop(exchange);
    assert_eq!(r.next_client().await["error"]["code"], -32602);
    r.quiet().await;
}

#[tokio::test]
async fn front_asks_each_input_request_once() {
    let mut r = rig();
    r.ready("2025-11-25", json!({"elicitation": {"form": {}}}))
        .await;
    r.tools_call(json!(10)).await;
    // Progress goes to the client as it arrives.
    let exchange = r.next_upstream().await;
    exchange.line(json!({"jsonrpc": "2.0", "method": "notifications/progress",
                         "params": {"progressToken": 7, "progress": 3000}}));
    assert_eq!(r.next_client().await["params"]["progress"], 3000);
    exchange.result(held(&["confirm", "second"]));
    // Each key once, in turn, with the front's own ids.
    let first = r.next_client().await;
    assert_eq!(first["method"], "elicitation/create");
    assert_eq!(first["id"], "salsa-front-1");
    assert_eq!(first["params"]["mode"], "form");
    assert!(
        first["params"].get("elicitationId").is_none(),
        "forms have none"
    );
    r.feed(json!({"jsonrpc": "2.0", "id": "salsa-front-1",
                  "result": {"action": "accept", "content": {"confirm": true}}}))
        .await;
    let second = r.next_client().await;
    assert_eq!(second["id"], "salsa-front-2");
    // An error response is a cancel.
    r.feed(
        json!({"jsonrpc": "2.0", "id": "salsa-front-2", "error": {"code": -1, "message": "no"}}),
    )
    .await;
    let retry = r.next_upstream().await;
    assert_eq!(retry.message["params"]["requestState"], "sealed-1");
    assert_eq!(
        retry.message["params"]["inputResponses"],
        json!({"confirm": {"action": "accept", "content": {"confirm": true}},
               "second": {"action": "cancel"}})
    );
    assert_eq!(retry.message["params"]["name"], "act");
    // The same keys again: nothing is asked, and the state goes alone.
    retry.result(held(&["confirm", "second"]));
    let again = r.next_upstream().await;
    assert!(again.message["params"].get("inputResponses").is_none());
    // A new key is asked; the old ones aren't.
    again.result(held(&["confirm", "third"]));
    let third = r.next_client().await;
    assert_eq!(third["id"], "salsa-front-3");
    r.feed(json!({"jsonrpc": "2.0", "id": "salsa-front-3", "result": {"action": "decline"}}))
        .await;
    let last = r.next_upstream().await;
    assert_eq!(
        last.message["params"]["inputResponses"],
        json!({"third": {"action": "decline"}})
    );
    // Progress counts on from the last value sent, so it never goes back.
    last.line(json!({"jsonrpc": "2.0", "method": "notifications/progress",
                     "params": {"progressToken": 7, "progress": 3000}}));
    assert_eq!(r.next_client().await["params"]["progress"], 6000);
    last.result(done());
    // One answer.
    let answer = r.next_client().await;
    assert_eq!(answer["id"], 10);
    assert!(answer["result"].get("resultType").is_none());
    r.quiet().await;

    // A URL on 2025-11-25 gets an elicitationId, a fresh UUID each time.
    let mut r = rig();
    r.ready("2025-11-25", json!({"elicitation": {"url": {}}}))
        .await;
    let mut ids = Vec::new();
    for call in [20, 21] {
        r.tools_call(json!(call)).await;
        r.next_upstream()
            .await
            .result(json!({"resultType": "input_required",
            "inputRequests": {"confirm": {"method": "elicitation/create", "params": {
                "mode": "url", "message": "m", "url": "https://h/?confirm=ap-1"}}},
            "requestState": "s"}));
        let ask = r.next_client().await;
        assert_eq!(ask["params"]["mode"], "url");
        assert_eq!(ask["params"]["url"], "https://h/?confirm=ap-1");
        let id = ask["params"]["elicitationId"].as_str().unwrap().to_owned();
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "4");
        ids.push(id);
        r.feed(json!({"jsonrpc": "2.0", "id": ask["id"], "result": {"action": "accept"}}))
            .await;
        r.next_upstream().await.result(done());
        assert_eq!(r.next_client().await["id"], call);
    }
    assert_ne!(ids[0], ids[1]);
}

#[tokio::test]
async fn front_resends_the_state_alone_while_pending() {
    let mut r = rig();
    r.ready("2025-11-25", json!({"elicitation": {"url": {}}}))
        .await;
    r.tools_call(json!(11)).await;
    r.next_upstream().await.result(held(&["confirm"]));
    let ask = r.next_client().await;
    r.feed(json!({"jsonrpc": "2.0", "id": ask["id"], "result": {"action": "accept"}}))
        .await;
    let first = r.next_upstream().await;
    assert!(first.message["params"].get("inputResponses").is_some());
    first.result(pending());
    for _ in 0..3 {
        let next = r.next_upstream().await;
        assert_eq!(next.message["params"]["requestState"], "sealed-2");
        assert!(next.message["params"].get("inputResponses").is_none());
        assert_eq!(
            next.message["params"]["arguments"],
            json!({"handle": "dh-1", "actions": []})
        );
        assert_eq!(next.message["id"], 11);
        next.result(pending());
    }
    r.next_upstream().await.result(done());
    assert_eq!(r.next_client().await["id"], 11);
    r.quiet().await;
}

#[tokio::test]
async fn front_stops_after_150_rounds() {
    let mut r = rig();
    r.ready("2025-11-25", json!({"elicitation": {}})).await;
    r.tools_call(json!(12)).await;
    r.next_upstream().await.result(held(&["confirm"]));
    let ask = r.next_client().await;
    r.feed(
        json!({"jsonrpc": "2.0", "id": ask["id"], "result": {"action": "accept",
                  "content": {"confirm": true}}}),
    )
    .await;
    for _ in 1..MAX_ROUNDS {
        r.next_upstream().await.result(pending());
    }
    assert_eq!(
        r.next_client().await,
        json!({"jsonrpc": "2.0", "id": 12, "result": {"content": [{"type": "text", "text":
            "salsa mcp: the confirmation is still pending after 150 rounds; make the call again"}],
            "isError": true}})
    );
    r.quiet().await;
}

#[tokio::test]
async fn front_omits_mode_for_2025_06_18_forms() {
    let mut r = rig();
    r.ready("2025-06-18", json!({"elicitation": {}})).await;
    r.tools_call(json!(13)).await;
    r.next_upstream().await.result(held(&["confirm"]));
    let ask = r.next_client().await;
    assert_eq!(
        ask["params"],
        json!({"message": "Confirm the click", "requestedSchema": {"type": "object"}})
    );
    r.feed(
        json!({"jsonrpc": "2.0", "id": ask["id"], "result": {"action": "accept",
                  "content": {"confirm": true}}}),
    )
    .await;
    r.next_upstream().await.result(done());
    assert_eq!(r.next_client().await["id"], 13);
}

/// Codex speaks 2025-06-18, whose elicitations are forms alone, and declares URLs all the same: it
/// refuses one that lacks its mode or its id.
#[tokio::test]
async fn front_sends_a_whole_url_elicitation_to_a_2025_06_18_client_that_declares_it() {
    let mut r = rig();
    r.ready(
        "2025-06-18",
        json!({"elicitation": {"form": {}, "url": {}}}),
    )
    .await;
    r.tools_call(json!(13)).await;
    r.next_upstream().await.result(json!({
        "resultType": "input_required", "requestState": "s",
        "inputRequests": {"confirm": {"method": "elicitation/create", "params": {
            "mode": "url", "message": "m", "url": "https://h/app/confirmations/ap-1"}}},
    }));
    let ask = r.next_client().await;
    assert_eq!(ask["params"]["mode"], "url");
    assert_eq!(ask["params"]["url"], "https://h/app/confirmations/ap-1");
    assert_eq!(ask["params"]["elicitationId"].as_str().unwrap().len(), 36);
}

/// `codex exec` declines a link at once, with nobody there: the call stays held for its person. One
/// who read it and declines is taken at their word, and so is a form, which a person can decline by a key.
#[tokio::test]
async fn front_takes_a_link_declined_at_once_for_a_cancel() {
    for (mode, read, action) in [
        ("url", 0, "cancel"),
        ("url", 600, "decline"),
        ("form", 0, "decline"),
    ] {
        let mut r = rig();
        r.ready(
            "2025-06-18",
            json!({"elicitation": {"url": {}, "form": {}}}),
        )
        .await;
        r.tools_call(json!(13)).await;
        let params = match mode {
            "url" => {
                json!({"mode": "url", "message": "m", "url": "https://h/app/confirmations/ap-1"})
            }
            _ => json!({"mode": "form", "message": "m", "requestedSchema": {"type": "object"}}),
        };
        r.next_upstream().await.result(json!({
            "resultType": "input_required", "requestState": "s",
            "inputRequests": {"confirm": {"method": "elicitation/create", "params": params}},
        }));
        let ask = r.next_client().await;
        tokio::time::sleep(std::time::Duration::from_millis(read)).await;
        r.feed(json!({"jsonrpc": "2.0", "id": ask["id"], "result": {"action": "decline"}}))
            .await;
        let again = r.next_upstream().await;
        assert_eq!(
            again.message["params"]["inputResponses"],
            json!({"confirm": {"action": action}}),
            "a {mode} read for {read} ms"
        );
        again.result(done());
    }
}

#[tokio::test]
async fn front_ends_a_cancelled_calls_loop() {
    // Cancelled while it waits upstream: the exchange ends, and the client gets nothing.
    let mut r = rig();
    r.ready("2025-11-25", json!({"elicitation": {"form": {}}}))
        .await;
    r.tools_call(json!(14)).await;
    let exchange = r.next_upstream().await;
    r.feed(
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                  "params": {"requestId": 14}}),
    )
    .await;
    tokio::time::timeout(WAIT, exchange.out.closed())
        .await
        .expect("the cancelled exchange ended");
    exchange.result(done());
    r.quiet().await;

    // Cancelled while it waits for an elicitation: the elicitation is cancelled at the client,
    // and its late response goes nowhere.
    r.tools_call(json!(15)).await;
    r.next_upstream().await.result(held(&["confirm"]));
    let ask = r.next_client().await;
    assert_eq!(ask["id"], "salsa-front-1");
    r.feed(
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                  "params": {"requestId": 15}}),
    )
    .await;
    assert_eq!(
        r.next_client().await,
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {
            "requestId": "salsa-front-1", "reason": "salsa mcp: the call was cancelled"}})
    );
    r.feed(json!({"jsonrpc": "2.0", "id": "salsa-front-1", "result": {"action": "accept"}}))
        .await;
    r.quiet().await;
    // The ids differ by type: a cancellation for "16" doesn't end 16.
    r.tools_call(json!(16)).await;
    let exchange = r.next_upstream().await;
    r.feed(
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                  "params": {"requestId": "16"}}),
    )
    .await;
    exchange.result(done());
    assert_eq!(r.next_client().await["id"], 16);
    // An id reused while in flight (which JSON-RPC forbids): each request is still answered.
    r.tools_call(json!(18)).await;
    let first = r.next_upstream().await;
    r.tools_call(json!(18)).await;
    let second = r.next_upstream().await;
    first.result(done());
    assert_eq!(r.next_client().await["id"], 18);
    second.result(done());
    assert_eq!(r.next_client().await["id"], 18);
    // EOF ends every call in flight.
    r.tools_call(json!(17)).await;
    let exchange = r.next_upstream().await;
    r.front.abort_all();
    tokio::time::timeout(WAIT, exchange.out.closed())
        .await
        .expect("the exchange ended at EOF");
    r.quiet().await;
}

/// MCP Apps' capability, as VS Code declares it.
fn apps() -> Value {
    json!({"mimeTypes": ["text/html;profile=mcp-app"]})
}

#[tokio::test]
async fn front_carries_mcp_apps_to_ui_clients() {
    let mut r = rig();
    let capabilities = json!({"elicitation": {"form": {}},
        "extensions": {"io.modelcontextprotocol/ui": apps(), "x.example/other": {}}});
    let message = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-11-25", "capabilities": capabilities,
        "clientInfo": {"name": "Visual Studio Code", "version": "1.142.0"}}});
    let upstream = &mut r.upstream;
    let answer = async {
        let exchange = tokio::time::timeout(WAIT, upstream.recv())
            .await
            .unwrap()
            .unwrap();
        let mut discover = discovered();
        discover["capabilities"] = json!({"tools": {}, "resources": {}});
        exchange.result(discover)
    };
    let (sent, ()) = tokio::join!(answer, r.front.handle(Some(message)));
    // Upstream: the MCP Apps extension as given, beside elicitation; no other extension.
    let ui_capabilities = json!({"elicitation": {"form": {}},
        "extensions": {"io.modelcontextprotocol/ui": apps()}});
    assert_eq!(
        sent["params"]["_meta"]["io.modelcontextprotocol/clientCapabilities"],
        ui_capabilities
    );
    // The edge offered resources, so initialize does.
    assert_eq!(
        r.next_client().await["result"]["capabilities"],
        json!({"tools": {"listChanged": false}, "resources": {"listChanged": false}})
    );

    // resources/list and resources/read go upstream, carrying the extension, and lose the
    // 2026-only members.
    r.feed(json!({"jsonrpc": "2.0", "id": 2, "method": "resources/list", "params": {}}))
        .await;
    let exchange = r.next_upstream().await;
    assert_eq!(exchange.message["method"], "resources/list");
    assert_eq!(
        exchange.message["params"]["_meta"]["io.modelcontextprotocol/clientCapabilities"],
        ui_capabilities
    );
    exchange.result(
        json!({"resultType": "complete", "resources": [{"uri": "ui://salsa/live-view"}],
        "ttlMs": 1, "cacheScope": "private"}),
    );
    assert_eq!(
        r.next_client().await,
        json!({"jsonrpc": "2.0", "id": 2, "result": {"resources": [{"uri": "ui://salsa/live-view"}]}})
    );
    r.feed(
        json!({"jsonrpc": "2.0", "id": 3, "method": "resources/read",
                  "params": {"uri": "ui://salsa/live-view", "_meta": {"x-own": 2}}}),
    )
    .await;
    let exchange = r.next_upstream().await;
    assert_eq!(exchange.message["method"], "resources/read");
    assert_eq!(exchange.message["params"]["uri"], "ui://salsa/live-view");
    assert_eq!(exchange.message["params"]["_meta"]["x-own"], 2);
    let contents = json!([{"uri": "ui://salsa/live-view", "mimeType": "text/html;profile=mcp-app",
        "text": "<!doctype html>", "_meta": {"ui": {"prefersBorder": true}}}]);
    exchange.result(json!({"resultType": "complete", "contents": contents}));
    assert_eq!(
        r.next_client().await,
        json!({"jsonrpc": "2.0", "id": 3, "result": {"contents": contents}})
    );
    // An unknown resource's error is relayed as it is.
    r.feed(
        json!({"jsonrpc": "2.0", "id": 4, "method": "resources/read",
                  "params": {"uri": "ui://salsa/nothing"}}),
    )
    .await;
    let exchange = r.next_upstream().await;
    exchange.line(json!({"jsonrpc": "2.0", "id": 4,
                         "error": {"code": -32002, "message": "unknown resource: ui://salsa/nothing"}}));
    drop(exchange);
    assert_eq!(r.next_client().await["error"]["code"], -32002);
    // No templates: answered here.
    r.feed(json!({"jsonrpc": "2.0", "id": 5, "method": "resources/templates/list"}))
        .await;
    assert_eq!(
        r.next_client().await,
        json!({"jsonrpc": "2.0", "id": 5, "result": {"resourceTemplates": []}})
    );
    // tools/list and an app-only tool's call carry the extension, so the edge serves them.
    r.feed(json!({"jsonrpc": "2.0", "id": 6, "method": "tools/list"}))
        .await;
    let exchange = r.next_upstream().await;
    assert_eq!(
        exchange.message["params"]["_meta"]["io.modelcontextprotocol/clientCapabilities"],
        ui_capabilities
    );
    let tools = json!([{"name": "session_open", "_meta": {"ui": {"resourceUri": "ui://salsa/live-view"}}},
        {"name": "lease", "_meta": {"ui": {"resourceUri": "ui://salsa/live-view", "visibility": ["app"]}}}]);
    exchange.result(json!({"resultType": "complete", "tools": tools}));
    assert_eq!(r.next_client().await["result"], json!({"tools": tools}));
    r.feed(json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
                  "params": {"name": "lease", "arguments": {"handle": "dh-1", "op": "pause"}}}))
        .await;
    let exchange = r.next_upstream().await;
    assert_eq!(exchange.message["params"]["name"], "lease");
    assert_eq!(
        exchange.message["params"]["_meta"]["io.modelcontextprotocol/clientCapabilities"],
        ui_capabilities
    );
    exchange.result(done());
    assert_eq!(r.next_client().await["id"], 7);
    r.quiet().await;

    // A client the edge doesn't take for a UI client (here a MIME type it doesn't serve) is
    // offered no resources, and the front serves it none.
    let mut r = rig();
    let (sent, answer) = r
        .initialize(
            json!(1),
            "2025-11-25",
            json!({"extensions": {"io.modelcontextprotocol/ui": {"mimeTypes": ["text/html"]}}}),
        )
        .await;
    assert_eq!(
        sent["params"]["_meta"]["io.modelcontextprotocol/clientCapabilities"],
        json!({"extensions": {"io.modelcontextprotocol/ui": {"mimeTypes": ["text/html"]}}})
    );
    assert_eq!(
        answer["result"]["capabilities"],
        json!({"tools": {"listChanged": false}})
    );
    for method in [
        "resources/list",
        "resources/read",
        "resources/templates/list",
    ] {
        r.feed(json!({"jsonrpc": "2.0", "id": method, "method": method, "params": {}}))
            .await;
        assert_eq!(r.next_client().await["error"]["code"], -32601);
    }
    r.quiet().await;
}
