//! An Ask's guide run: a person working in a desktop of their own asks
//! about what is on its screen, and the model answers in words and with marks drawn on their view
//! of it ([`SHOW_TOOL`], `annotate` on their session).
//!
//! - **What the model sees** is only what the person sends: their words, and with each, the
//!   picture of the screen they chose to send (or none). Never the screen itself, nor anything
//!   between their pictures.
//! - **Its only tool** is [`SHOW_TOOL`], in the newest picture's pixels (Gemini's grid over it):
//!   it can't act, observe or open a session. That is the edge's to enforce (its grants), whatever
//!   this loop offers: a call of another tool is answered here as unknown, and refused there.
//! - **Its turns:** an answer in words waits for the person's next question, which comes with its
//!   own picture; a turn with marks goes on to the model's words. [`Start::max_turns`] bounds the
//!   turns of each question. The run ends when the person closes it or leaves the session (the
//!   edge's), or when the model gives up.

use salsa_ipc::runner::{Outcome, Start};
use serde_json::{Map, Value, json};

use super::anthropic::{
    MAX_TOKENS, Next, SHOW_TOOL, image_block, next, result, show_tool_about, text_block,
};
use super::{Broken, Link, Wire};

/// A message of the person's: their words, and the picture of their screen they sent with them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Heard {
    pub(crate) text: String,
    /// In base64: a PNG.
    pub(crate) picture: Option<String>,
}

/// How long the guide's marks last at most: annotate's longest. A new picture, a clear or the
/// run's end ends them sooner.
const TTL_MS: u64 = crate::marks::MAX_TTL_MS;

pub(crate) const SYSTEM: &str = "You help a person with what is on their computer's screen, \
    through Salsa. They ask you about it, and may send a picture of their screen with each \
    question: you see nothing else of it, neither the screen itself nor what happens between \
    their pictures. Answer in words, short and plain. When the answer is a place on the screen \
    (where to click, what to look at, where something is), also show it with show_on_screen, in \
    the newest picture's coordinates: circle or box it, point at it, or leave a short note beside \
    it. You can't use the computer: you can't click, type, or see more than they send. When you \
    need to see the screen and have no picture, or it has changed since, ask them to send one \
    with their next question. A mark is no substitute for an answer in words. Then end your turn \
    with no tool call: their next question comes as your next message.";

const SHOW_ABOUT: &str = "Draw on the person's view of their screen (never on the computer \
    itself): circle or box what you mean, point at it, or leave a short note beside it, in the \
    coordinates of the newest picture they sent. Your marks stay until clear, for ten minutes, or \
    until the person closes the conversation.";

/// What the model hears when it calls a tool other than [`SHOW_TOOL`].
fn unknown(name: &str) -> String {
    format!(
        "Salsa has no tool named {name}: you can only show_on_screen and answer in words. You \
         can't act on the computer or see more of it than the person sends."
    )
}

/// The person's messages `heard`, each its words and then its picture, at the end of the user
/// message `user`.
fn add_heard(user: &mut Value, heard: &[Heard]) {
    if let Some(content) = user.get_mut("content").and_then(Value::as_array_mut) {
        for h in heard {
            if !h.text.is_empty() {
                content.push(text_block(&h.text));
            }
            match &h.picture {
                Some(png) => content.push(image_block(png)),
                None => content.push(text_block(
                    "(The person sent no picture of their screen with this.)",
                )),
            }
        }
    }
}

/// The tool calls of `content`: each one's id, name and input.
fn calls(content: &Value) -> Vec<(String, String, Map<String, Value>)> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
        .map(|b| {
            let s = |k: &str| b.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
            let input = b
                .get("input")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            (s("id"), s("name"), input)
        })
        .collect()
}

/// Draws a [`SHOW_TOOL`] call's marks on the person's session `handle`, in `space`: its result's
/// text, and whether it is an error.
async fn show(
    link: &mut Link,
    handle: &str,
    space: &str,
    input: &Map<String, Value>,
) -> Result<(String, bool), Broken> {
    let mut args = json!({"handle": handle, "space": space, "ttl_ms": TTL_MS});
    for key in ["marks", "clear"] {
        if let Some(v) = input.get(key).filter(|v| !v.is_null()) {
            args[key] = v.clone();
        }
    }
    let out = link.call("annotate", args).await?;
    if out.is_error {
        return Ok((
            format!("Not shown: {}: {}", out.code(), out.message()),
            true,
        ));
    }
    Ok((
        match out.sc.get("count").and_then(Value::as_u64).unwrap_or(0) {
            0 => "Your marks are gone from the person's view.".to_owned(),
            1 => "The person sees your mark, over their screen.".to_owned(),
            n => format!("The person sees your {n} marks, over their screen."),
        },
        false,
    ))
}

/// Answers the person's questions until the run ends: the outcome and its text.
pub(crate) async fn run(
    link: &mut Link,
    start: &Start,
    wire: Wire,
) -> Result<(Outcome, String), Broken> {
    let handle = start.guide.clone().unwrap_or_default();
    let space = if wire == Wire::Interactions {
        super::gemini::SPACE
    } else {
        "image"
    };
    let tools = json!([show_tool_about(SHOW_ABOUT)]);
    // The question, and the picture sent with it (the edge's first message); the task's words
    // when none is there.
    let mut first = json!({"role": "user", "content": []});
    let heard = link.heard(false).await?;
    if heard.is_empty() {
        add_heard(
            &mut first,
            &[Heard {
                text: start.task.clone(),
                picture: None,
            }],
        );
    } else {
        add_heard(&mut first, &heard);
    }
    let mut messages = vec![first];
    let mut turns = 0;
    loop {
        if turns >= start.max_turns {
            return Ok((
                Outcome::Turns,
                format!(
                    "The run reached its limit of {} model turns for one question",
                    start.max_turns
                ),
            ));
        }
        turns += 1;
        // What the person said since the last turn joins it.
        let said = link.heard(false).await?;
        if let Some(last) = messages.last_mut() {
            add_heard(last, &said);
        }
        let body = json!({
            "model": start.model,
            "max_tokens": MAX_TOKENS,
            "system": SYSTEM,
            "messages": messages,
            "tools": tools,
        });
        let (status, answer) = match wire.ask(link, &start.run, body).await? {
            Ok(answered) => answered,
            Err(why) => return Ok((Outcome::Failed, why)),
        };
        if status != 200 {
            let message = answer
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("no message");
            return Ok((
                Outcome::Failed,
                format!("the provider answered {status}: {message}"),
            ));
        }
        let content = match next(&answer) {
            Next::Act(content) | Next::Ask(content) => content,
            // An answer with no words waits for the person too: the conversation is theirs to end.
            Next::End(Outcome::Done, _) => answer.get("content").cloned().unwrap_or(json!([])),
            Next::End(outcome, text) => return Ok((outcome, text)),
        };
        messages.push(json!({"role": "assistant", "content": content}));
        let calls = calls(&content);
        if calls.is_empty() {
            // Its answer: the person's next question is the next turn's, with its picture.
            let reply = link.heard(true).await?;
            turns = 0;
            let mut user = json!({"role": "user", "content": []});
            add_heard(&mut user, &reply);
            messages.push(user);
            continue;
        }
        let mut results = Vec::new();
        for (id, name, input) in calls {
            let (text, error) = if name == SHOW_TOOL {
                show(link, &handle, space, &input).await?
            } else {
                (unknown(&name), true)
            };
            results.push(result(&id, false, vec![text_block(&text)], error));
        }
        messages.push(json!({"role": "user", "content": results}));
    }
}

#[cfg(test)]
#[path = "guide_tests.rs"]
mod tests;
