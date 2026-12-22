//! The prompt cache's markers on a Messages API request. A run sends its
//! whole conversation at every turn, so every turn but the first begins with the request before
//! it: marked, the provider reads that from its cache (a tenth of the input price or less, and a
//! sooner answer) and writes only what the last turn added.
//!
//! - **Where:** [`mark`] sets `cache_control` on at most [`MARKERS`] blocks: the system prompt
//!   (the tools render before it, so one marker holds both), the end of the conversation, and the
//!   end of the conversation as the request before had it. That last one is the entry the request
//!   before wrote, found whatever the turn between them added: the API looks only 20 blocks behind
//!   a marker for an earlier entry.
//! - **On the request, never the conversation:** the runner keeps and saves its conversation
//!   without them (`anthropic::run`'s `messages`, `anthropic::saved`). A marker kept on an old
//!   turn would pile up past the four a request may carry, and a resumed run would carry stale
//!   ones.
//! - **The Messages wire only** ([`super::Wire::Messages`]): the other vendors' wires translate
//!   the unmarked body, and their caching is their own ([`super::openai`]'s and
//!   [`super::gemini`]'s words say what a run does for it).
//! - **Five minutes,** the default lifetime, which each read renews: a run's turns are seconds
//!   apart. A run that waited longer (`wait_for`, a held call, `ask_person`) writes its prefix
//!   again at its next turn. The one-hour lifetime's write costs twice the input price.
//! - **What keeps it working:** nothing before the newest turn may change between two requests
//!   of a run: the loop only appends, and the system prompt and the tools hold no time, id or
//!   counter (`anthropic::prefix`). A broken cache is silent, since every request still succeeds:
//!   a run's `usage` events say what it read from the cache (`cached`), and `checks/app/runs.sh
//!   cache` holds the requests to this.
//! - **Old screenshots leave in batches, before the request is marked**
//!   ([`super::screens::leave_old_out`]): the runner says them in words itself, sixteen at a step,
//!   and asks the API for no clearing. A step rewrites the prompt from the oldest screenshot of
//!   its batch, so that one request reads only what comes before it (the system prompt and the
//!   tools) and writes the conversation again; every request between two steps begins with the
//!   one before it and reads it whole. The API's own clearing (`clear_tool_uses_20250919`), which
//!   a desktop run asked for before, changed the prompt at most turns past its trigger: those
//!   turns read 37% of their tokens from the cache.

use serde_json::{Value, json};

/// The most markers [`mark`] sets. The API takes four in a request.
pub(crate) const MARKERS: usize = 3;

fn marker() -> Value {
    json!({"type": "ephemeral"})
}

/// Whether a content block may carry a marker: the API refuses one on an empty text block and on
/// a thinking block.
fn markable(block: &Value) -> bool {
    match block.get("type").and_then(Value::as_str) {
        Some("text") => block
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(|t| !t.trim().is_empty()),
        Some("thinking" | "redacted_thinking") | None => false,
        Some(_) => true,
    }
}

/// Marks the Messages API request `body` for the prompt cache: its system prompt, as a text block
/// (the wire's other form of it), and the last block of its last two user messages. The newest
/// ends the conversation; the one before ended it in the request before (every request ends with
/// a user message, and a turn adds the model's answer and one user message).
pub(crate) fn mark(body: &mut Value) {
    if let Some(text) = body
        .get("system")
        .and_then(Value::as_str)
        .filter(|t| !t.trim().is_empty())
    {
        body["system"] = json!([{"type": "text", "text": text, "cache_control": marker()}]);
    }
    let users = body
        .get_mut("messages")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .rev()
        .filter(|m| m.get("role").and_then(Value::as_str) == Some("user"))
        .take(MARKERS - 1);
    for user in users {
        let last = user
            .get_mut("content")
            .and_then(Value::as_array_mut)
            .and_then(|blocks| blocks.iter_mut().rev().find(|b| markable(b)))
            .and_then(Value::as_object_mut);
        if let Some(block) = last {
            block.insert("cache_control".into(), marker());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `cache_control` in `v`: the path of the block that carries it.
    fn markers(v: &Value, at: &str, out: &mut Vec<String>) {
        match v {
            Value::Object(map) => {
                if let Some(marker) = map.get("cache_control") {
                    assert_eq!(marker, &json!({"type": "ephemeral"}), "{at}");
                    out.push(at.to_owned());
                }
                for (k, v) in map {
                    markers(v, &format!("{at}/{k}"), out);
                }
            }
            Value::Array(items) => {
                for (i, v) in items.iter().enumerate() {
                    markers(v, &format!("{at}/{i}"), out);
                }
            }
            _ => {}
        }
    }

    fn marked(body: &Value) -> (Value, Vec<String>) {
        let mut sent = body.clone();
        mark(&mut sent);
        let mut at = Vec::new();
        markers(&sent, "", &mut at);
        at.sort();
        (sent, at)
    }

    /// `v` with its markers set aside, and its system prompt as the loop wrote it.
    fn unmarked(v: &Value) -> Value {
        match v {
            Value::Object(map) => Value::Object(
                map.iter()
                    .filter(|(k, _)| *k != "cache_control")
                    .map(|(k, v)| (k.clone(), unmarked(v)))
                    .collect(),
            ),
            Value::Array(items) => Value::Array(items.iter().map(unmarked).collect()),
            other => other.clone(),
        }
    }

    /// A desktop run's conversation after `turns` answers: the task and a screenshot, then at
    /// each turn the model's words, thinking and two calls, and their results (the second with
    /// the screen), the person's words after them at every third.
    fn conversation(turns: usize) -> Vec<Value> {
        let mut messages = vec![json!({"role": "user", "content": [
            {"type": "text", "text": "Type salsa in the window"},
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "png0"}},
        ]})];
        for n in 0..turns {
            messages.push(json!({"role": "assistant", "content": [
                {"type": "thinking", "thinking": "", "signature": format!("sig{n}")},
                {"type": "text", "text": format!("Step {n}.")},
                {"type": "tool_use", "id": format!("t{n}a"), "name": "left_click", "toolset_name": "computer", "input": {"coordinate": [1, 2]}},
                {"type": "tool_use", "id": format!("t{n}b"), "name": "screenshot", "toolset_name": "computer", "input": {}},
            ]}));
            let mut results = vec![
                json!({"type": "tool_result", "tool_use_id": format!("t{n}a"), "toolset_name": "computer", "content": [{"type": "text", "text": "OK"}]}),
                json!({"type": "tool_result", "tool_use_id": format!("t{n}b"), "toolset_name": "computer", "content": [
                    {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": format!("png{n}")}}]}),
            ];
            if n % 3 == 2 {
                results.push(json!({"type": "text", "text": format!("And then {n}.")}));
            }
            messages.push(json!({"role": "user", "content": results}));
        }
        messages
    }

    fn body(messages: &[Value]) -> Value {
        json!({
            "model": "claude-replay", "max_tokens": 16000, "system": "Operate the computer.",
            "messages": messages,
            "tools": [{"type": "computer_toolset_20260801"}, {"name": "task_done", "input_schema": {"type": "object"}}],
        })
    }

    #[test]
    fn a_request_marks_its_system_prompt_and_the_ends_of_its_last_two_user_turns() {
        // The first request: the system prompt, and the conversation's end (the screenshot).
        let (sent, at) = marked(&body(&conversation(0)));
        assert_eq!(at, ["/messages/0/content/1", "/system/0"]);
        assert_eq!(
            sent["system"],
            json!([{"type": "text", "text": "Operate the computer.", "cache_control": {"type": "ephemeral"}}])
        );
        // The second: its end, and the first's, which is the entry the first wrote.
        let (_, at) = marked(&body(&conversation(1)));
        assert_eq!(
            at,
            [
                "/messages/0/content/1",
                "/messages/2/content/1",
                "/system/0"
            ]
        );
        // A later one: the same two ends, the person's words when they end the turn; no marker
        // stays on an older turn, on the model's answers or on the tools.
        let (_, at) = marked(&body(&conversation(3)));
        assert_eq!(
            at,
            [
                "/messages/4/content/1",
                "/messages/6/content/2",
                "/system/0"
            ]
        );
    }

    #[test]
    fn a_run_however_long_carries_three_markers_and_keeps_none() {
        let mut before: Option<Value> = None;
        for turns in 0..60 {
            let messages = conversation(turns);
            let asked = body(&messages);
            let (sent, at) = marked(&asked);
            assert_eq!(at.len(), MARKERS.min(turns + 2), "{turns} turns: {at:?}");
            assert!(at.len() <= 4);
            // Marking changes nothing else: set aside, the request is the loop's, its system
            // prompt a text block.
            let mut plain = asked.clone();
            plain["system"] = json!([{"type": "text", "text": "Operate the computer."}]);
            assert_eq!(unmarked(&sent), plain);
            // Each request begins with the whole request before it, its markers set aside: what
            // a cache hit needs.
            let bare = unmarked(&sent);
            if let Some(before) = &before {
                let (was, now) = (
                    before["messages"].as_array().unwrap(),
                    bare["messages"].as_array().unwrap(),
                );
                assert_eq!(was[..], now[..was.len()]);
                assert_eq!(before["system"], bare["system"]);
                assert_eq!(before["tools"], bare["tools"]);
            }
            before = Some(bare);
        }
        // That the runner keeps and saves none is not this test's to show: `Wire::ask` takes the
        // request by value and marks that, and `checks/app/runs.sh cache` reads what the store
        // kept of a run whose requests carried them.
    }

    #[test]
    fn a_block_that_takes_no_marker_is_passed_over() {
        // Empty words (the API refuses a marker there): the block before them carries it. A
        // message with no block that takes one carries none, and still counts as its turn's end.
        let messages = vec![
            json!({"role": "user", "content": [{"type": "text", "text": "The task"}, {"type": "text", "text": "  "}]}),
            json!({"role": "assistant", "content": [{"type": "text", "text": "Which one?"}]}),
            json!({"role": "user", "content": []}),
            json!({"role": "assistant", "content": [{"type": "text", "text": "Which?"}]}),
            json!({"role": "user", "content": [{"type": "text", "text": "This one."}]}),
        ];
        let (_, at) = marked(&body(&messages));
        assert_eq!(at, ["/messages/4/content/0", "/system/0"]);
        let (_, at) = marked(&body(&messages[..1]));
        assert_eq!(at, ["/messages/0/content/0", "/system/0"]);
        // A body with no system prompt, or with none of the loop's shape, is left as it is.
        let mut odd = json!({"system": "", "messages": "none"});
        mark(&mut odd);
        assert_eq!(odd, json!({"system": "", "messages": "none"}));
    }
}
