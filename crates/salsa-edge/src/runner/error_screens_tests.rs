//! The screen of a call that didn't run, on every wire.
//! The loop answers such a call as an error and shows the screen now; the Messages API takes no
//! image in an errored `tool_result` (a 400, which failed a real model's run). Each test here runs
//! the whole loop ([`run`]) against a scripted edge, through each place it answers a call with an
//! error, over one target and over several, and reads the requests it sent to its provider.

use std::collections::VecDeque;

use salsa_ipc::IpcSocket;
use salsa_ipc::runner::{FromRunner, Head, Outcome, Start, Target, ToRunner, parts};
use serde_json::{Value, json};

use super::*;
use crate::runner::screens::testing::shot_of;
use crate::runner::{gemini, openai};

/// What the scripted edge's `act` answers.
#[derive(Debug, Clone, Copy)]
pub(in crate::runner) enum Act {
    /// It ran: the screen after it.
    Ran,
    /// The screen changed under it: nothing ran, and this is the screen now.
    Stale,
    /// A person has the desktop: the lease's wait then gives the hand-back, with the screen.
    Revoked,
    /// It stopped after its first action (a policy on the window held the rest).
    Stopped,
    /// The desktop went away under it: sent again, its step is stale, with the screen now.
    Cut,
    /// Its session had ended under the run: nothing ran, and the run opens it again.
    Expired,
    /// Policy holds it for the person, who decides at once.
    Held,
    /// Policy holds it for the person, and nobody answers in time.
    Lapsed,
    /// The same, and the person asks again later.
    LapsedAskedAgain,
}

/// The edge, scripted: what it answers, and what the runner sent.
#[derive(Default)]
pub(in crate::runner) struct Edge {
    /// The model's answers, in its vendor's own form, in order.
    pub(in crate::runner) answers: VecDeque<Value>,
    pub(in crate::runner) acts: VecDeque<Act>,
    /// The answer's `lapsed`, when the call that is held now lapses rather than being decided.
    pub(in crate::runner) lapses: Option<&'static str>,
    /// What the edge's wait answers.
    pub(in crate::runner) wait: Option<Value>,
    /// The person's replies to the model's words, in order.
    pub(in crate::runner) replies: VecDeque<String>,
    /// An Ask's messages, in order: each heard alone, the first before
    /// the model is asked, each other as the run waits for the person.
    pub(in crate::runner) heard: VecDeque<Value>,
    /// Whether a hear that waits, once those and the replies are all heard, hangs up (the person
    /// closed the Ask): else the script is short.
    pub(in crate::runner) hang_up: bool,
    /// Whether the Ask's first message was heard.
    pub(in crate::runner) heard_first: bool,
    /// The conversation kept before a restart.
    pub(in crate::runner) kept: Option<Value>,
    /// The screens it showed, in order: the last is the screen now.
    pub(in crate::runner) shown: Vec<String>,
    /// The requests to the provider: each one's path and body.
    pub(in crate::runner) asked: Vec<(String, Value)>,
    /// The runner's tool calls, in order: each one's tool and arguments.
    pub(in crate::runner) calls: Vec<(String, Value)>,
    /// As each came, the model's calls that the kept conversation said were held.
    pub(in crate::runner) held: Vec<Option<Value>>,
}

impl Edge {
    /// A new screen.
    fn screen(&mut self) -> Value {
        let png = shot_of(self.shown.len());
        self.shown.push(png.clone());
        json!({"type": "image", "data": png, "mimeType": "image/png"})
    }

    /// An observation's members, at a new step.
    fn seen(&self) -> Value {
        json!({"step": format!("0.{}.0", self.shown.len()),
            "observation": {"image": {"width": 1366, "height": 768}}})
    }

    fn refused(&self, code: &str) -> Value {
        json!({"isError": true, "structuredContent": {"code": code, "message": "no"}, "content": []})
    }

    fn tool(&mut self, tool: &str, args: &Value) -> Value {
        self.calls.push((tool.to_owned(), args.clone()));
        let held = self.kept.as_ref().and_then(|k| k.get(HELD)).cloned();
        self.held.push(held);
        match tool {
            "session_open" if args.get("image").is_some() => {
                let screen = self.screen();
                let mut sc = self.seen();
                sc["handle"] = format!("sh-{}", args["target"].as_str().unwrap()).into();
                json!({"structuredContent": sc, "content": [screen]})
            }
            "session_open" => json!({"structuredContent": {"handle": "sh-box"}, "content": []}),
            "act" => match self.acts.pop_front().expect("an act the script has") {
                Act::Ran => {
                    let screen = self.screen();
                    json!({"structuredContent": self.seen(), "content": [screen]})
                }
                act @ (Act::Stale | Act::Cut) => {
                    let screen = self.screen();
                    let mut sc = self.seen();
                    if matches!(act, Act::Cut) {
                        sc["cut"] = true.into();
                    }
                    sc["code"] = "stale_observation".into();
                    sc["message"] = "the screen changed under the act's target".into();
                    json!({"isError": true, "structuredContent": sc, "content": [screen]})
                }
                Act::Revoked => self.refused("control_revoked"),
                Act::Expired => self.refused("session_expired"),
                act @ (Act::Held | Act::Lapsed | Act::LapsedAskedAgain) => {
                    self.lapses = match act {
                        Act::Lapsed => Some(""),
                        Act::LapsedAskedAgain => Some("ask_again"),
                        _ => None,
                    };
                    let mut held = self.refused("approval_required");
                    held["structuredContent"]["approval"] = json!({"id": "ap-1"});
                    held
                }
                Act::Stopped => {
                    let screen = self.screen();
                    let mut sc = self.seen();
                    sc["stopped"] = "the person's policy holds what comes next".into();
                    sc["actions"] = 1.into();
                    json!({"structuredContent": sc, "content": [screen]})
                }
            },
            "wait_event" if args.get("approval_id").is_some() => {
                let status = if self.lapses.is_some() {
                    "expired"
                } else {
                    "confirmed"
                };
                json!({"structuredContent": {"event": "approval_decided",
                    "lapsed": self.lapses,
                    "approval": {"id": "ap-1", "status": status}}, "content": []})
            }
            // The lease's wait: the person hands the desktop back.
            "wait_event" => {
                let screen = self.screen();
                let mut sc = self.seen();
                sc["event"] = "lease_returned".into();
                json!({"structuredContent": sc, "content": [screen]})
            }
            // A look: the screen now.
            "observe" => {
                let screen = self.screen();
                json!({"structuredContent": self.seen(), "content": [screen]})
            }
            // The marks drawn: as many as asked, none after a clear alone;
            // one off the image refused.
            "annotate" if args.pointer("/marks/0/rect/x").and_then(Value::as_u64) >= Some(1366) => {
                self.refused("out_of_bounds")
            }
            "annotate" => {
                let count = args["marks"].as_array().map_or(0, Vec::len);
                json!({"structuredContent": {"handle": args["handle"], "ids": (1..=count).collect::<Vec<_>>(), "count": count}, "content": []})
            }
            // A request for a person, which the lease's wait then sees handed back.
            "request_human" => {
                json!({"structuredContent": {"request": {"id": "rq-1", "state": "pending"}}, "content": []})
            }
            other => panic!("the script has no answer to {other}"),
        }
    }

    /// The answer to the runner's request; none hangs up.
    fn answer(&mut self, head: Head, data: &[u8]) -> Option<Vec<u8>> {
        let json = |v: Value| serde_json::to_vec(&v).unwrap();
        if let Head::Hear { wait } = head {
            // The Ask's first message is heard before the model is asked anything; the others
            // as the run waits for the person.
            if (wait || !self.heard_first)
                && let Some(message) = self.heard.pop_front()
            {
                self.heard_first = true;
                return Some(json(json!({ "messages": [message] })));
            }
            if wait && self.replies.is_empty() && self.hang_up {
                return None;
            }
        }
        Some(match head {
            Head::Call { tool } => {
                let args: Value = serde_json::from_slice(data).unwrap();
                json(self.tool(&tool, &args))
            }
            Head::Ask { path, betas } => {
                assert!(betas.is_empty());
                self.asked
                    .push((path, serde_json::from_slice(data).unwrap()));
                let body = self.answers.pop_front().expect("an answer the script has");
                json(json!({"status": 200, "body": body}))
            }
            Head::Hear { wait: false } => json(json!({"messages": []})),
            Head::Hear { wait: true } => {
                let reply = self.replies.pop_front().expect("a reply the script has");
                json(json!({"messages": [reply]}))
            }
            Head::Save => {
                self.kept = Some(serde_json::from_slice(data).unwrap());
                Vec::new()
            }
            Head::Load => self
                .kept
                .as_ref()
                .map(|k| json(k.clone()))
                .unwrap_or_default(),
            Head::Wait => json(self.wait.take().expect("a wait the script has")),
            Head::Skill => panic!("the run uses no skill"),
        })
    }

    /// Answers the runner's requests until it closes the channel.
    pub(in crate::runner) async fn serve(mut self, socket: IpcSocket) -> Self {
        let mut open: Option<(Head, Vec<u8>)> = None;
        while let Ok(Some(FromRunner::Part {
            id,
            head,
            data,
            last,
        })) = socket.recv::<FromRunner>().await
        {
            match (&mut open, head) {
                (None, Some(head)) => open = Some((head, data)),
                (Some((_, so_far)), None) => so_far.extend_from_slice(&data),
                _ => panic!("the runner broke the protocol"),
            }
            if !last {
                continue;
            }
            let (head, data) = open.take().unwrap();
            let Some(answer) = self.answer(head, &data) else {
                break;
            };
            for (part, last) in parts(&answer) {
                let part = ToRunner::Part {
                    id,
                    data: part.to_vec(),
                    last,
                };
                socket.send(&part).await.unwrap();
            }
        }
        self
    }
}

/// One of the model's calls, whatever its vendor.
#[derive(Debug, Clone)]
pub(in crate::runner) enum Does {
    Click,
    Type,
    /// A screenshot: a look, with no action.
    Look,
    /// A click that names no place: the runner can't run it.
    Broken,
    /// A tool of the runner's own, and its input.
    Tool(&'static str, Value),
}

/// The model's answer `n` that makes `calls`, as its vendor gives it.
pub(in crate::runner) fn answer_of(wire: Wire, n: usize, calls: &[Does]) -> Value {
    match wire {
        Wire::Messages => {
            let content: Vec<Value> = calls
                .iter()
                .enumerate()
                .map(|(k, call)| {
                    let id = format!("toolu_{n}_{k}");
                    let computer = |name: &str, input: Value| {
                        json!({"type": "tool_use", "id": id, "name": name, "toolset_name": "computer", "input": input})
                    };
                    match call {
                        Does::Click => computer("left_click", json!({"coordinate": [100, 100]})),
                        Does::Type => computer("type", json!({"text": "salsa"})),
                        Does::Look => computer("screenshot", json!({})),
                        Does::Broken => computer("left_click", json!({"coordinate": "there"})),
                        Does::Tool(name, input) => {
                            json!({"type": "tool_use", "id": id, "name": name, "input": input})
                        }
                    }
                })
                .collect();
            json!({"content": content, "stop_reason": "tool_use",
                "usage": {"input_tokens": 10, "output_tokens": 5}})
        }
        Wire::Responses => {
            // A run of computer actions is one computer call.
            let mut output: Vec<Value> = Vec::new();
            for (k, call) in calls.iter().enumerate() {
                let action = match call {
                    Does::Click => json!({"type": "click", "button": "left", "x": 100, "y": 100}),
                    Does::Type => json!({"type": "type", "text": "salsa"}),
                    Does::Look => json!({"type": "screenshot"}),
                    Does::Broken => json!({"type": "click", "button": "left"}),
                    Does::Tool(name, input) => {
                        output.push(
                            json!({"type": "function_call", "call_id": format!("call_{n}_{k}"),
                            "name": name, "arguments": input.to_string()}),
                        );
                        continue;
                    }
                };
                match output.last_mut().filter(|o| o["type"] == "computer_call") {
                    Some(call) => call["actions"].as_array_mut().unwrap().push(action),
                    None => output.push(
                        json!({"type": "computer_call", "call_id": format!("call_{n}_{k}"),
                        "status": "completed", "actions": [action]}),
                    ),
                }
            }
            json!({"status": "completed", "output": output,
                "usage": {"input_tokens": 10, "output_tokens": 5}})
        }
        Wire::Interactions => {
            let steps: Vec<Value> = calls
                .iter()
                .enumerate()
                .map(|(k, call)| {
                    let (name, arguments) = match call {
                        Does::Click => ("click", json!({"x": 100, "y": 100})),
                        Does::Type => ("type", json!({"text": "salsa"})),
                        Does::Look => ("take_screenshot", json!({})),
                        Does::Broken => ("click", json!({})),
                        Does::Tool(name, input) => (*name, input.clone()),
                    };
                    json!({"type": "function_call", "id": format!("fc_{n}_{k}"), "name": name, "arguments": arguments})
                })
                .collect();
            json!({"status": "requires_action", "steps": steps,
                "usage": {"total_input_tokens": 10, "total_output_tokens": 5}})
        }
    }
}

/// An answer's content in the loop's conversation, as its wire read it.
fn content_of(wire: Wire, answer: &Value) -> Value {
    match wire {
        Wire::Messages => answer["content"].clone(),
        Wire::Responses => openai::answer(answer).unwrap()["content"].clone(),
        Wire::Interactions => gemini::answer(answer).unwrap()["content"].clone(),
    }
}

/// A place the loop answers a call with an error and the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Case {
    /// The screen changed between the model's screenshot and its act.
    Stale,
    /// A person took the desktop over in the middle of the act, and handed it back.
    TakeOver,
    /// A call the runner can't run, after one that ran: the calls after it are halted.
    Halted,
    /// An act that stopped part-way.
    Stopped,
    /// A wait the edge couldn't hold, in a run resumed in its wait.
    WaitError,
    /// A restart of Salsa in the middle of the turn.
    Restart,
    /// The desktop's session ended under the run: the
    /// run opens it again, and shows the new session's screen.
    Ended,
}

const CASES: [Case; 7] = [
    Case::Stale,
    Case::TakeOver,
    Case::Halted,
    Case::Stopped,
    Case::WaitError,
    Case::Restart,
    Case::Ended,
];

impl Case {
    /// What the errored result says, in part.
    fn words(self) -> &'static str {
        match self {
            Case::Stale => NOT_RUN_STALE,
            Case::TakeOver => NOT_RUN_LEASE,
            Case::Halted => HALT,
            Case::Stopped => "Not run: the person's policy holds what comes next.",
            Case::WaitError => "Salsa couldn't wait: the edge lost it",
            Case::Restart => INTERRUPTED,
            Case::Ended => {
                "Not run: the session on desk ended under the run, and Salsa opened it again"
            }
        }
    }
}

/// Runs `case` on `wire`, over one desktop or over a desktop and an SSH host: the requests the
/// run sent to its provider (each one's body), and the screen when the calls were answered.
async fn requests(case: Case, wire: Wire, several: bool) -> (Vec<Value>, String) {
    let (kind, path) = match wire {
        Wire::Messages => ("anthropic", PATH),
        Wire::Responses => ("openai", openai::PATH),
        Wire::Interactions => ("gemini", gemini::PATH),
    };
    let resume = matches!(case, Case::WaitError | Case::Restart);
    let start = Start {
        run: "ru-1".into(),
        task: "Type salsa in the window".into(),
        target: "desk".into(),
        desktop: true,
        about: String::new(),
        also: if several {
            vec![Target {
                name: "box".into(),
                desktop: false,
                about: String::new(),
            }]
        } else {
            Vec::new()
        },
        kind: kind.into(),
        model: "model-replay".into(),
        max_turns: 10,
        resume,
        max_wait_s: 3600,
        skills: Vec::new(),
        guide: None,
    };
    // The turn the case is about: computer calls, and over several targets a command after them.
    let mut turn = match case {
        Case::Halted => vec![Does::Click, Does::Broken, Does::Type],
        Case::WaitError if several => {
            vec![Does::Tool(
                WAIT_TOOL,
                json!({"what": "the page", "target": "desk"}),
            )]
        }
        Case::WaitError => vec![Does::Tool(WAIT_TOOL, json!({"what": "the page"}))],
        _ => vec![Does::Click, Does::Type],
    };
    if several && case != Case::WaitError {
        turn.push(Does::Tool(
            "shell",
            json!({"target": "box", "command": "date"}),
        ));
    }
    let turn = answer_of(wire, 0, &turn);
    let done = answer_of(
        wire,
        1,
        &[Does::Tool(DONE_TOOL, json!({"summary": "Typed."}))],
    );
    let mut edge = Edge {
        answers: VecDeque::from([done]),
        acts: VecDeque::from(match case {
            Case::Stale => vec![Act::Stale],
            Case::TakeOver => vec![Act::Revoked],
            Case::Halted => vec![Act::Ran],
            Case::Stopped => vec![Act::Stopped],
            Case::Ended => vec![Act::Expired],
            Case::WaitError | Case::Restart => Vec::new(),
        }),
        ..Edge::default()
    };
    if resume {
        // As the run kept it: its first screen said in words.
        edge.kept = Some(saved(&[
            json!({"role": "user", "content": [text_block(&start.task), image_block(&shot_of(99))]}),
            json!({"role": "assistant", "content": content_of(wire, &turn)}),
        ]));
        edge.wait = Some(json!({"error": "the edge lost it"}));
    } else {
        edge.answers.push_front(turn);
    }
    let (ours, theirs) = IpcSocket::pair().unwrap();
    let served = tokio::spawn(edge.serve(ours));
    let mut link = Link::new(IpcSocket::from_owned(theirs).unwrap());
    let ended = match run(&mut link, &start, wire).await {
        Ok(ended) => ended,
        Err(broken) => panic!("{case:?} on {wire:?}: {broken:?}"),
    };
    assert_eq!(
        ended,
        (Outcome::Done, "Typed.".to_owned()),
        "{case:?} on {wire:?}"
    );
    drop(link);
    let edge = served.await.unwrap();
    assert!(edge.answers.is_empty() && edge.acts.is_empty());
    assert!(edge.asked.iter().all(|(to, _)| to == path));
    let now = edge.shown.last().unwrap().clone();
    (edge.asked.into_iter().map(|(_, body)| body).collect(), now)
}

/// Every string in `v`.
fn strings<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
    match v {
        Value::String(s) => out.push(s),
        Value::Array(items) => items.iter().for_each(|v| strings(v, out)),
        Value::Object(map) => map.values().for_each(|v| strings(v, out)),
        _ => {}
    }
}

/// How many times `request` holds the screen `png` (as it is, or as a data URL).
fn holds(request: &Value, png: &str) -> usize {
    let mut all = Vec::new();
    strings(request, &mut all);
    all.iter().filter(|s| s.ends_with(png)).count()
}

/// Whether `request` says `words` somewhere.
fn says(request: &Value, words: &str) -> bool {
    let mut all = Vec::new();
    strings(request, &mut all);
    all.iter().any(|s| s.contains(words))
}

fn kind(block: &Value) -> &str {
    block["type"].as_str().unwrap_or_default()
}

/// Holds a Messages API request to what the API takes of a turn's results: an errored result is
/// text alone, every call of an answer is answered in the next message, and a message's results
/// come before anything else in it.
fn the_api_takes(request: &Value, what: &str) {
    let messages = request["messages"].as_array().unwrap();
    for (at, message) in messages.iter().enumerate() {
        let blocks = message["content"].as_array().unwrap();
        if message["role"] == "assistant" {
            let calls: Vec<&Value> = blocks
                .iter()
                .filter(|b| kind(b) == "tool_use")
                .map(|b| &b["id"])
                .collect();
            let results: Vec<&Value> = messages[at + 1]["content"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|b| kind(b) == "tool_result")
                .map(|b| &b["tool_use_id"])
                .collect();
            assert_eq!(calls, results, "{what}: message {at}'s calls");
            continue;
        }
        let results = blocks
            .iter()
            .take_while(|b| kind(b) == "tool_result")
            .count();
        assert!(
            blocks[results..].iter().all(|b| kind(b) != "tool_result"),
            "{what}: message {at} has a result after its words or its screen"
        );
        for result in &blocks[..results] {
            let inner = result["content"].as_array().unwrap();
            assert!(
                !inner.is_empty(),
                "{what}: message {at} has an empty result"
            );
            if result["is_error"] == true {
                assert!(
                    inner.iter().all(|b| kind(b) == "text"),
                    "{what}: message {at} has an errored result that holds more than text: {result}"
                );
            }
        }
    }
}

#[tokio::test]
async fn no_messages_request_holds_an_errored_result_with_a_screenshot() {
    for several in [false, true] {
        for case in CASES {
            let what = format!("{case:?}, several targets: {several}");
            let (asked, now) = requests(case, Wire::Messages, several).await;
            // A run that went on after a restart asks once: its first request is the one
            // after the cut turn or the wait.
            let resumed = matches!(case, Case::WaitError | Case::Restart);
            assert_eq!(asked.len(), if resumed { 1 } else { 2 }, "{what}");
            for request in &asked {
                the_api_takes(request, &what);
            }
            // The model is told, in an errored result, and sees the screen now once: after
            // the results of the turn's message.
            let last = asked.last().unwrap();
            let results = last["messages"].as_array().unwrap().last().unwrap();
            let blocks = results["content"].as_array().unwrap();
            let told = blocks.iter().any(|b| {
                kind(b) == "tool_result" && b["is_error"] == true && says(b, case.words())
            });
            assert!(told, "{what}: {results}");
            let screens: Vec<&Value> = blocks
                .iter()
                .filter(|b| kind(b) == "image")
                .map(|b| &b["source"]["data"])
                .collect();
            assert_eq!(screens, [now.as_str()], "{what}: {results}");
            assert_eq!(kind(blocks.last().unwrap()), "image", "{what}");
            assert_eq!(holds(last, &now), 1, "{what}");
            // Every call is answered: an error for each that didn't run.
            let errors = blocks.iter().filter(|b| b["is_error"] == true).count();
            let all = blocks.iter().filter(|b| kind(b) == "tool_result").count();
            let ran = usize::from(matches!(case, Case::Halted | Case::Stopped));
            assert_eq!(errors, all - ran, "{what}: {results}");
        }
    }
}

#[tokio::test]
async fn the_other_wires_requests_hold_the_screen_of_a_call_that_didn_t_run() {
    for wire in [Wire::Responses, Wire::Interactions] {
        for several in [false, true] {
            for case in CASES {
                let what = format!("{case:?} on {wire:?}, several targets: {several}");
                let (asked, now) = requests(case, wire, several).await;
                let last = asked.last().unwrap();
                assert_eq!(holds(last, &now), 1, "{what}: {last}");
                assert!(says(last, case.words()), "{what}: {last}");
                // Where each vendor reads it: OpenAI in the computer call's output, which must
                // hold a screenshot (a function's result takes it beside its words); Gemini in
                // the function's result.
                let input = last["input"].as_array().unwrap();
                let shown: Vec<&str> = input
                    .iter()
                    .filter(|item| holds(item, &now) == 1)
                    .map(kind)
                    .collect();
                let want = match (wire, case) {
                    (Wire::Interactions, _) => "function_result",
                    (Wire::Responses, Case::WaitError) => "function_call_output",
                    (Wire::Responses, Case::Restart) if several => "function_call_output",
                    _ => "computer_call_output",
                };
                assert_eq!(shown, [want], "{what}: {last}");
            }
        }
    }
}
