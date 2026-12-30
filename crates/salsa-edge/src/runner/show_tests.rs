//! A run's marks on the person's view, on every wire: the model is offered
//! `show_on_screen` in its vendor's shape, its call becomes `annotate` on the run's session in the
//! space of its computer actions, before the `ask_person` beside it, and its result goes back to
//! the model as its vendor's function output. The marks go before the run's computer acts again.
//! Each test runs the whole loop ([`run`]) against the scripted edge of
//! [`super::error_screens_tests`], and reads what the runner called and sent.

use std::collections::VecDeque;

use salsa_ipc::IpcSocket;
use salsa_ipc::runner::{Outcome, Start, Target};
use serde_json::{Value, json};

use super::error_screens_tests::{Act, Does, Edge, answer_of};
use super::*;

/// The circle the model draws around the password field, in its computer actions' space.
fn circle() -> Value {
    json!({"marks": [{"type": "circle", "rect": {"x": 400, "y": 300, "width": 220, "height": 40}, "label": "Password"}]})
}

fn start(kind: &str, desktop: bool, also: Vec<Target>) -> Start {
    Start {
        run: "ru-1".into(),
        task: "Sign in to the bank".into(),
        target: "desk".into(),
        desktop,
        about: String::new(),
        also,
        kind: kind.into(),
        model: "model-replay".into(),
        max_turns: 10,
        resume: false,
        max_wait_s: 3600,
        skills: Vec::new(),
        guide: None,
    }
}

/// Runs `turns` (then `task_done`) on `wire` over one desktop: the edge, with what the runner
/// called and sent.
async fn ran(wire: Wire, turns: &[Vec<Does>], acts: Vec<Act>) -> Edge {
    let kind = match wire {
        Wire::Messages => "anthropic",
        Wire::Responses => "openai",
        Wire::Interactions => "gemini",
    };
    let mut answers: VecDeque<Value> = turns
        .iter()
        .enumerate()
        .map(|(n, calls)| answer_of(wire, n, calls))
        .collect();
    answers.push_back(answer_of(
        wire,
        turns.len(),
        &[Does::Tool(DONE_TOOL, json!({"summary": "Signed in."}))],
    ));
    let edge = Edge {
        answers,
        acts: VecDeque::from(acts),
        ..Edge::default()
    };
    let (ours, theirs) = IpcSocket::pair().unwrap();
    let served = tokio::spawn(edge.serve(ours));
    let mut link = Link::new(IpcSocket::from_owned(theirs).unwrap());
    let ended = run(&mut link, &start(kind, true, Vec::new()), wire)
        .await
        .unwrap_or_else(|broken| panic!("{wire:?}: {broken:?}"));
    assert_eq!(ended, (Outcome::Done, "Signed in.".to_owned()), "{wire:?}");
    drop(link);
    let edge = served.await.unwrap();
    assert!(edge.answers.is_empty() && edge.acts.is_empty(), "{wire:?}");
    edge
}

/// The tools of `wire`'s request, by name.
fn tool_named<'a>(request: &'a Value, name: &str) -> Option<&'a Value> {
    request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == name)
}

/// The tool calls the runner made, by tool.
fn tools(edge: &Edge) -> Vec<&str> {
    edge.calls
        .iter()
        .map(|(tool, _)| tool.as_str())
        .filter(|t| *t != "session_open")
        .collect()
}

#[tokio::test]
async fn each_wire_offers_show_on_screen_and_carries_its_call_and_result_both_ways() {
    for wire in [Wire::Messages, Wire::Responses, Wire::Interactions] {
        // The model circles the password field and asks for the person in one turn; once they
        // have handed back, it clicks; then it is done.
        let edge = ran(
            wire,
            &[
                vec![
                    Does::Tool(SHOW_TOOL, circle()),
                    Does::Tool(
                        ASK_TOOL,
                        json!({"kind": "login", "reason": "Sign in, please"}),
                    ),
                ],
                vec![Does::Click],
            ],
            vec![Act::Ran],
        )
        .await;

        // Offered in the vendor's shape: its input schema as the function's parameters.
        let first = &edge.asked[0].1;
        let offered = tool_named(first, SHOW_TOOL).unwrap_or_else(|| panic!("{wire:?}: {first}"));
        let schema = match wire {
            Wire::Messages => &offered["input_schema"],
            Wire::Responses => {
                assert_eq!(offered["type"], "function", "{wire:?}");
                &offered["parameters"]
            }
            Wire::Interactions => {
                assert_eq!(offered["type"], "function", "{wire:?}");
                &offered["parameters"]
            }
        };
        assert_eq!(
            schema["properties"]["marks"]["items"]["properties"]["type"]["enum"],
            json!(["circle", "box", "point", "note"]),
            "{wire:?}"
        );
        assert!(
            offered["description"]
                .as_str()
                .unwrap()
                .contains("no substitute for asking"),
            "{wire:?}"
        );

        // The circle first, as annotate in the computer actions' space, then the ask; before the
        // click of the turn after, the marks go.
        assert_eq!(
            tools(&edge),
            ["annotate", "request_human", "wait_event", "annotate", "act"],
            "{wire:?}"
        );
        let drawn = &edge.calls[1].1;
        let space = if wire == Wire::Interactions {
            "norm1000"
        } else {
            "image"
        };
        assert_eq!(
            (&drawn["marks"], &drawn["space"], &drawn["ttl_ms"]),
            (&circle()["marks"], &json!(space), &json!(600_000)),
            "{wire:?}"
        );
        assert_eq!(drawn["handle"], "sh-desk", "{wire:?}");
        assert!(drawn.get("clear").is_none(), "{wire:?}");
        assert_eq!(edge.calls[4].1["clear"], true, "{wire:?}");
        assert!(edge.calls[4].1.get("marks").is_none(), "{wire:?}");

        // Its result goes back as the vendor's function output, for the call's own id.
        let second = &edge.asked[1].1;
        let told = "The person sees your mark, over the screen.";
        let back: Vec<&Value> = match wire {
            Wire::Messages => second["messages"].as_array().unwrap()[2]["content"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|b| b["type"] == "tool_result" && b["tool_use_id"] == "toolu_0_0")
                .collect(),
            Wire::Responses => second["input"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|i| i["type"] == "function_call_output" && i["call_id"] == "call_0_0")
                .collect(),
            Wire::Interactions => second["input"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|i| i["type"] == "function_result" && i["call_id"] == "fc_0_0")
                .collect(),
        };
        assert_eq!(back.len(), 1, "{wire:?}: {second}");
        let said = match wire {
            Wire::Messages => back[0]["content"][0]["text"].clone(),
            Wire::Responses => back[0]["output"].clone(),
            Wire::Interactions => {
                assert_eq!(back[0]["name"], SHOW_TOOL, "{wire:?}");
                back[0]["result"].clone()
            }
        };
        assert_eq!(said, told, "{wire:?}");
        assert!(back[0].get("is_error").is_none(), "{wire:?}");
    }
}

#[tokio::test]
async fn marks_stay_through_a_look_and_go_before_the_run_acts_again() {
    // A show alone; a look (no act: they stay); a show with a click in its turn (its own marks
    // stay through it); a type (they go first); the model's own clear alone.
    let edge = ran(
        Wire::Messages,
        &[
            vec![Does::Tool(SHOW_TOOL, circle())],
            vec![Does::Look],
            vec![Does::Tool(SHOW_TOOL, circle()), Does::Click],
            vec![Does::Type],
            vec![Does::Tool(SHOW_TOOL, json!({"clear": true}))],
        ],
        vec![Act::Ran, Act::Ran],
    )
    .await;
    assert_eq!(
        tools(&edge),
        [
            "annotate", "observe", "annotate", "act", "annotate", "act", "annotate"
        ]
    );
    assert_eq!(edge.calls[3].1["marks"], circle()["marks"]);
    // The runner's clear before the type, then the model's.
    for at in [5, 7] {
        assert_eq!(edge.calls[at].1["clear"], true);
        assert!(edge.calls[at].1.get("marks").is_none());
    }
    // What the model heard of its clear.
    let last = &edge.asked[5].1;
    let results = last["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .to_string();
    assert!(
        results.contains("Your marks are gone from the person's view."),
        "{results}"
    );
}

#[test]
fn show_on_screen_is_offered_with_a_desktop_only() {
    let names = |s: &Start| -> Vec<String> {
        prefix(s)
            .1
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_owned))
            .collect()
    };
    let host = |name: &str, desktop: bool| Target {
        name: name.into(),
        desktop,
        about: String::new(),
    };
    // A desktop: offered after ask_person, and its system prompt says when to use it.
    let desk = start("anthropic", true, Vec::new());
    assert_eq!(
        names(&desk),
        [ASK_TOOL, SHOW_TOOL, WAIT_TOOL, MESSAGE_TOOL, DONE_TOOL]
    );
    assert!(prefix(&desk).0.contains(show_rule!()));
    // A terminal has no screen: neither the tool nor the words.
    let term = start("anthropic", false, Vec::new());
    assert!(!names(&term).iter().any(|n| n == SHOW_TOOL));
    assert!(!prefix(&term).0.contains("show_on_screen"));
    // Over several targets: with a desktop among them, on the desktop in use.
    let hosts = start("anthropic", false, vec![host("box", false)]);
    assert!(!names(&hosts).iter().any(|n| n == SHOW_TOOL));
    assert!(!prefix(&hosts).0.contains("show_on_screen"));
    let mixed = start("anthropic", false, vec![host("desk2", true)]);
    assert!(names(&mixed).iter().any(|n| n == SHOW_TOOL));
    assert!(prefix(&mixed).0.contains(show_rule!()));
    let tools = prefix(&mixed).1;
    let show = tools
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == SHOW_TOOL)
        .unwrap();
    assert!(
        show["description"]
            .as_str()
            .unwrap()
            .contains("the desktop the computer tool acts on")
    );
}

#[tokio::test]
async fn a_terminal_s_call_of_show_on_screen_is_a_tool_it_has_not() {
    // A terminal's run, whose model calls it all the same: the loop doesn't draw, and the model
    // hears Salsa has no such tool.
    let wire = Wire::Messages;
    let edge = Edge {
        answers: VecDeque::from([
            answer_of(wire, 0, &[Does::Tool(SHOW_TOOL, circle())]),
            answer_of(
                wire,
                1,
                &[Does::Tool(DONE_TOOL, json!({"summary": "Signed in."}))],
            ),
        ]),
        ..Edge::default()
    };
    let (ours, theirs) = IpcSocket::pair().unwrap();
    let served = tokio::spawn(edge.serve(ours));
    let mut link = Link::new(IpcSocket::from_owned(theirs).unwrap());
    let ended = run(&mut link, &start("anthropic", false, Vec::new()), wire)
        .await
        .unwrap();
    assert_eq!(ended.0, Outcome::Done);
    drop(link);
    let edge = served.await.unwrap();
    assert!(!edge.calls.iter().any(|(t, _)| t == "annotate"));
    let second = edge.asked[1].1["messages"].to_string();
    assert!(
        second.contains("Salsa has no tool named show_on_screen"),
        "{second}"
    );
}

/// Runs `answers` (Messages answers) on one desktop, the person replying `replies` to its words:
/// how it ended, and the edge.
async fn conversed(answers: Vec<Value>, replies: &[&str]) -> ((Outcome, String), Edge) {
    let edge = Edge {
        answers: VecDeque::from(answers),
        replies: replies.iter().map(|r| (*r).to_owned()).collect(),
        ..Edge::default()
    };
    let (ours, theirs) = IpcSocket::pair().unwrap();
    let served = tokio::spawn(edge.serve(ours));
    let mut link = Link::new(IpcSocket::from_owned(theirs).unwrap());
    let ended = run(
        &mut link,
        &start("anthropic", true, Vec::new()),
        Wire::Messages,
    )
    .await
    .unwrap();
    drop(link);
    let edge = served.await.unwrap();
    assert!(edge.answers.is_empty() && edge.replies.is_empty());
    (ended, edge)
}

/// How many of `edge`'s requests end with the model told that its marks would go.
fn held_in(edge: &Edge) -> Vec<usize> {
    edge.asked
        .iter()
        .enumerate()
        .filter(|(_, (_, body))| {
            body["messages"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()
                .to_string()
                .contains(DONE_MARKED)
        })
        .map(|(n, _)| n)
        .collect()
}

/// A call that waited for the person's confirmation when Salsa restarted never ran, nor did
/// those that come after it; whether one before it ran isn't known.
#[test]
fn a_held_call_a_restart_cut_is_said_not_to_have_run() {
    let session = Session::new(
        &start("anthropic", false, Vec::new()),
        "ru-1/main",
        "box",
        false,
    );
    let call =
        |id: &str, name: &str| json!({"type": "tool_use", "id": id, "name": name, "input": {}});
    let cut = json!([
        call("a", "shell"),
        call("b", "shell"),
        call("c", "shell"),
        call("d", MESSAGE_TOOL)
    ]);
    let words = |held: &[&str]| -> Vec<Value> {
        let held: Vec<String> = held.iter().map(|id| (*id).to_owned()).collect();
        interrupted(&cut, &held, HELD_LOST, &session)
            .iter()
            .map(|r| r["content"][0]["text"].clone())
            .collect()
    };
    // The message was sent before the turn's other calls.
    assert_eq!(
        words(&["b"]),
        [INTERRUPTED, HELD_LOST, HELD_BEFORE, INTERRUPTED]
    );
    assert_eq!(
        words(&["d"]),
        [HELD_BEFORE, HELD_BEFORE, HELD_BEFORE, HELD_LOST]
    );
    assert_eq!(words(&[]), [INTERRUPTED; 4]);
}

#[tokio::test]
async fn a_restart_says_not_run_only_while_the_call_was_marked_held() {
    let start = Start {
        resume: true,
        ..start("anthropic", false, Vec::new())
    };
    let call =
        json!({"type": "tool_use", "id": "toolu_9", "name": "shell", "input": {"command": "rm x"}});
    let mut kept = saved(&[
        json!({"role": "user", "content": [text_block("Remove x")]}),
        json!({"role": "assistant", "content": [call]}),
    ]);
    // Without its mark, taken away just before it is sent again, it may have run.
    for (mark, said) in [(None, INTERRUPTED), (Some(json!(["toolu_9"])), HELD_LOST)] {
        if let Some(mark) = mark {
            kept[HELD] = mark;
        }
        let end = Does::Tool(DONE_TOOL, json!({"summary": "Looked."}));
        let edge = Edge {
            answers: VecDeque::from([answer_of(Wire::Messages, 0, &[end])]),
            kept: Some(kept.clone()),
            ..Edge::default()
        };
        let (ours, theirs) = IpcSocket::pair().unwrap();
        let served = tokio::spawn(edge.serve(ours));
        let mut link = Link::new(IpcSocket::from_owned(theirs).unwrap());
        run(&mut link, &start, Wire::Messages).await.unwrap();
        drop(link);
        let edge = served.await.unwrap();
        let heard = &edge.asked[0].1["messages"][2]["content"][0]["content"][0]["text"];
        assert_eq!(*heard, said);
    }
}

#[tokio::test]
async fn the_end_waits_once_for_the_person_to_see_the_marks() {
    // A real model drew where something was and called task_done two seconds
    // later, and the marks went with the run's session before the person had looked. Its
    // task_done is answered DONE_MARKED: it says where in words, the run waits for the person's
    // reply with the circle still there, and its next task_done ends the run.
    let w = Wire::Messages;
    let done = |n| answer_of(w, n, &[Does::Tool(DONE_TOOL, json!({"summary": "Shown."}))]);
    let words = json!({"content": [{"type": "text", "text": "The password field is in the middle: I circled it."}],
        "stop_reason": "end_turn", "usage": {"input_tokens": 10, "output_tokens": 5}});
    let (ended, edge) = conversed(
        vec![
            answer_of(w, 0, &[Does::Tool(SHOW_TOOL, circle())]),
            done(1),
            words.clone(),
            done(3),
        ],
        &["Thanks, I see it."],
    )
    .await;
    assert_eq!(ended, (Outcome::Done, "Shown.".to_owned()));
    assert_eq!(held_in(&edge), [2]);
    // The marks were never cleared: they stayed until the run's end closed its session.
    assert_eq!(tools(&edge), ["annotate"]);
    assert!(
        edge.asked[3].1["messages"]
            .to_string()
            .contains("Thanks, I see it.")
    );

    // A model that ends again at once ends the run; new marks hold its end once more.
    let (ended, edge) = conversed(
        vec![
            answer_of(w, 0, &[Does::Tool(SHOW_TOOL, circle())]),
            done(1),
            answer_of(w, 2, &[Does::Tool(SHOW_TOOL, circle())]),
            done(3),
            done(4),
        ],
        &[],
    )
    .await;
    assert_eq!(ended.0, Outcome::Done);
    assert_eq!(held_in(&edge), [2, 4]);

    // A refused draw is no new mark: the end held once already ends.
    let off = json!({"marks": [{"type": "circle", "rect": {"x": 2000, "y": 300, "width": 220, "height": 40}}]});
    let (ended, edge) = conversed(
        vec![
            answer_of(w, 0, &[Does::Tool(SHOW_TOOL, circle())]),
            done(1),
            answer_of(w, 2, &[Does::Tool(SHOW_TOOL, off)]),
            done(3),
        ],
        &[],
    )
    .await;
    assert_eq!(ended.0, Outcome::Done);
    assert_eq!(held_in(&edge), [2]);
    assert!(
        edge.asked[3].1["messages"]
            .to_string()
            .contains("Not shown: out_of_bounds")
    );

    // A model that said where in words and waited, as the system prompt asks: the person had the
    // marks before them, and its task_done after their reply ends the run.
    let (ended, edge) = conversed(
        vec![
            answer_of(w, 0, &[Does::Tool(SHOW_TOOL, circle())]),
            words.clone(),
            done(2),
        ],
        &["Thanks."],
    )
    .await;
    assert_eq!(ended.0, Outcome::Done);
    assert!(held_in(&edge).is_empty());

    // So did one that asked for the person beside its circle.
    let (ended, edge) = conversed(
        vec![
            answer_of(
                w,
                0,
                &[
                    Does::Tool(SHOW_TOOL, circle()),
                    Does::Tool(
                        ASK_TOOL,
                        json!({"kind": "login", "reason": "Sign in, please"}),
                    ),
                ],
            ),
            done(1),
        ],
        &[],
    )
    .await;
    assert_eq!(ended.0, Outcome::Done);
    assert!(held_in(&edge).is_empty());

    // Marks gone before the end (the model's clear) hold nothing.
    let (ended, edge) = conversed(
        vec![
            answer_of(w, 0, &[Does::Tool(SHOW_TOOL, circle())]),
            answer_of(w, 1, &[Does::Tool(SHOW_TOOL, json!({"clear": true}))]),
            done(2),
        ],
        &[],
    )
    .await;
    assert_eq!(ended.0, Outcome::Done);
    assert!(held_in(&edge).is_empty());
}
