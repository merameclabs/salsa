//! Gemini through the Interactions API: a wire for the runner's loop
//! ([`super::anthropic`]), as [`super::openai`] is. Each request is translated into the
//! Interactions API's and each answer back, so that what a run is (a held action, `ask_person`, a
//! wait, a chat, several targets, a restart) is the loop's, written once. The Python
//! adapter (`sdk/python/src/salsa_sdk/adapters/gemini.py`) is the reference for the computer's
//! mapping.
//!
//! - **Stateless:** every request sends the whole conversation as steps, with `store: false`, as
//!   OpenAI's does: nothing waits at Google for a run that sleeps for days, and a restart sends the
//!   kept conversation again. Passed over: `previous_interaction_id` (the server keeps the
//!   history), which a stored interaction's 7 days would cut.
//! - **An answer** keeps its steps as they came, in a block of the wire's own (`{"type":
//!   "vendor", "items"}`) first in the content, and the next request sends them back as they are:
//!   the model's thoughts (with their signatures), its calls and its words. The loop reads the
//!   rest: a `model_output`'s text as text blocks, a `function_call` of the desktop environment's
//!   17 functions as a toolset call (member `gemini:NAME`, its id the step's), which [`translate`]
//!   makes Salsa's actions in its 0–999 grid (`space: norm1000`), and any other `function_call` as
//!   a `tool_use` of that name. `requires_action` and `completed` end a turn as its calls say;
//!   `incomplete` is the token limit.
//! - **Safety:** a call whose `safety_decision` is `require_confirmation` carries a check
//!   (`safety_checks`), which the loop sends as the act's `model_safety`: Salsa holds the act for
//!   a person's confirmation, and the call's result says `"safety_acknowledgement": true` only when
//!   it ran. Any other decision but `allowed` is not run.
//! - **The results:** each call's is a `function_result`: a computer call's a JSON text (`{}`, the
//!   acknowledgement, what Salsa noted, or `{"error"}`) and the screen when the loop gave it one; a
//!   function's its text and images. The person's words are a `user_input` step after them.
//! - **Old screenshots** are left out, as OpenAI's are: in batches ([`super::screens`]), so that
//!   a request begins with the one before it. The newest
//!   [`KEEP_SCREENS`](super::screens::KEEP_SCREENS) are always sent, an older one that has left
//!   as words.
//! - **The prompt cache** is Gemini's own, and implicit: the
//!   Interactions API reads back the longest beginning of a request that an earlier one had, with
//!   `store: false` too, and there is nothing to send for it (an explicit cache, made and named
//!   ahead, isn't the Interactions API's). What a run does for it: its requests only grow (the
//!   batches above; the model's steps sent back as they came, signatures and all), and its tools,
//!   `system_instruction` and `generation_config` are the same at every request.

use serde_json::{Map, Value, json};

use super::anthropic::{After, Call, IMAGE_LEFT_OUT, TOOLSET, scrolls, seconds};
use super::keys::{chord, salsa_key, split_chord};
use super::openai::{SCREEN_LEFT_OUT, notches, scroll_note};
use super::screens::{self, Screens};

/// The Interactions API's path, after the base URL (Google's
/// `https://generativelanguage.googleapis.com`).
pub(crate) const PATH: &str = "/v1beta/interactions";
/// The prefix of a computer function's member in the loop's conversation.
pub(crate) const MEMBER: &str = "gemini:";
/// The space of the desktop environment's coordinates: 0–999 on each axis.
pub(crate) const SPACE: &str = "norm1000";
/// That grid's size.
pub(crate) const GRID: (u32, u32) = (1000, 1000);
/// What a call the model's safety system blocked hears.
pub(crate) const BLOCKED: &str = "Not run: blocked by the model's safety system.";
/// The longest id and message of a safety check (the act's `model_safety`).
const MAX_CHECK: (usize, usize) = (128, 1000);

/// The desktop environment's functions (the SDK's `FUNCTIONS`): a call of one is the computer's.
pub(crate) const FUNCTIONS: [&str; 17] = [
    "click",
    "double_click",
    "triple_click",
    "middle_click",
    "right_click",
    "mouse_down",
    "mouse_up",
    "move",
    "type",
    "drag_and_drop",
    "wait",
    "press_key",
    "key_down",
    "key_up",
    "hotkey",
    "take_screenshot",
    "scroll",
];

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or_default()
}

fn blocks(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

/// An image part: its media type is the image's own, PNG or JPEG.
fn image(b64: &str) -> Value {
    json!({"type": "image", "data": b64, "mime_type": super::media_type(b64)})
}

/// A block of a Messages content list as the Interactions API's content: `text`, or `image` (an
/// older one that has left, as words).
fn part(block: &Value, screens: &mut Screens) -> Option<Value> {
    match str_of(block, "type") {
        "text" => Some(json!({"type": "text", "text": str_of(block, "text")})),
        "image" => Some(
            match (
                screens.keep(),
                block.pointer("/source/data").and_then(Value::as_str),
            ) {
                (true, Some(png)) => image(png),
                _ => json!({"type": "text", "text": SCREEN_LEFT_OUT}),
            },
        ),
        _ => None,
    }
}

/// The parts of `content` (a Messages content list) as the Interactions API's content: `text`
/// and `image`.
fn parts(content: &Value, screens: &mut Screens) -> Vec<Value> {
    if let Value::String(s) = content {
        return vec![json!({"type": "text", "text": s})];
    }
    blocks(content).filter_map(|b| part(b, screens)).collect()
}

/// A computer call's result (a toolset `tool_result`'s content) as a function result's: a JSON
/// text, then its screen.
fn computer_result(
    content: &Value,
    error: bool,
    confirmed: bool,
    screens: &mut Screens,
) -> Vec<Value> {
    let mut said = Map::new();
    let mut notes = Vec::new();
    let mut screen = Vec::new();
    for item in blocks(content) {
        match str_of(item, "type") {
            "text" => {
                let text = str_of(item, "text");
                if text != "OK" && text != IMAGE_LEFT_OUT {
                    notes.push(text.to_owned());
                }
            }
            "image" => screen.extend(part(item, screens)),
            _ => {}
        }
    }
    if error {
        said.insert("error".into(), notes.join("\n").into());
    } else {
        if confirmed {
            said.insert("safety_acknowledgement".into(), true.into());
        }
        if !notes.is_empty() {
            said.insert("note".into(), notes.join("\n").into());
        }
    }
    let mut out = vec![json!({"type": "text", "text": Value::Object(said).to_string()})];
    out.extend(screen);
    out
}

/// The Messages API request `body` (the loop's) as an Interactions API request, its old
/// screenshots left out in batches ([`screens::batched`]). The model's steps of each answer are
/// sent back as they came.
pub(crate) fn request(body: &Value) -> Result<Value, String> {
    screens::batched(|screens| request_with(body, screens))
}

/// The Messages API request `body` as an Interactions API request with every screenshot it holds
/// ([`screens::every`]): a request sent once, as a skill's draft is.
pub(crate) fn request_every_screen(body: &Value) -> Result<Value, String> {
    screens::every(|screens| request_with(body, screens))
}

/// [`request`], with the screenshots `screens` keeps. Nothing else of it depends on `screens`:
/// which images it asks for, and in which order, is the conversation's alone.
fn request_with(body: &Value, screens: &mut Screens) -> Result<Value, String> {
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .ok_or("the request has no messages")?;
    let mut input: Vec<Value> = Vec::new();
    // Each call's function name, and whether it carried a check, from the answers so far.
    let mut names: Map<String, Value> = Map::new();
    let mut checked: Vec<String> = Vec::new();
    for m in messages {
        let content = m.get("content").unwrap_or(&Value::Null);
        if str_of(m, "role") == "assistant" {
            let mut kept = false;
            for b in blocks(content) {
                match str_of(b, "type") {
                    "vendor" => {
                        kept = true;
                        input.extend(blocks(b.get("items").unwrap_or(&Value::Null)).cloned());
                    }
                    "tool_use" => {
                        let id = str_of(b, "id").to_owned();
                        let name = str_of(b, "name").trim_start_matches(MEMBER);
                        names.insert(id.clone(), name.into());
                        if b.get("safety_checks")
                            .and_then(Value::as_array)
                            .is_some_and(|c| !c.is_empty())
                        {
                            checked.push(id);
                        }
                    }
                    _ => {}
                }
            }
            if !kept {
                // An answer that isn't the wire's (none is, today): its words and its function
                // calls, as the model would have given them.
                for b in blocks(content) {
                    match str_of(b, "type") {
                        "text" => input.push(json!({"type": "model_output",
                            "content": [{"type": "text", "text": str_of(b, "text")}]})),
                        "tool_use" if b.get("toolset_name").is_none() => input.push(json!({
                            "type": "function_call", "id": str_of(b, "id"), "name": str_of(b, "name"),
                            "arguments": b.get("input").cloned().unwrap_or(json!({})),
                        })),
                        _ => {}
                    }
                }
            }
            continue;
        }
        // A user message: its results first, in order, then what it says.
        let mut said: Vec<&Value> = Vec::new();
        for b in blocks(content) {
            match str_of(b, "type") {
                "tool_result" => {
                    let id = str_of(b, "tool_use_id");
                    let error = b.get("is_error") == Some(&json!(true));
                    let inner = b.get("content").unwrap_or(&Value::Null);
                    let result = if str_of(b, "toolset_name") == "computer" {
                        let confirmed = checked.iter().any(|c| c == id);
                        Value::Array(computer_result(inner, error, confirmed, screens))
                    } else {
                        let got = parts(inner, screens);
                        if got.iter().all(|p| str_of(p, "type") == "text") {
                            let text: Vec<&str> = got.iter().map(|p| str_of(p, "text")).collect();
                            Value::String(text.join("\n"))
                        } else {
                            Value::Array(got)
                        }
                    };
                    let mut step =
                        json!({"type": "function_result", "call_id": id, "result": result});
                    if let Some(name) = names.get(id) {
                        step["name"] = name.clone();
                    }
                    if error {
                        step["is_error"] = true.into();
                    }
                    input.push(step);
                }
                "text" | "image" => said.push(b),
                _ => {}
            }
        }
        let content: Vec<Value> = said.into_iter().filter_map(|b| part(b, screens)).collect();
        if !content.is_empty() {
            input.push(json!({"type": "user_input", "content": content}));
        }
    }
    let tools: Vec<Value> = blocks(body.get("tools").unwrap_or(&Value::Null))
        .map(|t| {
            if str_of(t, "type") == TOOLSET {
                json!({"type": "computer_use", "environment": "desktop"})
            } else {
                json!({
                    "type": "function",
                    "name": str_of(t, "name"),
                    "description": str_of(t, "description"),
                    "parameters": t.get("input_schema").cloned().unwrap_or(json!({"type": "object"})),
                })
            }
        })
        .collect();
    let mut out = json!({
        "model": body.get("model").cloned().unwrap_or(Value::Null),
        "system_instruction": body.get("system").cloned().unwrap_or(Value::Null),
        "input": input,
        "tools": tools,
        "store": false,
    });
    if let Some(n) = body.get("max_tokens") {
        out["generation_config"] = json!({"max_output_tokens": n});
    }
    Ok(out)
}

/// The first `n` characters of `text`.
fn cut(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

/// A function call's `safety_decision`, if it asks for a person's confirmation: its check, as an
/// act's `model_safety` item.
fn check_of(id: &str, arguments: &Value) -> Option<Value> {
    let decision = arguments.get("safety_decision")?;
    if str_of(decision, "decision") != "require_confirmation" {
        return None;
    }
    let message = match str_of(decision, "explanation") {
        "" => "require_confirmation",
        e => e,
    };
    Some(
        json!({"id": cut(id, MAX_CHECK.0), "code": "require_confirmation",
        "message": cut(message, MAX_CHECK.1)}),
    )
}

/// An Interactions API answer as the Messages API's: `{content, stop_reason, usage}`, its steps
/// kept first in the content. Or why the run ends.
pub(crate) fn answer(answer: &Value) -> Result<Value, String> {
    // The steps of the model's: an interaction may list the input's too.
    let steps: Vec<Value> = blocks(answer.get("steps").unwrap_or(&Value::Null))
        .filter(|s| !matches!(str_of(s, "type"), "user_input" | "function_result"))
        .cloned()
        .collect();
    let mut content = vec![json!({"type": "vendor", "items": steps})];
    let mut failure: Option<String> = None;
    for step in &steps {
        match str_of(step, "type") {
            "model_output" => {
                for part in blocks(step.get("content").unwrap_or(&Value::Null)) {
                    if str_of(part, "type") == "text" {
                        content.push(json!({"type": "text", "text": str_of(part, "text")}));
                    }
                }
                if let Some(message) = step.pointer("/error/message").and_then(Value::as_str) {
                    failure = Some(message.to_owned());
                }
            }
            "function_call" => {
                let id = str_of(step, "id");
                let name = str_of(step, "name");
                let input = step
                    .get("arguments")
                    .filter(|a| a.is_object())
                    .cloned()
                    .unwrap_or(json!({}));
                if FUNCTIONS.contains(&name) {
                    let mut block = json!({"type": "tool_use", "id": id, "name": format!("{MEMBER}{name}"),
                        "toolset_name": "computer", "input": input});
                    if let Some(check) = check_of(id, &input) {
                        block["safety_checks"] = json!([check]);
                    }
                    content.push(block);
                } else {
                    content
                        .push(json!({"type": "tool_use", "id": id, "name": name, "input": input}));
                }
            }
            _ => {}
        }
    }
    let calls = content.iter().any(|b| str_of(b, "type") == "tool_use");
    let reason = match str_of(answer, "status") {
        "failed" => {
            let why = answer
                .pointer("/errors/0/message")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or(failure)
                .unwrap_or_else(|| "no message".into());
            return Err(format!("the provider's answer failed: {why}"));
        }
        "incomplete" => "max_tokens",
        "completed" | "requires_action" | "" if calls => "tool_use",
        "completed" | "requires_action" | "" => "end_turn",
        other => other,
    };
    let tokens = |k: &str| {
        answer
            .pointer(&format!("/usage/{k}"))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    Ok(json!({
        "content": content,
        "stop_reason": reason,
        "usage": {
            "input_tokens": tokens("total_input_tokens"),
            "output_tokens": tokens("total_output_tokens") + tokens("total_thought_tokens"),
        },
    }))
}

/// A point of the 0–999 grid: `x` and `y`, or the names given.
fn grid(i: &Map<String, Value>, x: &str, y: &str) -> Result<(i64, i64), String> {
    let one = |k: &str| {
        i.get(k)
            .and_then(Value::as_f64)
            .filter(|v| (0.0..=999.0).contains(v))
            .map(|v| v.round() as i64)
            .ok_or_else(|| format!("{k} must be 0 to 999"))
    };
    Ok((one(x)?, one(y)?))
}

fn key_names(v: Option<&Value>) -> Result<Vec<String>, String> {
    match v.and_then(Value::as_str).filter(|k| !k.is_empty()) {
        Some(k) => Ok(split_chord(k)),
        None => Err("key must name a key, such as enter or control+c".into()),
    }
}

/// Fills `call.actions` (in [`SPACE`]) and `call.after` from a Gemini function (`member` without
/// its prefix), or says why it can't.
pub(crate) fn translate(member: &str, call: &mut Call) -> Result<(), String> {
    let i = &call.input;
    // A decision that isn't one of these two (a malformed one too) isn't run: it fails closed.
    let decision = i
        .get("safety_decision")
        .filter(|d| !d.is_null())
        .map(|d| d.get("decision").and_then(Value::as_str));
    if !matches!(
        decision,
        None | Some(Some("allowed" | "require_confirmation"))
    ) {
        return Err(BLOCKED.into());
    }
    let clicks = match member {
        "click" => Some(("left", 1)),
        "double_click" => Some(("left", 2)),
        "triple_click" => Some(("left", 3)),
        "middle_click" => Some(("middle", 1)),
        "right_click" => Some(("right", 1)),
        _ => None,
    };
    if let Some((button, count)) = clicks {
        let (x, y) = grid(i, "x", "y")?;
        let mut click = json!({"type": "click", "x": x, "y": y, "button": button});
        if count > 1 {
            click["count"] = count.into();
        }
        call.actions = vec![click];
        return Ok(());
    }
    match member {
        "mouse_down" | "mouse_up" => {
            let (x, y) = grid(i, "x", "y")?;
            let kind = if member == "mouse_down" { "down" } else { "up" };
            call.actions = vec![
                json!({"type": "move", "x": x, "y": y}),
                json!({"type": kind, "button": "left"}),
            ];
        }
        "move" => {
            let (x, y) = grid(i, "x", "y")?;
            call.actions = vec![json!({"type": "move", "x": x, "y": y})];
        }
        "type" => {
            let text = i
                .get("text")
                .and_then(Value::as_str)
                .ok_or("text must be the text to type")?;
            call.actions = if text.is_empty() {
                Vec::new()
            } else {
                vec![json!({"type": "type", "text": text})]
            };
            if i.get("press_enter") == Some(&json!(true)) {
                call.actions.push(json!({"type": "key", "keys": "return"}));
            }
        }
        "drag_and_drop" => {
            let (sx, sy) = grid(i, "start_x", "start_y")?;
            let (ex, ey) = grid(i, "end_x", "end_y")?;
            call.actions =
                vec![json!({"type": "drag", "path": [{"x": sx, "y": sy}, {"x": ex, "y": ey}]})];
        }
        "wait" => {
            let s = seconds(i.get("seconds"), "seconds", 1.0)?;
            call.actions = vec![json!({"type": "wait", "ms": (s * 1000.0).round() as u64})];
        }
        "press_key" => {
            call.actions = vec![json!({"type": "key", "keys": chord(&key_names(i.get("key"))?)})];
        }
        "key_down" | "key_up" => {
            call.actions = key_names(i.get("key"))?
                .iter()
                .map(|k| json!({"type": member, "key": salsa_key(k)}))
                .collect();
        }
        "hotkey" => {
            // Every member a key's name: one that isn't refuses the whole chord.
            let keys: Vec<String> = i
                .get("keys")
                .and_then(Value::as_array)
                .and_then(|k| k.iter().map(|v| v.as_str().map(str::to_owned)).collect())
                .filter(|k: &Vec<String>| !k.is_empty())
                .ok_or("keys must list the keys to press together, such as [\"control\", \"s\"]")?;
            call.actions = vec![json!({"type": "key", "keys": chord(&keys)})];
        }
        "take_screenshot" => call.after = After::Screenshot,
        "scroll" => {
            let (x, y) = grid(i, "x", "y")?;
            let (sx, sy) = match i.get("direction").and_then(Value::as_str) {
                Some("up") => (0, -1),
                Some("down") => (0, 1),
                Some("left") => (-1, 0),
                Some("right") => (1, 0),
                _ => return Err("direction must be up, down, left or right".into()),
            };
            let px = match i.get("magnitude_in_pixels") {
                None | Some(Value::Null) => 300.0,
                Some(v) => v.as_f64().ok_or("magnitude_in_pixels must be a number")?,
            };
            let n = notches(px).abs().max(1);
            call.actions = scrolls(Some((x, y)), sx * n, sy * n);
            call.note = scroll_note(px);
        }
        other => return Err(format!("Salsa's desktop has no function {other:?}")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::anthropic::{computer_calls, image_block};
    use crate::runner::screens::MAX_SCREENS;
    use crate::runner::screens::testing::{each_begins_with_the_one_before, shot_of};

    fn png(n: u8) -> String {
        format!("iVBORw0KGgo{n}")
    }

    /// The SDK transcript `gemini/safety.json`'s first answer, with a thought before its calls.
    fn computer_answer() -> Value {
        json!({"id": "int_1", "object": "interaction", "status": "requires_action", "steps": [
            {"type": "user_input", "content": [{"type": "text", "text": "Type salsa"}]},
            {"type": "thought", "signature": "c2lnbmVk"},
            {"type": "function_call", "id": "fc_1", "name": "click", "arguments": {
                "x": 500, "y": 500, "intent": "Focus the window in the middle.",
                "safety_decision": {"decision": "require_confirmation",
                    "explanation": "The model wants to type into a terminal."}}},
            {"type": "function_call", "id": "fc_2", "name": "type", "arguments": {
                "text": "salsa", "press_enter": true, "intent": "Type the word."}},
        ], "usage": {"total_input_tokens": 1500, "total_output_tokens": 50, "total_thought_tokens": 10}})
    }

    #[test]
    fn a_step_s_functions_are_the_toolset_s_calls_with_their_checks() {
        let read = answer(&computer_answer()).unwrap();
        assert_eq!(read["stop_reason"], "tool_use");
        assert_eq!(
            read["usage"],
            json!({"input_tokens": 1500, "output_tokens": 60})
        );
        let content = &read["content"];
        // The model's steps, kept as they came (not the input's), then a call for each function.
        assert_eq!(content[0]["type"], "vendor");
        assert_eq!(
            content[0]["items"].as_array().unwrap()[..],
            computer_answer()["steps"].as_array().unwrap()[1..]
        );
        let (mut calls, others) = computer_calls(content);
        assert!(others.is_empty());
        let ids: Vec<&str> = calls.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["fc_1", "fc_2"]);
        assert_eq!(
            calls[0].safety,
            [json!({"id": "fc_1", "code": "require_confirmation",
                "message": "The model wants to type into a terminal."})]
        );
        assert!(calls[1].safety.is_empty());
        for call in &mut calls {
            crate::runner::anthropic::translate(call, (1366, 768)).unwrap();
        }
        let actions: Vec<Value> = calls.iter().flat_map(|c| c.actions.clone()).collect();
        assert_eq!(
            actions,
            [
                json!({"type": "click", "x": 500, "y": 500, "button": "left"}),
                json!({"type": "type", "text": "salsa"}),
                json!({"type": "key", "keys": "return"}),
            ]
        );
        assert_eq!(
            crate::runner::openai::model_safety(&calls),
            Some(json!([calls[0].safety[0].clone()]))
        );
    }

    #[test]
    fn functions_words_and_ends_are_read_as_the_loop_reads_them() {
        let read = answer(&json!({"status": "requires_action", "steps": [
            {"type": "model_output", "content": [{"type": "text", "text": "I run it."}]},
            {"type": "function_call", "id": "fc_1", "name": "shell", "arguments": {"command": "ls"}},
        ]}))
        .unwrap();
        assert_eq!(read["stop_reason"], "tool_use");
        assert_eq!(
            read["content"][1],
            json!({"type": "text", "text": "I run it."})
        );
        assert_eq!(
            read["content"][2],
            json!({"type": "tool_use", "id": "fc_1", "name": "shell", "input": {"command": "ls"}})
        );
        // Words alone end the turn; the limit is said as the API's; a failure ends the run.
        let words = json!({"status": "completed", "steps": [{"type": "model_output", "content": [{"type": "text", "text": "Which file?"}]}]});
        assert_eq!(answer(&words).unwrap()["stop_reason"], "end_turn");
        let cut = json!({"status": "incomplete", "steps": []});
        assert_eq!(answer(&cut).unwrap()["stop_reason"], "max_tokens");
        let odd = json!({"status": "budget_exceeded", "steps": []});
        assert_eq!(answer(&odd).unwrap()["stop_reason"], "budget_exceeded");
        let failed = json!({"status": "failed", "errors": [{"code": "internal", "message": "It broke."}], "steps": []});
        assert_eq!(
            answer(&failed),
            Err("the provider's answer failed: It broke.".into())
        );
    }

    fn result(id: &str, toolset: bool, content: Value, error: bool) -> Value {
        let mut r = json!({"type": "tool_result", "tool_use_id": id, "content": content});
        if error {
            r["is_error"] = true.into();
        }
        if toolset {
            r["toolset_name"] = "computer".into();
        }
        r
    }

    fn text(t: &str) -> Value {
        json!({"type": "text", "text": t})
    }

    fn body(messages: Value) -> Value {
        json!({"model": "gemini-replay", "max_tokens": 8192, "system": "Be useful.", "messages": messages,
            "tools": [{"type": TOOLSET}, {"name": "task_done", "description": "End.",
                "input_schema": {"type": "object", "properties": {"summary": {"type": "string"}}}}],
            "context_management": {"edits": []}})
    }

    #[test]
    fn a_request_sends_the_model_s_steps_back_and_each_call_s_result() {
        let first = json!({"role": "user", "content": [text("Type salsa"), image_block(&png(1))]});
        let assistant = answer(&computer_answer()).unwrap();
        let assistant = json!({"role": "assistant", "content": assistant["content"]});
        let ran = json!({"role": "user", "content": [
            result("fc_1", true, json!([text("OK")]), false),
            result("fc_2", true, json!([text("OK"), image_block(&png(2))]), false),
            text("And then stop."),
        ]});
        let sent = request(&body(json!([first, assistant, ran]))).unwrap();
        assert_eq!(sent["model"], "gemini-replay");
        assert_eq!(sent["system_instruction"], "Be useful.");
        assert_eq!(
            sent["generation_config"],
            json!({"max_output_tokens": 8192})
        );
        assert_eq!(sent["store"], false);
        assert!(sent.get("context_management").is_none());
        assert!(sent.get("previous_interaction_id").is_none());
        assert_eq!(
            sent["tools"],
            json!([{"type": "computer_use", "environment": "desktop"}, {"type": "function",
                "name": "task_done", "description": "End.",
                "parameters": {"type": "object", "properties": {"summary": {"type": "string"}}}}])
        );
        let input = sent["input"].as_array().unwrap();
        assert_eq!(
            input[0],
            json!({"type": "user_input", "content": [{"type": "text", "text": "Type salsa"},
                {"type": "image", "data": png(1), "mime_type": "image/png"}]})
        );
        // The model's steps as they came: its thought and its calls.
        assert_eq!(
            input[1..4],
            computer_answer()["steps"].as_array().unwrap()[1..]
        );
        // The flagged call ran (a person confirmed the act): it says so.
        assert_eq!(
            input[4],
            json!({"type": "function_result", "call_id": "fc_1", "name": "click",
                "result": [{"type": "text", "text": "{\"safety_acknowledgement\":true}"}]})
        );
        assert_eq!(
            input[5],
            json!({"type": "function_result", "call_id": "fc_2", "name": "type",
                "result": [{"type": "text", "text": "{}"},
                    {"type": "image", "data": png(2), "mime_type": "image/png"}]})
        );
        assert_eq!(
            input[6],
            json!({"type": "user_input", "content": [{"type": "text", "text": "And then stop."}]})
        );
        assert_eq!(input.len(), 7);
    }

    #[test]
    fn a_jpeg_screenshot_is_sent_as_a_jpeg() {
        // An observation whose PNG was over max_bytes came as a JPEG: its parts say so, and a
        // PNG's still say PNG.
        let jpeg = "/9j/4AAQSkZJRgABAQ";
        let first = json!({"role": "user", "content": [text("Type salsa"), image_block(jpeg)]});
        let assistant = answer(&computer_answer()).unwrap();
        let assistant = json!({"role": "assistant", "content": assistant["content"]});
        let ran = json!({"role": "user", "content": [
            result("fc_1", true, json!([text("OK")]), false),
            result("fc_2", true, json!([text("OK"), image_block(&png(2))]), false),
        ]});
        let sent = request(&body(json!([first, assistant, ran]))).unwrap();
        let input = sent["input"].as_array().unwrap();
        assert_eq!(
            input[0]["content"][1],
            json!({"type": "image", "data": jpeg, "mime_type": "image/jpeg"})
        );
        assert_eq!(
            input[5]["result"][1],
            json!({"type": "image", "data": png(2), "mime_type": "image/png"})
        );
    }

    #[test]
    fn a_flagged_call_that_didn_t_run_is_never_acknowledged() {
        let first = json!({"role": "user", "content": [text("Type salsa"), image_block(&png(1))]});
        let assistant = answer(&computer_answer()).unwrap();
        let assistant = json!({"role": "assistant", "content": assistant["content"]});
        let declined = json!({"role": "user", "content": [
            result("fc_1", true, json!([text("Not run: the person declined this turn's actions.")]), true),
            result("fc_2", true, json!([text(crate::runner::anthropic::HALT), image_block(&png(2))]), true),
        ]});
        let sent = request(&body(json!([first, assistant, declined]))).unwrap();
        let input = sent["input"].as_array().unwrap();
        assert_eq!(
            input[4],
            json!({"type": "function_result", "call_id": "fc_1", "name": "click", "is_error": true,
                "result": [{"type": "text",
                    "text": "{\"error\":\"Not run: the person declined this turn's actions.\"}"}]})
        );
        assert_eq!(input[5]["is_error"], true);
        assert_eq!(input[5]["result"][1]["data"], png(2));
        assert!(
            !input[5]["result"][0]["text"]
                .as_str()
                .unwrap()
                .contains("acknowledg")
        );
    }

    #[test]
    fn functions_results_are_their_text_and_old_screens_are_left_out() {
        // Eleven screenshots, one more than a request sends: the first message's seven (its
        // first, and six more) and the first result's are the batch that left.
        let mut first = vec![text("Look"), image_block(&png(0))];
        first.extend((5..=10u8).map(|n| image_block(&png(n))));
        let mut messages = vec![json!({"role": "user", "content": first})];
        for n in 1..=4u8 {
            let id = format!("fc_{n}");
            let said = answer(&json!({"status": "requires_action", "steps": [
                {"type": "function_call", "id": id, "name": "ask_person", "arguments": {}}]}))
            .unwrap();
            messages.push(json!({"role": "assistant", "content": said["content"]}));
            messages.push(json!({"role": "user", "content": [
                result(&id, false, json!([text("They handed back."), image_block(&png(n))]), false)]}));
        }
        messages.push(json!({"role": "assistant", "content": answer(&json!({"status": "requires_action", "steps": [
            {"type": "function_call", "id": "fc_5", "name": "shell", "arguments": {"command": "ls"}}]})).unwrap()["content"]}));
        messages.push(json!({"role": "user", "content": [result("fc_5", false, json!([text("a\nb")]), true)]}));
        let sent = request(&body(Value::Array(messages.clone()))).unwrap();
        let input = sent["input"].as_array().unwrap();
        // The first screen and the second are older than the newest three.
        assert_eq!(
            input[0]["content"][1],
            json!({"type": "text", "text": SCREEN_LEFT_OUT})
        );
        assert_eq!(
            input[0]["content"].as_array().unwrap()[2..],
            vec![json!({"type": "text", "text": SCREEN_LEFT_OUT}); 6]
        );
        assert_eq!(
            input[2]["result"],
            format!("They handed back.\n{SCREEN_LEFT_OUT}")
        );
        for (at, n) in [(4, 2), (6, 3), (8, 4)] {
            assert_eq!(input[at]["type"], "function_result");
            assert_eq!(input[at]["name"], "ask_person");
            assert_eq!(
                input[at]["result"],
                json!([{"type": "text", "text": "They handed back."},
                    {"type": "image", "data": png(n), "mime_type": "image/png"}])
            );
        }
        assert_eq!(
            input[10],
            json!({"type": "function_result", "call_id": "fc_5", "name": "shell", "result": "a\nb", "is_error": true})
        );
        assert_eq!(input.len(), 11);
        // With one screenshot fewer no batch has left: all ten are sent, the oldest too.
        messages[0]["content"].as_array_mut().unwrap().pop();
        let sent = request(&body(Value::Array(messages))).unwrap();
        let input = sent["input"].as_array().unwrap();
        assert_eq!(shots(&sent).len(), MAX_SCREENS);
        assert_eq!(
            input[0]["content"][1],
            json!({"type": "image", "data": png(0), "mime_type": "image/png"})
        );
        assert_eq!(
            input[2]["result"][1],
            json!({"type": "image", "data": png(1), "mime_type": "image/png"})
        );
    }

    /// The screenshots a request sends, in its order: every image of it.
    fn shots(sent: &Value) -> Vec<String> {
        fn walk(v: &Value, out: &mut Vec<String>) {
            match v {
                Value::Object(map) if map.get("type") == Some(&json!("image")) => {
                    out.push(str_of(v, "data").to_owned());
                }
                Value::Array(items) => items.iter().for_each(|v| walk(v, out)),
                Value::Object(map) => map.values().for_each(|v| walk(v, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        walk(sent, &mut out);
        out
    }

    /// The model's turn `n` on a desktop: a thought and two of the environment's functions.
    fn computer_turn(n: usize) -> Value {
        json!([
            {"type": "thought", "signature": format!("c2lnbmVk{n}")},
            {"type": "function_call", "id": format!("fc_{n}_0"), "name": "click",
             "arguments": {"x": n, "y": 500, "intent": "Focus the window."}},
            {"type": "function_call", "id": format!("fc_{n}_1"), "name": "type",
             "arguments": {"text": "salsa", "intent": "Type the word."}},
        ])
    }

    /// A desktop run as the loop keeps it, `turns` of the model's turns long, of every kind of
    /// turn: the conversation, and for each of its requests (the first, then one after each
    /// turn) how many messages it has and the screenshots it holds, the oldest first.
    fn long_run(turns: usize) -> (Vec<Value>, Vec<(usize, Vec<String>)>) {
        let mut messages = vec![
            json!({"role": "user", "content": [text("Type salsa"), image_block(&shot_of(0))]}),
        ];
        let mut held = vec![shot_of(0)];
        let mut requests = vec![(1, held.clone())];
        for n in 1..=turns {
            let (steps, mut results) = match n % 7 {
                // It asks for a person: a function's result, with the screen at the hand-back.
                3 => {
                    held.push(shot_of(n));
                    let id = format!("fc_{n}_0");
                    (
                        json!([{"type": "function_call", "id": id, "name": "ask_person", "arguments": {}}]),
                        vec![result(
                            &id,
                            false,
                            json!([text("They handed back."), image_block(&shot_of(n))]),
                            false,
                        )],
                    )
                }
                // The person declined: no screen with its results.
                5 => (
                    computer_turn(n),
                    vec![
                        result(
                            &format!("fc_{n}_0"),
                            true,
                            json!([text("Not run: the person declined this turn's actions.")]),
                            true,
                        ),
                        result(
                            &format!("fc_{n}_1"),
                            true,
                            json!([text(crate::runner::anthropic::HALT)]),
                            true,
                        ),
                    ],
                ),
                // Words alone, and the person's reply.
                6 => (
                    json!([{"type": "model_output",
                        "content": [{"type": "text", "text": format!("Which one, {n}?")}]}]),
                    vec![text("That one.")],
                ),
                // Its functions ran: the screen after them.
                _ => {
                    held.push(shot_of(n));
                    (
                        computer_turn(n),
                        vec![
                            result(&format!("fc_{n}_0"), true, json!([text("OK")]), false),
                            result(
                                &format!("fc_{n}_1"),
                                true,
                                json!([text("OK"), image_block(&shot_of(n))]),
                                false,
                            ),
                        ],
                    )
                }
            };
            // The person's words, beside a turn's results.
            if n % 4 == 0 {
                results.push(text(&format!("And then {n}.")));
            }
            let said = answer(
                &json!({"id": format!("int_{n}"), "status": "requires_action", "steps": steps}),
            )
            .unwrap();
            messages.push(json!({"role": "assistant", "content": said["content"]}));
            messages.push(json!({"role": "user", "content": results}));
            requests.push((messages.len(), held.clone()));
        }
        (messages, requests)
    }

    /// What names a step of the input, and places it: its type, its ids and its function.
    fn named(step: &Value) -> [&str; 4] {
        ["type", "id", "call_id", "name"].map(|k| str_of(step, k))
    }

    #[test]
    fn each_request_begins_with_the_one_before_until_a_batch_of_old_screenshots_leaves() {
        // Sixty turns of every kind, each request translated.
        let (messages, requests) = long_run(60);
        let steps = each_begins_with_the_one_before(
            requests.into_iter().map(|(len, held)| {
                let sent = request(&body(Value::Array(messages[..len].to_vec()))).unwrap();
                (sent, held)
            }),
            shots,
            named,
        );
        assert!(steps.len() >= 4, "{steps:?}");
    }

    #[test]
    fn a_kept_conversation_is_sent_again_after_a_restart() {
        let first = json!({"role": "user", "content": [text("Type salsa"), image_block(&png(1))]});
        let assistant = answer(&computer_answer()).unwrap();
        let assistant = json!({"role": "assistant", "content": assistant["content"]});
        let ran = json!({"role": "user", "content": [
            result("fc_1", true, json!([text("OK")]), false),
            result("fc_2", true, json!([text("OK"), image_block(&png(2))]), false),
        ]});
        let again = answer(&json!({"status": "requires_action", "steps": [
            {"type": "function_call", "id": "fc_3", "name": "click", "arguments": {"x": 1, "y": 1}}]}))
        .unwrap();
        let kept = crate::runner::anthropic::saved(&[
            first,
            assistant,
            ran,
            json!({"role": "assistant", "content": again["content"]}),
        ]);
        let mut messages = kept["messages"].as_array().cloned().unwrap();
        let cut = crate::runner::anthropic::INTERRUPTED;
        messages.push(json!({"role": "user", "content": [
            result("fc_3", true, json!([text(cut), image_block(&png(3))]), true)]}));
        let sent = request(&body(Value::Array(messages))).unwrap();
        let input = sent["input"].as_array().unwrap();
        // The kept screens are gone, said in words; the thought's signature is sent again.
        assert_eq!(
            input[0]["content"][1],
            json!({"type": "text", "text": IMAGE_LEFT_OUT})
        );
        assert_eq!(
            input[1],
            json!({"type": "thought", "signature": "c2lnbmVk"})
        );
        assert_eq!(
            input[4]["result"],
            json!([{"type": "text", "text": "{\"safety_acknowledgement\":true}"}])
        );
        assert_eq!(input[5]["result"], json!([{"type": "text", "text": "{}"}]));
        assert_eq!(input[6]["type"], "function_call");
        assert_eq!(
            input[7]["result"],
            json!([{"type": "text", "text": json!({"error": cut}).to_string()},
                {"type": "image", "data": png(3), "mime_type": "image/png"}])
        );
    }

    fn one(member: &str, input: Value) -> Result<Call, String> {
        let mut call = Call {
            id: "fc_1".into(),
            member: format!("{MEMBER}{member}"),
            input: input.as_object().cloned().unwrap_or_default(),
            toolset: true,
            actions: Vec::new(),
            after: After::Ok,
            note: None,
            safety: Vec::new(),
        };
        crate::runner::anthropic::translate(&mut call, (1366, 768)).map(|()| call)
    }

    #[test]
    fn gemini_s_functions_become_salsa_s() {
        let acts = |m: &str, i: Value| one(m, i).unwrap().actions;
        assert_eq!(
            acts("right_click", json!({"x": 10, "y": 999})),
            [json!({"type": "click", "x": 10, "y": 999, "button": "right"})]
        );
        assert_eq!(
            acts("triple_click", json!({"x": 1, "y": 2})),
            [json!({"type": "click", "x": 1, "y": 2, "button": "left", "count": 3})]
        );
        assert_eq!(
            acts("mouse_down", json!({"x": 3, "y": 4})),
            [
                json!({"type": "move", "x": 3, "y": 4}),
                json!({"type": "down", "button": "left"})
            ]
        );
        assert_eq!(
            acts("type", json!({"text": "hi"})),
            [json!({"type": "type", "text": "hi"})]
        );
        assert_eq!(
            acts(
                "drag_and_drop",
                json!({"start_x": 1, "start_y": 2, "end_x": 9, "end_y": 8})
            ),
            [json!({"type": "drag", "path": [{"x": 1, "y": 2}, {"x": 9, "y": 8}]})]
        );
        assert_eq!(
            acts("wait", json!({})),
            [json!({"type": "wait", "ms": 1000})]
        );
        assert_eq!(
            acts("wait", json!({"seconds": 2.5})),
            [json!({"type": "wait", "ms": 2500})]
        );
        assert_eq!(
            acts("press_key", json!({"key": "control+a"})),
            [json!({"type": "key", "keys": "control+a"})]
        );
        assert_eq!(
            acts("key_up", json!({"key": "Shift_L"})),
            [json!({"type": "key_up", "key": "shift"})]
        );
        assert_eq!(
            acts("hotkey", json!({"keys": ["ctrl", "ArrowUp"]})),
            [json!({"type": "key", "keys": "ctrl+up"})]
        );
        assert_eq!(
            acts("scroll", json!({"x": 5, "y": 6, "direction": "up"})),
            [json!({"type": "scroll", "x": 5, "y": 6, "dx": 0, "dy": -3})]
        );
        assert_eq!(
            acts(
                "scroll",
                json!({"x": 5, "y": 6, "direction": "right", "magnitude_in_pixels": 20})
            ),
            [json!({"type": "scroll", "x": 5, "y": 6, "dx": 1, "dy": 0})]
        );
        let far = json!({"x": 5, "y": 6, "direction": "down", "magnitude_in_pixels": 30_000});
        let note = one("scroll", far).unwrap().note.unwrap();
        assert!(note.starts_with("OK, but cut short"), "{note}");
        assert_eq!(
            one("take_screenshot", json!({})).unwrap().after,
            After::Screenshot
        );
        // A confirmation asked for runs once confirmed; what Salsa can't do says why.
        let asked =
            json!({"x": 1, "y": 1, "safety_decision": {"decision": "require_confirmation"}});
        assert!(one("click", asked).is_ok());
        for decision in [json!(null), json!({"decision": "allowed"})] {
            assert!(
                one(
                    "click",
                    json!({"x": 1, "y": 1, "safety_decision": decision})
                )
                .is_ok()
            );
        }
        for (m, i, why) in [
            ("click", json!({"x": 1000, "y": 1}), "x must be 0 to 999"),
            ("click", json!({"x": 1}), "y must be 0 to 999"),
            (
                "click",
                json!({"x": 1, "y": 1, "safety_decision": {"decision": "block"}}),
                BLOCKED,
            ),
            ("press_key", json!({}), "key must name a key"),
            ("hotkey", json!({"keys": []}), "keys must list"),
            ("hotkey", json!({"keys": ["control", 1]}), "keys must list"),
            ("hotkey", json!({"keys": "control+s"}), "keys must list"),
            // A malformed decision fails closed: it isn't run, as a decision unknown isn't.
            (
                "click",
                json!({"x": 1, "y": 1, "safety_decision": "block"}),
                BLOCKED,
            ),
            (
                "click",
                json!({"x": 1, "y": 1, "safety_decision": {"decision": 1}}),
                BLOCKED,
            ),
            (
                "click",
                json!({"x": 1, "y": 1, "safety_decision": {}}),
                BLOCKED,
            ),
            ("scroll", json!({"x": 1, "y": 1}), "direction must be"),
            ("wait", json!({"seconds": 301}), "seconds is over 300 s"),
            (
                "navigate",
                json!({"url": "https://example.com"}),
                "Salsa's desktop has no function \"navigate\"",
            ),
        ] {
            let err = one(m, i).unwrap_err();
            assert!(err.starts_with(why), "{m}: {err}");
        }
    }
}
