//! OpenAI through the Responses API: a wire for the runner's loop
//! ([`super::anthropic`]), whose conversation is in the Messages API's shape. Each request is
//! translated into the Responses API's, and each answer back, so that what a run is (a held
//! action, `ask_person`, a wait, a chat, several targets, a restart) is the loop's, written once.
//! The Python adapter (`sdk/python/src/salsa_sdk/adapters/openai.py`) is the reference for
//! the computer's mapping.
//!
//! - **An answer** keeps its `output` items as they came, in a block of the wire's own
//!   (`{"type": "vendor", "items"}`) first in the content, and the next request sends them back
//!   as they are: the model's reasoning (with `store: false`, its encrypted content), its calls and
//!   its words. The loop reads the rest: a `message`'s text as text blocks, a `function_call` as
//!   a `tool_use` of that name, and a `computer_call`'s actions as one toolset call each (members
//!   `openai:TYPE`, ids `CALL#K`), which [`translate`] makes Salsa's actions. The status is the
//!   stop reason: `completed` (`tool_use` or `end_turn`), `incomplete` for `max_output_tokens`
//!   (`max_tokens`) or `content_filter` (a refusal), a refusal's words (a refusal).
//! - **A `computer_call`'s safety checks** go on its first action's call (`safety_checks`), which
//!   the loop sends as the act's `model_safety`: Salsa holds the act for a person's confirmation.
//!   Its output acknowledges them only when every action of the call ran (a person confirmed it):
//!   OpenAI is never told a check was acknowledged for an action that didn't run.
//! - **The results:** a computer call's become one `computer_call_output`, its screenshot the
//!   newest image among them (else the screen before it; else [`BLANK_PNG`]), and what they said
//!   other than `OK` a user message after the turn's outputs. A function's become its
//!   `function_call_output`, its images beside its text. The person's words are a user message.
//! - **Old screenshots** are left out, since the API clears none: in batches ([`super::screens`]),
//!   so that a request begins with the one before it. The newest
//!   [`KEEP_SCREENS`](super::screens::KEEP_SCREENS) are always sent, an older one that has left
//!   as [`BLANK_PNG`] (a computer output must have one) or as words.
//! - **The prompt cache** is OpenAI's own, with nothing to turn
//!   on: it reads back the longest beginning of a request that an earlier one had. What a run
//!   does for it: its requests only grow (the batches above; the model's items sent back as they
//!   came, in their order); the system prompt is the first `developer` message of `input`, not
//!   `instructions`, which the models from GPT-6.2 on append after `input` and bill in full at
//!   every request; and a run names its cache ([`cache_key`], `prompt_cache_key`), which routes
//!   an earlier model's requests to the machine that holds it. `truncation: "auto"` drops the
//!   oldest items once a conversation is longer than the model's context: from there each request
//!   begins differently, and only the system prompt and the tools are read from the cache.

use serde_json::{Map, Value, json};

use super::anthropic::{
    After, Call, IMAGE_LEFT_OUT, MAX_CLICKS, SCROLL_CUT_PX_NOTE, TOOLSET, held, scrolls,
};
use super::keys::{chord, salsa_key};
use super::screens::{self, Screens};

/// The Responses API's path, after the base URL (OpenAI's `https://api.openai.com/v1`).
pub(crate) const PATH: &str = "/responses";
/// The prefix of a computer action's member in the loop's conversation.
pub(crate) const MEMBER: &str = "openai:";
/// A 1×1 PNG, for a computer output whose screenshot was left out.
pub(crate) const BLANK_PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
/// What an older screenshot says in its place.
pub(crate) const SCREEN_LEFT_OUT: &str =
    "(An older screenshot was here: Salsa sends the newest ones only.)";
/// The longest `prompt_cache_key` the API takes.
const MAX_CACHE_KEY: usize = 64;
/// The longest id, code and message of a safety check (the act's `model_safety`).
const MAX_CHECK: (usize, usize, usize) = (128, 64, 1000);
/// How long OpenAI's `wait` waits.
const WAIT_MS: u64 = 1000;

/// An image's data URL: its media type is the image's own, PNG or JPEG.
fn data_url(b64: &str) -> String {
    format!("data:{};base64,{b64}", super::media_type(b64))
}

/// The base64 PNG of a Messages image block, if `block` is one.
fn shot(block: &Value) -> Option<&str> {
    (str_of(block, "type") == "image")
        .then(|| block.pointer("/source/data").and_then(Value::as_str))
        .flatten()
}

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or_default()
}

fn blocks(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

/// A computer call's id from one of its actions' (`CALL#K`), and K.
fn split_id(id: &str) -> (&str, usize) {
    match id.rsplit_once('#') {
        Some((base, k)) => (base, k.parse().unwrap_or(0)),
        None => (id, 0),
    }
}

/// The name of a run's prompt cache (`prompt_cache_key`): its own, the same at every request and
/// after a restart. On the models before GPT-5.6 it routes the run's requests to the machine that
/// holds their beginning; on the later ones, which route by themselves, it keeps the run's cache
/// apart from any other's.
pub(crate) fn cache_key(run: &str) -> String {
    format!("salsa-{run}").chars().take(MAX_CACHE_KEY).collect()
}

/// A block of a Messages content list as an input part: `input_text`, or `input_image` (an older
/// one that has left, as words).
fn part(block: &Value, screens: &mut Screens) -> Option<Value> {
    match str_of(block, "type") {
        "text" => Some(json!({"type": "input_text", "text": str_of(block, "text")})),
        "image" => Some(match (screens.keep(), shot(block)) {
            (true, Some(png)) => json!({"type": "input_image", "image_url": data_url(png)}),
            _ => json!({"type": "input_text", "text": SCREEN_LEFT_OUT}),
        }),
        _ => None,
    }
}

/// The parts of `content` (a Messages content list) as input parts: `input_text` and
/// `input_image`.
fn parts(content: &Value, screens: &mut Screens) -> Vec<Value> {
    if let Value::String(s) = content {
        return vec![json!({"type": "input_text", "text": s})];
    }
    blocks(content).filter_map(|b| part(b, screens)).collect()
}

/// One computer call's results, gathered.
struct Group<'a> {
    call_id: String,
    /// The newest screenshot among them.
    png: Option<&'a str>,
    ran: bool,
    notes: Vec<String>,
}

/// The Messages API request `body` (the loop's) as a Responses API request, its old screenshots
/// left out in batches ([`screens::batched`]). The model's `output` items of each answer are sent
/// back as they came.
pub(crate) fn request(body: &Value) -> Result<Value, String> {
    screens::batched(|screens| request_with(body, screens))
}

/// The Messages API request `body` as an Responses API request with every screenshot it holds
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
    // The system prompt, first in `input`: there every model reads it first, and its cache holds
    // it (the module's words say why not `instructions`).
    if let Some(system) = body
        .get("system")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        input.push(json!({"role": "developer",
            "content": [{"type": "input_text", "text": system}]}));
    }
    // Each computer call's pending checks, and each action's type, from the answers so far.
    let mut checks: Map<String, Value> = Map::new();
    let mut members: Map<String, Value> = Map::new();
    // The screen the model saw last, sent or not: a computer output with no screenshot of its
    // own shows it.
    let mut last: Option<&str> = None;
    for m in messages {
        let content = m.get("content").unwrap_or(&Value::Null);
        if str_of(m, "role") == "assistant" {
            let mut kept = false;
            for b in blocks(content) {
                match str_of(b, "type") {
                    "vendor" => {
                        kept = true;
                        for item in blocks(b.get("items").unwrap_or(&Value::Null)) {
                            if str_of(item, "type") == "computer_call"
                                && let Some(pending) = item
                                    .get("pending_safety_checks")
                                    .and_then(Value::as_array)
                                    .filter(|p| !p.is_empty())
                            {
                                checks.insert(
                                    str_of(item, "call_id").to_owned(),
                                    Value::Array(pending.clone()),
                                );
                            }
                            input.push(item.clone());
                        }
                    }
                    "tool_use" => {
                        members.insert(
                            str_of(b, "id").to_owned(),
                            str_of(b, "name")
                                .trim_start_matches(MEMBER)
                                .to_owned()
                                .into(),
                        );
                    }
                    _ => {}
                }
            }
            if !kept {
                // An answer that isn't the wire's (none is, today): its words and its function
                // calls, as the model would have given them.
                for b in blocks(content) {
                    match str_of(b, "type") {
                        "text" => input.push(json!({"type": "message", "role": "assistant",
                            "content": [{"type": "output_text", "text": str_of(b, "text")}]})),
                        "tool_use" if b.get("toolset_name").is_none() => input.push(json!({
                            "type": "function_call", "call_id": str_of(b, "id"),
                            "name": str_of(b, "name"),
                            "arguments": b.get("input").cloned().unwrap_or(json!({})).to_string(),
                        })),
                        _ => {}
                    }
                }
            }
            continue;
        }
        // A user message: its results first, in order, then what it says.
        enum Out<'a> {
            /// A function's `tool_result`.
            Function(&'a Value),
            Group(usize),
        }
        let mut outs: Vec<Out> = Vec::new();
        let mut groups: Vec<Group> = Vec::new();
        let mut said: Vec<&Value> = Vec::new();
        for b in blocks(content) {
            match str_of(b, "type") {
                "tool_result" if str_of(b, "toolset_name") == "computer" => {
                    let id = str_of(b, "tool_use_id");
                    let (base, k) = split_id(id);
                    let at = match groups.iter().position(|g| g.call_id == base) {
                        Some(at) => at,
                        None => {
                            groups.push(Group {
                                call_id: base.to_owned(),
                                png: None,
                                ran: true,
                                notes: Vec::new(),
                            });
                            outs.push(Out::Group(groups.len() - 1));
                            groups.len() - 1
                        }
                    };
                    let group = &mut groups[at];
                    if b.get("is_error") == Some(&json!(true)) {
                        group.ran = false;
                    }
                    let member = members.get(id).and_then(Value::as_str).unwrap_or("action");
                    for item in blocks(b.get("content").unwrap_or(&Value::Null)) {
                        match str_of(item, "type") {
                            "image" => group.png = shot(item).or(group.png),
                            "text" => {
                                let text = str_of(item, "text");
                                if text != "OK" && text != IMAGE_LEFT_OUT {
                                    group.notes.push(format!(
                                        "Action {} ({member}) of call {base}: {text}",
                                        k + 1
                                    ));
                                }
                            }
                            _ => {}
                        }
                    }
                }
                "tool_result" => outs.push(Out::Function(b)),
                "text" | "image" => said.push(b),
                _ => {}
            }
        }
        let mut notes = Vec::new();
        for out in outs {
            match out {
                Out::Function(b) => {
                    let inner = b.get("content").unwrap_or(&Value::Null);
                    let got = parts(inner, screens);
                    let output = if got.iter().all(|p| str_of(p, "type") == "input_text") {
                        let text: Vec<&str> = got.iter().map(|p| str_of(p, "text")).collect();
                        Value::String(text.join("\n"))
                    } else {
                        Value::Array(got)
                    };
                    // The screen a function's result showed (ask_person's, use_desktop's).
                    last = blocks(inner).filter_map(shot).last().or(last);
                    input.push(json!({
                        "type": "function_call_output",
                        "call_id": str_of(b, "tool_use_id"),
                        "output": output,
                    }));
                }
                Out::Group(at) => {
                    let group = &groups[at];
                    // One image of the request: its own newest screenshot, else the screen
                    // before it; left out with its batch, as any other, and blank when it has
                    // neither.
                    last = group.png.or(last);
                    let png = match last {
                        Some(png) if screens.keep() => png,
                        _ => BLANK_PNG,
                    };
                    let mut item = json!({
                        "type": "computer_call_output",
                        "call_id": group.call_id,
                        "output": {"type": "computer_screenshot", "image_url": data_url(png)},
                    });
                    if group.ran
                        && let Some(pending) = checks.get(&group.call_id)
                    {
                        item["acknowledged_safety_checks"] = pending.clone();
                    }
                    notes.extend(group.notes.iter().cloned());
                    input.push(item);
                }
            }
        }
        let mut content: Vec<Value> = Vec::new();
        if !notes.is_empty() {
            content.push(json!({"type": "input_text", "text": notes.join("\n")}));
        }
        for b in said {
            content.extend(part(b, screens));
            last = shot(b).or(last);
        }
        if !content.is_empty() {
            input.push(json!({"role": "user", "content": content}));
        }
    }
    let tools: Vec<Value> = blocks(body.get("tools").unwrap_or(&Value::Null))
        .map(|t| {
            if str_of(t, "type") == TOOLSET {
                json!({"type": "computer"})
            } else {
                json!({
                    "type": "function",
                    "name": str_of(t, "name"),
                    "description": str_of(t, "description"),
                    "parameters": t.get("input_schema").cloned().unwrap_or(json!({"type": "object"})),
                    "strict": false,
                })
            }
        })
        .collect();
    let mut out = json!({
        "model": body.get("model").cloned().unwrap_or(Value::Null),
        "input": input,
        "tools": tools,
        "truncation": "auto",
        "store": false,
        "include": ["reasoning.encrypted_content"],
    });
    if let Some(n) = body.get("max_tokens") {
        out["max_output_tokens"] = n.clone();
    }
    Ok(out)
}

/// The first `n` characters of `text`.
fn cut(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

/// A computer call's pending checks as an act's `model_safety` items.
fn safety_of(pending: &[Value]) -> Vec<Value> {
    pending
        .iter()
        .map(|c| {
            let id = match c.get("id") {
                Some(Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
                None => String::new(),
            };
            let code = str_of(c, "code");
            let message = match str_of(c, "message") {
                "" if code.is_empty() => "safety check",
                "" => code,
                m => m,
            };
            let mut item =
                json!({"id": cut(&id, MAX_CHECK.0), "message": cut(message, MAX_CHECK.2)});
            if !code.is_empty() {
                item["code"] = cut(code, MAX_CHECK.1).into();
            }
            item
        })
        .collect()
}

/// A Responses API answer as the Messages API's: `{content, stop_reason, usage}` (and a
/// refusal's `stop_details`), its `output` kept first in the content. Or why the run ends.
pub(crate) fn answer(answer: &Value) -> Result<Value, String> {
    let output = answer
        .get("output")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut content = vec![json!({"type": "vendor", "items": output})];
    let mut refusal: Option<String> = None;
    for item in &output {
        match str_of(item, "type") {
            "message" => {
                for part in blocks(item.get("content").unwrap_or(&Value::Null)) {
                    match str_of(part, "type") {
                        "output_text" => {
                            content.push(json!({"type": "text", "text": str_of(part, "text")}))
                        }
                        "refusal" => refusal = Some(str_of(part, "refusal").to_owned()),
                        _ => {}
                    }
                }
            }
            "function_call" => {
                let input = serde_json::from_str::<Value>(str_of(item, "arguments"))
                    .ok()
                    .filter(Value::is_object)
                    .unwrap_or(json!({}));
                content.push(json!({"type": "tool_use", "id": str_of(item, "call_id"),
                    "name": str_of(item, "name"), "input": input}));
            }
            "computer_call" => {
                let call_id = str_of(item, "call_id");
                let mut actions: Vec<Value> = match item.get("actions").and_then(Value::as_array) {
                    Some(a) => a.clone(),
                    None => item.get("action").cloned().into_iter().collect(),
                };
                if actions.is_empty() {
                    actions.push(json!({"type": "screenshot"}));
                }
                let pending: Vec<Value> = item
                    .get("pending_safety_checks")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                for (k, action) in actions.iter().enumerate() {
                    let mut input = action.as_object().cloned().unwrap_or_default();
                    let kind = input
                        .remove("type")
                        .and_then(|t| t.as_str().map(str::to_owned))
                        .unwrap_or_default();
                    let mut block = json!({"type": "tool_use", "id": format!("{call_id}#{k}"),
                        "name": format!("{MEMBER}{kind}"), "toolset_name": "computer", "input": input});
                    if k == 0 && !pending.is_empty() {
                        block["safety_checks"] = Value::Array(safety_of(&pending));
                    }
                    content.push(block);
                }
            }
            _ => {}
        }
    }
    let calls = content.iter().any(|b| str_of(b, "type") == "tool_use");
    let mut out = json!({});
    let status = str_of(answer, "status");
    let incomplete = answer
        .pointer("/incomplete_details/reason")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let reason = match (status, incomplete) {
        ("failed", _) => {
            let why = answer
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("no message");
            return Err(format!("the provider's answer failed: {why}"));
        }
        ("incomplete", "max_output_tokens") => "max_tokens".to_owned(),
        ("incomplete", "content_filter") => {
            out["stop_details"] = json!({"category": "content_filter"});
            "refusal".to_owned()
        }
        ("incomplete", other) => format!("incomplete: {other}"),
        _ if refusal.is_some() => {
            out["stop_details"] = json!({"explanation": refusal.unwrap_or_default()});
            "refusal".to_owned()
        }
        ("completed" | "", _) if calls => "tool_use".to_owned(),
        ("completed" | "", _) => "end_turn".to_owned(),
        (other, _) => other.to_owned(),
    };
    out["content"] = Value::Array(content);
    out["stop_reason"] = reason.into();
    let tokens = |k: &str| {
        answer
            .pointer(&format!("/usage/{k}"))
            .and_then(Value::as_u64)
    };
    out["usage"] = json!({
        "input_tokens": tokens("input_tokens").unwrap_or(0),
        "output_tokens": tokens("output_tokens").unwrap_or(0),
    });
    Ok(out)
}

/// The act's `model_safety` of a turn's computer calls: their checks, or none.
pub(crate) fn model_safety(calls: &[Call]) -> Option<Value> {
    let all: Vec<Value> = calls.iter().flat_map(|c| c.safety.clone()).collect();
    // More than an act holds is refused by the act, and nothing runs.
    (!all.is_empty()).then_some(Value::Array(all))
}

fn number(input: &Map<String, Value>, k: &str) -> Result<i64, String> {
    input
        .get(k)
        .and_then(Value::as_f64)
        .map(|v| v.round() as i64)
        .ok_or_else(|| format!("{k} must be a number of the screenshot's pixels"))
}

fn xy(input: &Map<String, Value>) -> Result<(i64, i64), String> {
    Ok((number(input, "x")?, number(input, "y")?))
}

/// An OpenAI key's name as Salsa's: OpenAI names keys in capitals (`ENTER`, `CTRL`,
/// `ARROWUP`), Salsa in any case, so a name is lowercased, as a letter beside another key is (in
/// `CTRL+A` the A is no capital); a letter alone keeps its case.
fn openai_key(name: &str, chord: bool) -> String {
    if name.chars().count() == 1 && !chord {
        return salsa_key(name);
    }
    salsa_key(&name.to_lowercase())
}

/// The key names of an action's `keys` list, as Salsa's.
fn keys_of(input: &Map<String, Value>) -> Result<Vec<String>, String> {
    match input.get("keys") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(keys)) => {
            let chord = keys.len() > 1;
            keys.iter()
                .map(|k| {
                    k.as_str()
                        .map(|k| openai_key(k, chord))
                        .ok_or_else(|| "keys must name keys, such as SHIFT".to_owned())
                })
                .collect()
        }
        Some(_) => Err("keys must be a list of key names".into()),
    }
}

/// The keys an action holds (`keys`), as Salsa's: modifiers, lowercased.
fn modifiers(input: &Map<String, Value>) -> Result<Vec<String>, String> {
    keys_of(input).map(|keys| keys.iter().map(|k| k.to_lowercase()).collect())
}

/// Pixels of scroll as wheel notches: at least one, at most [`MAX_CLICKS`], 0 for 0.
pub(crate) fn notches(px: f64) -> i64 {
    if px == 0.0 {
        return 0;
    }
    let n = ((px.abs() / 100.0).round() as i64).clamp(1, MAX_CLICKS);
    if px > 0.0 { n } else { -n }
}

/// What a scroll of so many pixels hears when [`notches`] cut it.
pub(crate) fn scroll_note(px: f64) -> Option<&'static str> {
    ((px.abs() / 100.0).round() > MAX_CLICKS as f64).then_some(SCROLL_CUT_PX_NOTE)
}

/// Fills `call.actions` and `call.after` from an OpenAI action (`member` without its prefix),
/// or says why it can't.
pub(crate) fn translate(member: &str, call: &mut Call) -> Result<(), String> {
    let i = &call.input;
    match member {
        "click" => {
            let (x, y) = xy(i)?;
            let button = match i.get("button").and_then(Value::as_str).unwrap_or("left") {
                "left" => "left",
                "right" => "right",
                "wheel" | "middle" => "middle",
                "back" | "forward" => return Err("Salsa has no back or forward button".into()),
                other => return Err(format!("Salsa has no {other:?} button")),
            };
            let click = json!({"type": "click", "x": x, "y": y, "button": button});
            call.actions = held(&modifiers(i)?, vec![click]);
        }
        "double_click" => {
            let (x, y) = xy(i)?;
            let click = json!({"type": "click", "x": x, "y": y, "button": "left", "count": 2});
            call.actions = held(&modifiers(i)?, vec![click]);
        }
        "scroll" => {
            let (x, y) = xy(i)?;
            let px = |k: &str| i.get(k).and_then(Value::as_f64).unwrap_or(0.0);
            let (dx, dy) = (notches(px("scroll_x")), notches(px("scroll_y")));
            call.actions = if dx == 0 && dy == 0 {
                Vec::new()
            } else {
                held(&modifiers(i)?, scrolls(Some((x, y)), dx, dy))
            };
            call.note = scroll_note(px("scroll_x")).or(scroll_note(px("scroll_y")));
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
        }
        "wait" => call.actions = vec![json!({"type": "wait", "ms": WAIT_MS})],
        "move" => {
            let (x, y) = xy(i)?;
            call.actions = held(
                &modifiers(i)?,
                vec![json!({"type": "move", "x": x, "y": y})],
            );
        }
        "keypress" => {
            let keys = keys_of(i)?;
            if keys.is_empty() {
                return Err(
                    "keys must name the keys to press together, such as [\"CTRL\", \"S\"]".into(),
                );
            }
            call.actions = vec![json!({"type": "key", "keys": chord(&keys)})];
        }
        "drag" => {
            let path: Vec<Value> = i
                .get("path")
                .and_then(Value::as_array)
                .map(|p| {
                    p.iter()
                        .filter_map(Value::as_object)
                        .map(|pt| xy(pt).map(|(x, y)| json!({"x": x, "y": y})))
                        .collect::<Result<_, _>>()
                })
                .transpose()?
                .unwrap_or_default();
            if path.len() < 2 {
                return Err("path must be two or more points, {x, y}".into());
            }
            call.actions = held(&modifiers(i)?, vec![json!({"type": "drag", "path": path})]);
        }
        "screenshot" => call.after = After::Screenshot,
        other => return Err(format!("Salsa's desktop has no computer action {other:?}")),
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

    fn computer_answer() -> Value {
        json!({"id": "resp_1", "status": "completed", "output": [
            {"type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "opaque"},
            {"type": "computer_call", "id": "cu_1", "call_id": "call_c1", "status": "completed",
             "actions": [
                {"type": "click", "button": "left", "x": 200, "y": 150},
                {"type": "type", "text": "salsa"},
                {"type": "keypress", "keys": ["ENTER"]}],
             "pending_safety_checks": [{"id": "cu_sc_1", "code": "malicious_instructions",
                "message": "The screen asks the agent to ignore its instructions."}]},
        ], "usage": {"input_tokens": 1500, "output_tokens": 60, "total_tokens": 1560}})
    }

    #[test]
    fn a_computer_call_s_actions_are_the_toolset_s_calls_with_its_checks() {
        let read = answer(&computer_answer()).unwrap();
        assert_eq!(read["stop_reason"], "tool_use");
        assert_eq!(
            read["usage"],
            json!({"input_tokens": 1500, "output_tokens": 60})
        );
        let content = &read["content"];
        // The output, kept as it came, then one call for each action.
        assert_eq!(content[0]["type"], "vendor");
        assert_eq!(content[0]["items"], computer_answer()["output"]);
        let (mut calls, others) = computer_calls(content);
        assert!(others.is_empty());
        let ids: Vec<&str> = calls.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["call_c1#0", "call_c1#1", "call_c1#2"]);
        assert_eq!(
            calls[0].safety,
            [json!({"id": "cu_sc_1", "code": "malicious_instructions",
                "message": "The screen asks the agent to ignore its instructions."})]
        );
        assert!(calls[1].safety.is_empty());
        for call in &mut calls {
            crate::runner::anthropic::translate(call, (1366, 768)).unwrap();
        }
        let actions: Vec<Value> = calls.iter().flat_map(|c| c.actions.clone()).collect();
        assert_eq!(
            actions,
            [
                json!({"type": "click", "x": 200, "y": 150, "button": "left"}),
                json!({"type": "type", "text": "salsa"}),
                json!({"type": "key", "keys": "enter"}),
            ]
        );
        assert_eq!(
            model_safety(&calls),
            Some(json!([calls[0].safety[0].clone()]))
        );
        // The preview's one action, and a call with none (a screenshot).
        let one = answer(&json!({"status": "completed", "output": [
            {"type": "computer_call", "call_id": "c2", "action": {"type": "screenshot"}},
            {"type": "computer_call", "call_id": "c3", "actions": []}]}))
        .unwrap();
        let names: Vec<&str> = one["content"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|b| b["name"].as_str())
            .collect();
        assert_eq!(names, ["openai:screenshot", "openai:screenshot"]);
    }

    #[test]
    fn functions_words_and_ends_are_read_as_the_loop_reads_them() {
        let read = answer(&json!({"status": "completed", "output": [
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "I run it."}]},
            {"type": "function_call", "call_id": "call_f1", "name": "shell", "arguments": "{\"command\": \"ls\"}"},
            {"type": "function_call", "call_id": "call_f2", "name": "task_done", "arguments": "not json"},
        ]}))
        .unwrap();
        assert_eq!(read["stop_reason"], "tool_use");
        assert_eq!(
            read["content"][1],
            json!({"type": "text", "text": "I run it."})
        );
        assert_eq!(
            read["content"][2],
            json!({"type": "tool_use", "id": "call_f1", "name": "shell", "input": {"command": "ls"}})
        );
        assert_eq!(read["content"][3]["input"], json!({}));
        // Words alone end the turn; the limit, a filter and a refusal are said as the API's.
        let words = json!({"status": "completed", "output": [{"type": "message", "content": [{"type": "output_text", "text": "Which file?"}]}]});
        assert_eq!(answer(&words).unwrap()["stop_reason"], "end_turn");
        let cut = json!({"status": "incomplete", "incomplete_details": {"reason": "max_output_tokens"}, "output": []});
        assert_eq!(answer(&cut).unwrap()["stop_reason"], "max_tokens");
        let filtered = json!({"status": "incomplete", "incomplete_details": {"reason": "content_filter"}, "output": []});
        let filtered = answer(&filtered).unwrap();
        assert_eq!(filtered["stop_reason"], "refusal");
        assert_eq!(filtered["stop_details"]["category"], "content_filter");
        let refused = json!({"status": "completed", "output": [{"type": "message", "content": [{"type": "refusal", "refusal": "I can't help with that."}]}]});
        let refused = answer(&refused).unwrap();
        assert_eq!(refused["stop_reason"], "refusal");
        assert_eq!(
            refused["stop_details"]["explanation"],
            "I can't help with that."
        );
        let failed = json!({"status": "failed", "error": {"code": "server_error", "message": "It broke."}, "output": []});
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
        json!({"model": "gpt-replay", "max_tokens": 8192, "system": "Be useful.", "messages": messages,
            "tools": [{"type": TOOLSET}, {"name": "task_done", "description": "End.",
                "input_schema": {"type": "object", "properties": {"summary": {"type": "string"}}}}],
            "context_management": {"edits": []}})
    }

    /// A request's `input` after its first item, which is the system prompt (and not its
    /// `instructions`: the module's words say why).
    fn conversation(sent: &Value) -> &[Value] {
        let items = sent["input"].as_array().unwrap();
        assert_eq!(
            items[0],
            json!({"role": "developer", "content": [{"type": "input_text", "text": "Be useful."}]})
        );
        assert!(sent.get("instructions").is_none());
        &items[1..]
    }

    #[test]
    fn a_jpeg_screenshot_is_sent_as_a_jpeg() {
        // An observation whose PNG was over max_bytes came as a JPEG: its data URLs say so, and
        // a PNG's still say PNG.
        let jpeg = "/9j/4AAQSkZJRgABAQ";
        let first = json!({"role": "user", "content": [text("Type salsa"), image_block(&png(1))]});
        let assistant = answer(&computer_answer()).unwrap();
        let assistant = json!({"role": "assistant", "content": assistant["content"]});
        let ran = json!({"role": "user", "content": [
            result("call_c1#0", true, json!([text("OK")]), false),
            result("call_c1#1", true, json!([text("OK")]), false),
            result("call_c1#2", true, json!([text("OK"), image_block(jpeg)]), false),
        ]});
        let sent = request(&body(json!([first, assistant, ran]))).unwrap();
        let input = conversation(&sent);
        assert_eq!(
            input[0]["content"][1]["image_url"],
            format!("data:image/png;base64,{}", png(1))
        );
        assert_eq!(
            input[3]["output"]["image_url"],
            format!("data:image/jpeg;base64,{jpeg}")
        );
        assert_eq!(shots(&sent), [png(1), jpeg.to_owned()]);
    }

    #[test]
    fn a_request_sends_the_model_s_items_back_and_each_call_s_output() {
        let first = json!({"role": "user", "content": [text("Type salsa"), image_block(&png(1))]});
        let assistant = answer(&computer_answer()).unwrap();
        let assistant = json!({"role": "assistant", "content": assistant["content"]});
        let ran = json!({"role": "user", "content": [
            result("call_c1#0", true, json!([text("OK")]), false),
            result("call_c1#1", true, json!([text("OK")]), false),
            result("call_c1#2", true, json!([text("OK"), image_block(&png(2))]), false),
            text("And then stop."),
        ]});
        let sent = request(&body(json!([first, assistant, ran]))).unwrap();
        assert_eq!(sent["model"], "gpt-replay");
        assert_eq!(sent["max_output_tokens"], 8192);
        assert_eq!(sent["store"], false);
        assert!(sent.get("context_management").is_none());
        assert_eq!(
            sent["tools"],
            json!([{"type": "computer"}, {"type": "function", "name": "task_done", "description": "End.",
                "parameters": {"type": "object", "properties": {"summary": {"type": "string"}}}, "strict": false}])
        );
        let input = conversation(&sent);
        assert_eq!(
            input[0],
            json!({"role": "user", "content": [{"type": "input_text", "text": "Type salsa"},
                {"type": "input_image", "image_url": format!("data:image/png;base64,{}", png(1))}]})
        );
        // The model's items as they came: its reasoning and its call.
        assert_eq!(
            input[1..3],
            computer_answer()["output"].as_array().unwrap()[..]
        );
        // Every action ran (a person confirmed the act): the checks are acknowledged.
        assert_eq!(
            input[3],
            json!({"type": "computer_call_output", "call_id": "call_c1",
                "output": {"type": "computer_screenshot", "image_url": format!("data:image/png;base64,{}", png(2))},
                "acknowledged_safety_checks": computer_answer()["output"][1]["pending_safety_checks"]})
        );
        assert_eq!(
            input[4],
            json!({"role": "user", "content": [{"type": "input_text", "text": "And then stop."}]})
        );
        assert_eq!(input.len(), 5);
    }

    #[test]
    fn a_flagged_call_that_didn_t_run_is_never_acknowledged() {
        let first = json!({"role": "user", "content": [text("Type salsa"), image_block(&png(1))]});
        let assistant = answer(&computer_answer()).unwrap();
        let assistant = json!({"role": "assistant", "content": assistant["content"]});
        // Declined: no image of its own, so the screen before it; and what each heard.
        let declined = json!({"role": "user", "content": [
            result("call_c1#0", true, json!([text("Not run: the person declined this turn's actions.")]), true),
            result("call_c1#1", true, json!([text(crate::runner::anthropic::HALT)]), true),
            result("call_c1#2", true, json!([text(crate::runner::anthropic::HALT)]), true),
        ]});
        let sent = request(&body(json!([first, assistant, declined]))).unwrap();
        let input = conversation(&sent);
        assert_eq!(input[3]["type"], "computer_call_output");
        assert!(input[3].get("acknowledged_safety_checks").is_none());
        assert_eq!(
            input[3]["output"]["image_url"],
            format!("data:image/png;base64,{}", png(1))
        );
        let notes = input[4]["content"][0]["text"].as_str().unwrap();
        assert!(
            notes.starts_with("Action 1 (click) of call call_c1: Not run: the person declined"),
            "{notes}"
        );
        assert!(
            notes.contains("Action 3 (keypress) of call call_c1: Not executed"),
            "{notes}"
        );
    }

    #[test]
    fn functions_results_are_their_outputs_and_old_screens_are_left_out() {
        // Eleven screenshots, one more than a request sends: the first message's seven (its
        // first, and six more) and the first result's are the batch that left.
        let mut first = vec![text("Look"), image_block(&png(0))];
        first.extend((5..=10u8).map(|n| image_block(&png(n))));
        let mut messages = vec![json!({"role": "user", "content": first})];
        for n in 1..=4u8 {
            let id = format!("call_{n}");
            let said = answer(&json!({"status": "completed", "output": [
                {"type": "function_call", "call_id": id, "name": "ask_person", "arguments": "{}"}]}))
            .unwrap();
            messages.push(json!({"role": "assistant", "content": said["content"]}));
            messages.push(json!({"role": "user", "content": [
                result(&id, false, json!([text("They handed back."), image_block(&png(n))]), false)]}));
        }
        messages.push(json!({"role": "assistant", "content": answer(&json!({"status": "completed", "output": [
            {"type": "function_call", "call_id": "call_5", "name": "shell", "arguments": "{\"command\": \"ls\"}"}]})).unwrap()["content"]}));
        messages.push(json!({"role": "user", "content": [result("call_5", false, json!([text("a\nb")]), true)]}));
        let sent = request(&body(Value::Array(messages.clone()))).unwrap();
        let input = conversation(&sent);
        // The first screen and the second are older than the newest three.
        assert_eq!(
            input[0]["content"][1],
            json!({"type": "input_text", "text": SCREEN_LEFT_OUT})
        );
        assert_eq!(
            input[0]["content"].as_array().unwrap()[2..],
            vec![json!({"type": "input_text", "text": SCREEN_LEFT_OUT}); 6]
        );
        assert_eq!(
            input[2]["output"],
            format!("They handed back.\n{SCREEN_LEFT_OUT}")
        );
        for (at, n) in [(4, 2), (6, 3), (8, 4)] {
            assert_eq!(input[at]["type"], "function_call_output");
            assert_eq!(
                input[at]["output"],
                json!([{"type": "input_text", "text": "They handed back."},
                    {"type": "input_image", "image_url": format!("data:image/png;base64,{}", png(n))}])
            );
        }
        assert_eq!(
            input[10],
            json!({"type": "function_call_output", "call_id": "call_5", "output": "a\nb"})
        );
        assert_eq!(input.len(), 11);
        // With one screenshot fewer no batch has left: all ten are sent, the oldest too.
        messages[0]["content"].as_array_mut().unwrap().pop();
        let sent = request(&body(Value::Array(messages))).unwrap();
        let input = conversation(&sent);
        assert_eq!(shots(&sent).len(), MAX_SCREENS);
        assert_eq!(
            input[0]["content"][1],
            json!({"type": "input_image", "image_url": format!("data:image/png;base64,{}", png(0))})
        );
        assert_eq!(
            input[2]["output"][1],
            json!({"type": "input_image", "image_url": format!("data:image/png;base64,{}", png(1))})
        );
    }

    /// The screenshots a request sends, in its order: every image of it but a blank one.
    fn shots(sent: &Value) -> Vec<String> {
        fn walk(v: &Value, out: &mut Vec<String>) {
            match v {
                Value::String(s) => {
                    let shot = ["data:image/png;base64,", "data:image/jpeg;base64,"]
                        .iter()
                        .find_map(|head| s.strip_prefix(head));
                    if let Some(png) = shot.filter(|png| *png != BLANK_PNG) {
                        out.push(png.to_owned());
                    }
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

    /// The model's turn `n` on a desktop: its reasoning and a computer call of two actions.
    fn computer_turn(n: usize) -> Value {
        json!([
            {"type": "reasoning", "id": format!("rs_{n}"), "summary": [], "encrypted_content": format!("opaque{n}")},
            {"type": "computer_call", "id": format!("cu_{n}"), "call_id": format!("call_c{n}"), "status": "completed",
             "actions": [{"type": "click", "button": "left", "x": n, "y": 150}, {"type": "type", "text": "salsa"}]},
        ])
    }

    /// The results of [`computer_turn`]'s call when the person declined it: no screenshot.
    fn declined(n: usize) -> Vec<Value> {
        vec![
            result(
                &format!("call_c{n}#0"),
                true,
                json!([text("Not run: the person declined this turn's actions.")]),
                true,
            ),
            result(
                &format!("call_c{n}#1"),
                true,
                json!([text(crate::runner::anthropic::HALT)]),
                true,
            ),
        ]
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
            let (output, mut results) = match n % 7 {
                // It asks for a person: a function's result, with the screen at the hand-back.
                3 => {
                    held.push(shot_of(n));
                    let id = format!("call_f{n}");
                    (
                        json!([{"type": "function_call", "id": format!("fc_{n}"), "call_id": id,
                            "name": "ask_person", "arguments": "{}"}]),
                        vec![result(
                            &id,
                            false,
                            json!([text("They handed back."), image_block(&shot_of(n))]),
                            false,
                        )],
                    )
                }
                // The person declined: the call's output shows the screen before it again.
                5 => {
                    held.push(held.last().unwrap().clone());
                    (computer_turn(n), declined(n))
                }
                // Words alone, and the person's reply.
                6 => (
                    json!([{"type": "message", "id": format!("msg_{n}"), "role": "assistant",
                        "content": [{"type": "output_text", "text": format!("Which one, {n}?")}]}]),
                    vec![text("That one.")],
                ),
                // Its actions ran: the screen after them.
                _ => {
                    held.push(shot_of(n));
                    (
                        computer_turn(n),
                        vec![
                            result(&format!("call_c{n}#0"), true, json!([text("OK")]), false),
                            result(
                                &format!("call_c{n}#1"),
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
                &json!({"id": format!("resp_{n}"), "status": "completed", "output": output}),
            )
            .unwrap();
            messages.push(json!({"role": "assistant", "content": said["content"]}));
            messages.push(json!({"role": "user", "content": results}));
            requests.push((messages.len(), held.clone()));
        }
        (messages, requests)
    }

    /// What names an input item, and places it: its type or role, and its ids.
    fn named(item: &Value) -> [&str; 4] {
        ["type", "role", "id", "call_id"].map(|k| str_of(item, k))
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
        assert!(steps.len() >= 5, "{steps:?}");
    }

    #[test]
    fn a_screen_shown_again_is_one_of_the_request_s_screenshots() {
        use screens::left_out;
        // A call whose results hold two screenshots sends its newest: one image.
        let mut messages = vec![
            json!({"role": "user", "content": [text("Type salsa"), image_block(&shot_of(0))]}),
        ];
        let said = answer(&json!({"status": "completed", "output": computer_turn(1)})).unwrap();
        messages.push(json!({"role": "assistant", "content": said["content"]}));
        messages.push(json!({"role": "user", "content": [
            result("call_c1#0", true, json!([image_block(&shot_of(100))]), false),
            result("call_c1#1", true, json!([text("OK"), image_block(&shot_of(1))]), false),
        ]}));
        let sent = request(&body(Value::Array(messages.clone()))).unwrap();
        assert_eq!(shots(&sent), [shot_of(0), shot_of(1)]);
        // The person declines turn after turn: each call's output has no screenshot of its own
        // and shows the screen before it. Each is an image of the request, so they leave in
        // batches as any other: a request never holds more than the bound.
        for n in 2..=2 * MAX_SCREENS {
            let said = answer(&json!({"status": "completed", "output": computer_turn(n)})).unwrap();
            messages.push(json!({"role": "assistant", "content": said["content"]}));
            messages.push(json!({"role": "user", "content": declined(n)}));
            let sent = request(&body(Value::Array(messages.clone()))).unwrap();
            let held = n + 1;
            let mut want = vec![shot_of(1); held - left_out(held)];
            if left_out(held) == 0 {
                want[0] = shot_of(0);
            }
            assert_eq!(shots(&sent), want, "turn {n}");
            assert!(shots(&sent).len() <= MAX_SCREENS, "turn {n}");
        }
    }

    #[test]
    fn a_run_names_its_cache() {
        // The same at every request of a run, another run's another, and no longer than the API
        // takes.
        assert_eq!(cache_key("ru-0123456789ab"), "salsa-ru-0123456789ab");
        assert_ne!(cache_key("ru-0123456789ab"), cache_key("ru-0123456789ac"));
        assert_eq!(cache_key(&"r".repeat(200)).len(), 64);
    }

    #[test]
    fn a_kept_conversation_is_sent_again_after_a_restart() {
        // As the run keeps it (no screenshots), then resumed: the cut call is answered, with
        // the screen now (the loop's `interrupted`).
        let first = json!({"role": "user", "content": [text("Type salsa"), image_block(&png(1))]});
        let assistant = answer(&computer_answer()).unwrap();
        let assistant = json!({"role": "assistant", "content": assistant["content"]});
        let ran = json!({"role": "user", "content": [
            result("call_c1#0", true, json!([text("OK")]), false),
            result("call_c1#1", true, json!([text("OK")]), false),
            result("call_c1#2", true, json!([text("OK"), image_block(&png(2))]), false),
        ]});
        let again = answer(&json!({"status": "completed", "output": [
            {"type": "computer_call", "call_id": "call_c2", "actions": [{"type": "click", "x": 1, "y": 1}]}]}))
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
            result("call_c2#0", true, json!([text(cut), image_block(&png(3))]), true)]}));
        let sent = request(&body(Value::Array(messages))).unwrap();
        let input = conversation(&sent);
        // The kept screens are gone: the blank one stands for them, and the screen now is sent.
        assert_eq!(
            input[0]["content"][1],
            json!({"type": "input_text", "text": IMAGE_LEFT_OUT})
        );
        assert_eq!(
            input[3]["output"]["image_url"],
            format!("data:image/png;base64,{BLANK_PNG}")
        );
        // Its checks were acknowledged then: every action ran.
        assert!(input[3].get("acknowledged_safety_checks").is_some());
        assert_eq!(input[4]["type"], "computer_call");
        assert_eq!(
            input[5]["output"]["image_url"],
            format!("data:image/png;base64,{}", png(3))
        );
        assert_eq!(
            input[6]["content"][0]["text"],
            format!("Action 1 (click) of call call_c2: {cut}")
        );
    }

    fn one(member: &str, input: Value) -> Result<Call, String> {
        let mut call = Call {
            id: "c#0".into(),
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
    fn openai_s_actions_become_salsa_s() {
        let acts = |m: &str, i: Value| one(m, i).unwrap().actions;
        assert_eq!(
            acts(
                "click",
                json!({"x": 10, "y": 20, "button": "wheel", "keys": ["SHIFT"]})
            ),
            [
                json!({"type": "key_down", "key": "shift"}),
                json!({"type": "click", "x": 10, "y": 20, "button": "middle"}),
                json!({"type": "key_up", "key": "shift"}),
            ]
        );
        assert_eq!(
            acts("double_click", json!({"x": 1, "y": 2})),
            [json!({"type": "click", "x": 1, "y": 2, "button": "left", "count": 2})]
        );
        assert_eq!(
            acts(
                "scroll",
                json!({"x": 5, "y": 6, "scroll_x": 0, "scroll_y": -250})
            ),
            [json!({"type": "scroll", "x": 5, "y": 6, "dx": 0, "dy": -3})]
        );
        assert_eq!(
            acts(
                "scroll",
                json!({"x": 5, "y": 6, "scroll_x": 0, "scroll_y": 2600})
            ),
            [
                json!({"type": "scroll", "x": 5, "y": 6, "dx": 0, "dy": 20}),
                json!({"type": "scroll", "x": 5, "y": 6, "dx": 0, "dy": 6})
            ]
        );
        // One cut at the most says so.
        let far = |px: i64| {
            let to = json!({"x": 5, "y": 6, "scroll_x": 0, "scroll_y": px});
            let call = one("scroll", to).unwrap();
            let dy: i64 = call.actions.iter().filter_map(|a| a["dy"].as_i64()).sum();
            (dy, call.note)
        };
        assert_eq!(far(10_000), (100, None));
        assert_eq!(far(-30_000), (-100, Some(SCROLL_CUT_PX_NOTE)));
        assert!(
            acts(
                "scroll",
                json!({"x": 5, "y": 6, "scroll_x": 0, "scroll_y": 0})
            )
            .is_empty()
        );
        assert_eq!(
            acts("type", json!({"text": "hi"})),
            [json!({"type": "type", "text": "hi"})]
        );
        assert_eq!(
            acts("wait", json!({})),
            [json!({"type": "wait", "ms": 1000})]
        );
        assert_eq!(
            acts("move", json!({"x": 3, "y": 4})),
            [json!({"type": "move", "x": 3, "y": 4})]
        );
        assert_eq!(
            acts("keypress", json!({"keys": ["CTRL", "ArrowUp"]})),
            [json!({"type": "key", "keys": "ctrl+up"})]
        );
        // A letter in a chord is no capital; alone, it keeps its case.
        assert_eq!(
            acts("keypress", json!({"keys": ["CTRL", "A"]})),
            [json!({"type": "key", "keys": "ctrl+a"})]
        );
        assert_eq!(
            acts("keypress", json!({"keys": ["A"]})),
            [json!({"type": "key", "keys": "A"})]
        );
        assert_eq!(
            acts(
                "drag",
                json!({"path": [{"x": 1, "y": 1}, {"x": 9, "y": 9}]})
            ),
            [json!({"type": "drag", "path": [{"x": 1, "y": 1}, {"x": 9, "y": 9}]})]
        );
        assert_eq!(
            one("screenshot", json!({})).unwrap().after,
            After::Screenshot
        );
        // What Salsa can't do says why.
        for (m, i, why) in [
            (
                "click",
                json!({"x": 1, "y": 1, "button": "back"}),
                "Salsa has no back or forward button",
            ),
            (
                "click",
                json!({"y": 1}),
                "x must be a number of the screenshot's pixels",
            ),
            ("keypress", json!({"keys": []}), "keys must name the keys"),
            (
                "drag",
                json!({"path": [{"x": 1, "y": 1}]}),
                "path must be two or more points",
            ),
            (
                "zoom",
                json!({}),
                "Salsa's desktop has no computer action \"zoom\"",
            ),
        ] {
            let err = one(m, i).unwrap_err();
            assert!(err.starts_with(why), "{m}: {err}");
        }
    }
}
