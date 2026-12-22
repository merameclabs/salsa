//! A runner taken on by another edge (an agent run's runner survives an edge restart): the edge
//! that answered it died, and the one started in its place says [`ToRunner::Again`]. The test
//! plays both edges on the runner's one channel, as the supervisor keeps it across the death.

use salsa_ipc::runner::{FromRunner, Head, Outcome, Start, ToRunner, parts};
use salsa_ipc::{Channel, IpcSocket};
use serde_json::{Value, json};

use super::anthropic::{DONE_TOOL, INTERRUPTED};

/// The runner's next request, in full: its id, head and data.
async fn request(edge: &IpcSocket) -> (u64, Head, Vec<u8>) {
    let mut open: Option<(u64, Head, Vec<u8>)> = None;
    loop {
        match edge.recv::<FromRunner>().await.unwrap() {
            Some(FromRunner::Part {
                id,
                head,
                data,
                last,
            }) => {
                match (&mut open, head) {
                    (None, Some(head)) => open = Some((id, head, data)),
                    (Some((open_id, _, so_far)), None) if *open_id == id => {
                        so_far.extend_from_slice(&data);
                    }
                    other => panic!("the runner broke the protocol: {other:?}"),
                }
                if last {
                    return open.unwrap();
                }
            }
            other => panic!("want a request, the runner sent {other:?}"),
        }
    }
}

async fn answer(edge: &IpcSocket, id: u64, value: &Value) {
    let data = serde_json::to_vec(value).unwrap();
    for (part, last) in parts(&data) {
        let part = ToRunner::Part {
            id,
            data: part.to_vec(),
            last,
        };
        edge.send(&part).await.unwrap();
    }
}

/// The next request is `want`'s kind (a call's, by its tool): its id and data.
async fn expect(edge: &IpcSocket, want: &str) -> (u64, Vec<u8>) {
    let (id, head, data) = request(edge).await;
    let kind = match &head {
        Head::Call { tool } => tool.clone(),
        Head::Ask { .. } => "ask".into(),
        Head::Hear { .. } => "hear".into(),
        Head::Save => "save".into(),
        other => format!("{other:?}"),
    };
    assert_eq!(kind, want, "the runner's request");
    (id, data)
}

/// The new edge says `Again`: the runner answers it before anything else.
async fn again(edge: &IpcSocket) {
    edge.send(&ToRunner::Again).await.unwrap();
    assert_eq!(
        edge.recv::<FromRunner>().await.unwrap(),
        Some(FromRunner::Again)
    );
}

/// A model's answer that calls `name` with `input`.
fn calling(n: u32, name: &str, input: Value) -> Value {
    json!({"status": 200, "body": {
        "content": [{"type": "tool_use", "id": format!("toolu_{n}"), "name": name, "input": input}],
        "stop_reason": "tool_use",
        "usage": {"input_tokens": 1, "output_tokens": 1},
    }})
}

/// The edge dies while the model thinks, and after half its answer: the new edge gets the
/// provider's request again, in full, and the runner takes its answer alone. It dies again during
/// a command's call: that call alone is answered interrupted, and not sent again. Nothing else of
/// the run starts again: no `open`, no load.
#[tokio::test]
async fn a_runner_taken_on_by_another_edge_sends_its_request_again_but_a_tool_call() {
    let (edge, runner) = IpcSocket::pair().unwrap();
    let runner = IpcSocket::from_owned(runner).unwrap();
    let served = tokio::spawn(super::serve(runner));
    edge.hello(Channel::Runner).await.unwrap();
    let start = Start {
        run: "ru-1".into(),
        task: "Print A, then B".into(),
        target: "box".into(),
        desktop: false,
        about: String::new(),
        also: Vec::new(),
        kind: "anthropic".into(),
        model: "model-replay".into(),
        max_turns: 10,
        resume: false,
        max_wait_s: 3600,
        skills: Vec::new(),
        guide: None,
    };
    edge.send(&ToRunner::Start(start)).await.unwrap();
    let (id, _) = expect(&edge, "session_open").await;
    answer(
        &edge,
        id,
        &json!({"structuredContent": {"handle": "sh-box"}, "content": []}),
    )
    .await;
    let (id, _) = expect(&edge, "hear").await;
    answer(&edge, id, &json!({"messages": []})).await;

    // The model thinks; the edge dies after sending half of its answer.
    let (asked, body) = expect(&edge, "ask").await;
    edge.send(&ToRunner::Part {
        id: asked,
        data: b"{\"status\": 200, \"bo".to_vec(),
        last: false,
    })
    .await
    .unwrap();
    again(&edge).await;
    let (id, again_body) = expect(&edge, "ask").await;
    assert_ne!(id, asked, "sent again under a new id");
    assert_eq!(again_body, body, "the request is sent again in full");
    answer(
        &edge,
        id,
        &calling(1, "shell", json!({"command": "sleep 8; echo A-DONE"})),
    )
    .await;
    let (id, _) = expect(&edge, "save").await;
    answer(&edge, id, &json!(null)).await;

    // The command runs; the edge dies during its call.
    let (_, args) = expect(&edge, "shell_run").await;
    let args: Value = serde_json::from_slice(&args).unwrap();
    assert_eq!(args["cmd"], "sleep 8; echo A-DONE");
    again(&edge).await;
    // Not sent again: the model hears the call interrupted, at its next turn.
    let (id, _) = expect(&edge, "hear").await;
    answer(&edge, id, &json!({"messages": []})).await;
    let (id, body) = expect(&edge, "ask").await;
    let body: Value = serde_json::from_slice(&body).unwrap();
    let results = body["messages"].as_array().unwrap().last().unwrap()["content"].clone();
    assert_eq!(results.as_array().unwrap().len(), 1, "{results}");
    assert_eq!(results[0]["tool_use_id"], "toolu_1");
    assert_eq!(results[0]["is_error"], true);
    assert_eq!(results[0]["content"][0]["text"], INTERRUPTED, "{results}");
    answer(
        &edge,
        id,
        &calling(2, DONE_TOOL, json!({"summary": "Looked."})),
    )
    .await;
    let (id, _) = expect(&edge, "save").await;
    answer(&edge, id, &json!(null)).await;
    let (id, _) = expect(&edge, "hear").await;
    answer(&edge, id, &json!({"messages": []})).await;
    assert_eq!(
        edge.recv::<FromRunner>().await.unwrap(),
        Some(FromRunner::Finished {
            outcome: Outcome::Done,
            text: "Looked.".into()
        })
    );
    served.await.unwrap().unwrap();
}
