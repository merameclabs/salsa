//! An Ask's guide run, on every wire: the model is offered
//! `show_on_screen` alone, sees the pictures the person sent with their questions and nothing
//! else, and its marks go to `annotate` on the person's session in the newest picture's space. A
//! call of any other tool reaches nothing. Each test runs the whole loop ([`run`]) against the
//! scripted edge of [`super::super::anthropic`]'s tests, and reads what the runner called and sent.

use std::collections::VecDeque;

use salsa_ipc::IpcSocket;
use salsa_ipc::runner::Start;
use serde_json::{Value, json};

use super::super::anthropic::error_screens_tests::{Does, Edge, answer_of};
use super::*;

/// The person's session, as the edge names it.
const SESSION: &str = "s-0123456789abcdef01234567";

fn start(kind: &str) -> Start {
    Start {
        run: "ru-1".into(),
        task: "Where do I change the font?".into(),
        target: "desk".into(),
        desktop: true,
        about: String::new(),
        also: Vec::new(),
        kind: kind.into(),
        model: "model-replay".into(),
        max_turns: 10,
        resume: false,
        max_wait_s: 3600,
        skills: Vec::new(),
        guide: Some(SESSION.into()),
    }
}

fn kind_of(wire: Wire) -> &'static str {
    match wire {
        Wire::Messages => "anthropic",
        Wire::Responses => "openai",
        Wire::Interactions => "gemini",
    }
}

/// The model's answer in words, with no tool call, as its vendor gives it.
fn words(wire: Wire, text: &str) -> Value {
    match wire {
        Wire::Messages => json!({"content": [{"type": "text", "text": text}],
            "stop_reason": "end_turn", "usage": {"input_tokens": 10, "output_tokens": 5}}),
        Wire::Responses => json!({"status": "completed", "output": [{"type": "message",
            "role": "assistant", "content": [{"type": "output_text", "text": text}]}],
            "usage": {"input_tokens": 10, "output_tokens": 5}}),
        Wire::Interactions => json!({"status": "completed", "steps": [{"type": "model_output",
            "content": [{"type": "text", "text": text}]}],
            "usage": {"total_input_tokens": 10, "total_output_tokens": 5}}),
    }
}

/// A picture the person sent: a PNG's base64, as far as the wires look.
fn picture(n: usize) -> String {
    format!("iVBORw0KGgoPICTURE{n}")
}

/// Runs the Ask on `wire`: the model's `answers`, the person's `heard` messages, until the person
/// closes it after the last. The edge, with what the runner called and sent.
async fn asked(wire: Wire, answers: Vec<Value>, heard: Vec<Value>) -> Edge {
    let edge = Edge {
        answers: VecDeque::from(answers),
        heard: VecDeque::from(heard),
        hang_up: true,
        ..Edge::default()
    };
    let (ours, theirs) = IpcSocket::pair().unwrap();
    let served = tokio::spawn(edge.serve(ours));
    let mut link = Link::new(IpcSocket::from_owned(theirs).unwrap());
    let ended = run(&mut link, &start(kind_of(wire)), wire).await;
    assert!(matches!(ended, Err(Broken::Closed)), "{wire:?}: {ended:?}");
    drop(link);
    let edge = served.await.unwrap();
    assert!(edge.answers.is_empty() && edge.heard.is_empty(), "{wire:?}");
    edge
}

/// The names of the tools a request offers, as its wire names them.
fn offered(request: &Value) -> Vec<String> {
    request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            t.get("name")
                .and_then(Value::as_str)
                .unwrap_or_else(|| t["type"].as_str().unwrap())
                .to_owned()
        })
        .collect()
}

#[tokio::test]
async fn each_wire_sees_only_the_pictures_sent_and_draws_on_the_person_s_session() {
    let circle = json!({"marks": [{"type": "circle", "rect": {"x": 40, "y": 20, "width": 120, "height": 30}, "label": "Font"}]});
    let point = json!({"marks": [{"type": "point", "at": {"x": 300, "y": 22}, "label": "Size"}], "clear": true});
    for wire in [Wire::Messages, Wire::Responses, Wire::Interactions] {
        let edge = asked(
            wire,
            vec![
                answer_of(wire, 0, &[Does::Tool(SHOW_TOOL, circle.clone())]),
                words(wire, "Open Format, then Font: I circled it."),
                answer_of(wire, 2, &[Does::Tool(SHOW_TOOL, point.clone())]),
                words(wire, "The size is beside it."),
            ],
            vec![
                json!({"text": "Where do I change the font?", "picture": picture(1)}),
                json!({"text": "And the size?", "picture": picture(2)}),
            ],
        )
        .await;
        // Its one tool, and no computer: it can't act or look.
        for (_, request) in &edge.asked {
            assert_eq!(offered(request), [SHOW_TOOL], "{wire:?}: {request}");
        }
        // The question and its picture first; the follow-up's picture once it was sent, never
        // before.
        let sent = |n: usize| edge.asked[n].1.to_string();
        assert!(sent(0).contains("Where do I change the font?"), "{wire:?}");
        assert!(sent(0).contains(&picture(1)), "{wire:?}");
        assert!(!sent(1).contains(&picture(2)), "{wire:?}");
        assert!(
            sent(2).contains("And the size?") && sent(2).contains(&picture(2)),
            "{wire:?}"
        );
        // Each draw is annotate on the person's session, in the picture's space (Gemini's grid),
        // as long as annotate lasts; and nothing else reached the edge.
        let space = if wire == Wire::Interactions {
            "norm1000"
        } else {
            "image"
        };
        let calls: Vec<&str> = edge.calls.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(calls, ["annotate", "annotate"], "{wire:?}");
        for ((_, args), drawn) in edge.calls.iter().zip([&circle, &point]) {
            assert_eq!(args["handle"], SESSION, "{wire:?}");
            assert_eq!(args["space"], space, "{wire:?}");
            assert_eq!(args["ttl_ms"], crate::marks::MAX_TTL_MS, "{wire:?}");
            assert_eq!(args["marks"], drawn["marks"], "{wire:?}");
        }
        assert_eq!(edge.calls[1].1["clear"], true, "{wire:?}");
        // The model hears that the person sees its marks.
        assert!(sent(1).contains("The person sees your mark"), "{wire:?}");
    }
}

#[tokio::test]
async fn another_tool_reaches_nothing_and_a_question_without_a_picture_says_so() {
    let wire = Wire::Messages;
    let edge = asked(
        wire,
        vec![
            answer_of(
                wire,
                0,
                &[
                    Does::Click,
                    Does::Tool("observe", json!({"handle": SESSION})),
                ],
            ),
            words(wire, "Send me a picture of your screen, please."),
        ],
        vec![json!({"text": "Where is Save?", "picture": null})],
    )
    .await;
    assert!(edge.calls.is_empty(), "{:?}", edge.calls);
    let first = edge.asked[0].1.to_string();
    assert!(first.contains("sent no picture"), "{first}");
    assert_eq!(edge.asked[0].1["system"][0]["text"], SYSTEM);
    // Both calls answered, as errors.
    let results = edge.asked[1].1["messages"][2]["content"].clone();
    let results = results.as_array().unwrap();
    assert_eq!(results.len(), 2, "{results:?}");
    for r in results {
        assert_eq!(r["is_error"], true, "{r}");
        assert!(r.to_string().contains("Salsa has no tool named"), "{r}");
    }
}
