//! A skill drafted from a demonstration: `skill_draft`, `POST
//! /api/v1/skill-drafts`. A person did a task once on a desktop, with "Teach a skill" from its
//! session's menu; the app sends its steps (each a click, a drag, typed text or a key, with the
//! screen it acted on) and the typed values the person marked as inputs. The provider's model
//! writes the skill with one call of `write_skill`, and the answer is that draft, for the person
//! to edit and save with `skill_put`. Nothing is stored here.
//!
//! - **Who:** a skill's viewer ([`crate::skills_api::viewer`]), on a target they may use, with a
//!   provider they may use (named, or their only one), as `run_create` checks them.
//! - **The model's request** is the Messages API's ([`request`]), sent as the provider's kind
//!   speaks it (the runner's wires translate it, [`translated`]), once: a draft that failed is
//!   asked for again by the person, who sees why. Asked once, it has no cache's prefix to keep,
//!   so every screen of the demonstration is sent on each wire, none left out as a run's are.
//! - **The answer** is `{draft, trouble}`: the draft made fit for `skill_put` ([`draft_of`]: a
//!   name by the rule, a one-line description, the marked inputs among its inputs, the target),
//!   or, when no draft came, why in words (the provider unreachable or refusing, or the model
//!   answering without `write_skill`).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use salsa_control::Principal;
use salsa_control::skills::{self, MAX_DESCRIPTION, MAX_INPUTS, MAX_INSTRUCTIONS};
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, FieldError};
use crate::app_api::{body_error, unknown_members};
use crate::runner::Wire;
use crate::runs::provider;

/// The most steps of a demonstration.
pub const MAX_STEPS: usize = 30;
/// The largest screen, as PNG bytes.
pub const MAX_SCREEN: usize = 2 * 1024 * 1024;
/// The most bytes of the body, its screens in base64 above all: under the 32 MB a provider's
/// request may be (Anthropic's), with room for the words.
pub const MAX_BODY: usize = 24 * 1024 * 1024;
/// The longest typed text of a step, in characters (a run's input's most).
pub const MAX_TYPED: usize = crate::skills_api::MAX_INPUT;
/// The longest key chord of a step (`ctrl+shift+Escape`).
pub const MAX_KEYS: usize = 64;
/// The most tokens of the model's answer.
const MAX_TOKENS: u32 = 4096;
/// The tool the model writes the skill with.
pub const WRITE_TOOL: &str = "write_skill";
/// The name a draft has when the model's isn't one.
const FALLBACK_NAME: &str = "demonstrated-task";
const ACTIONS: [&str; 6] = [
    "click",
    "double_click",
    "right_click",
    "drag",
    "type",
    "key",
];
const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

/// A step of the demonstration, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Act {
    Click {
        x: u32,
        y: u32,
    },
    DoubleClick {
        x: u32,
        y: u32,
    },
    RightClick {
        x: u32,
        y: u32,
    },
    Drag {
        x: u32,
        y: u32,
        to_x: u32,
        to_y: u32,
    },
    /// Typed text, and the input the person marked it as.
    Type {
        text: String,
        input: Option<String>,
    },
    Key {
        keys: String,
    },
}

impl Act {
    /// The step in words, for the model.
    pub(crate) fn words(&self) -> String {
        match self {
            Self::Click { x, y } => format!("Clicked at ({x}, {y})."),
            Self::DoubleClick { x, y } => format!("Double-clicked at ({x}, {y})."),
            Self::RightClick { x, y } => format!("Right-clicked at ({x}, {y})."),
            Self::Drag { x, y, to_x, to_y } => {
                format!("Dragged from ({x}, {y}) to ({to_x}, {to_y}).")
            }
            Self::Type { text, input: None } => format!("Typed {}.", quoted(text)),
            Self::Type {
                text,
                input: Some(name),
            } => format!(
                "Typed the input `{name}`: this time {}. A run fills it in, so the skill names \
                 the input `{name}` here, never this value.",
                quoted(text)
            ),
            Self::Key { keys } => format!("Pressed {keys}."),
        }
    }
}

fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

/// A step: what the person did, on the screen they did it on (base64 PNG).
#[derive(Debug, Clone)]
pub(crate) struct Step {
    pub(crate) act: Act,
    pub(crate) screen: String,
}

/// `skill_draft`'s body, checked.
#[derive(Debug, Clone)]
pub(crate) struct Demonstration {
    pub(crate) provider: Option<String>,
    pub(crate) target: String,
    pub(crate) steps: Vec<Step>,
    /// The screen once the person was done.
    pub(crate) end: Option<String>,
}

impl Demonstration {
    /// The inputs the person marked, each once, in the order typed.
    pub(crate) fn inputs(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for step in &self.steps {
            if let Act::Type {
                input: Some(name), ..
            } = &step.act
                && !out.contains(name)
            {
                out.push(name.clone());
            }
        }
        out
    }
}

/// A screen's width and height, when `text` is base64 PNG of at most [`MAX_SCREEN`] bytes.
fn screen_of(text: &str) -> Result<(u32, u32), String> {
    let bytes = STANDARD
        .decode(text)
        .map_err(|_| "must be a PNG image in base64".to_owned())?;
    if bytes.len() > MAX_SCREEN {
        return Err(format!(
            "must be at most {MAX_SCREEN} bytes: it has {}",
            bytes.len()
        ));
    }
    if bytes.len() < 24 || !bytes.starts_with(PNG_MAGIC) || &bytes[12..16] != b"IHDR" {
        return Err("must be a PNG image in base64".into());
    }
    let word =
        |at: usize| u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    Ok((word(16), word(20)))
}

/// Checks `skill_draft`'s body: the demonstration, or each member that is wrong.
pub(crate) fn check(doc: &Value) -> Result<Demonstration, Vec<FieldError>> {
    let Some(fields) = doc.as_object() else {
        return Err(vec![body_error("", "the body must be a JSON object")]);
    };
    let mut errors = unknown_members(
        fields,
        &["provider", "target", "steps", "end"],
        "SkillDraftRequest",
    );
    let provider = match fields.get("provider") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => {
            errors.push(body_error("/provider", "must be a string"));
            None
        }
    };
    let target = match fields.get("target") {
        Some(Value::String(s)) if salsa_control::validate::valid_name(s) => s.clone(),
        Some(Value::String(_)) => {
            errors.push(body_error(
                "/target",
                "must match ^[a-z0-9][a-z0-9-]{0,62}$",
            ));
            String::new()
        }
        None => {
            errors.push(body_error("/target", "is required"));
            String::new()
        }
        Some(_) => {
            errors.push(body_error("/target", "must be a string"));
            String::new()
        }
    };
    let end = match fields.get("end") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => match screen_of(s) {
            Ok(_) => Some(s.clone()),
            Err(why) => {
                errors.push(body_error("/end", why));
                None
            }
        },
        Some(_) => {
            errors.push(body_error("/end", "must be a string"));
            None
        }
    };
    // Each step with its place in the list.
    let mut steps: Vec<(usize, Step)> = Vec::new();
    match fields.get("steps") {
        Some(Value::Array(list)) if list.is_empty() => {
            errors.push(body_error("/steps", "must hold at least one step"));
        }
        Some(Value::Array(list)) if list.len() > MAX_STEPS => errors.push(body_error(
            "/steps",
            format!("must hold at most {MAX_STEPS} steps: it has {}", list.len()),
        )),
        Some(Value::Array(list)) => {
            for (i, item) in list.iter().enumerate() {
                match step_of(item, &format!("/steps/{i}")) {
                    Ok(step) => steps.push((i, step)),
                    Err(e) => errors.extend(e),
                }
            }
        }
        None => errors.push(body_error("/steps", "is required")),
        Some(_) => errors.push(body_error("/steps", "must be a list")),
    }
    // One input is one value: the same name marked on two different texts is a mistake.
    let mut marked: Vec<(&str, &str)> = Vec::new();
    for (i, step) in &steps {
        if let Act::Type {
            text,
            input: Some(name),
        } = &step.act
        {
            if marked.iter().any(|(n, t)| n == name && t != text) {
                errors.push(body_error(
                    &format!("/steps/{i}/input"),
                    format!("{name} is marked on another typed value already"),
                ));
            }
            marked.push((name, text));
        }
    }
    if marked.len() > MAX_INPUTS {
        errors.push(body_error(
            "/steps",
            format!("marks at most {MAX_INPUTS} inputs"),
        ));
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(Demonstration {
        provider,
        target,
        steps: steps.into_iter().map(|(_, step)| step).collect(),
        end,
    })
}

fn step_of(item: &Value, at: &str) -> Result<Step, Vec<FieldError>> {
    let Some(fields) = item.as_object() else {
        return Err(vec![body_error(at, "must be an object")]);
    };
    let mut errors = unknown_members(
        fields,
        &[
            "action", "x", "y", "to_x", "to_y", "text", "input", "keys", "screen",
        ],
        "DemonstrationStep",
    )
    .into_iter()
    .map(|e| body_error(&format!("{at}{}", e.name), e.detail))
    .collect::<Vec<_>>();
    let field = |name: &str| format!("{at}/{name}");
    let size = match fields.get("screen") {
        Some(Value::String(s)) => match screen_of(s) {
            Ok(size) => Some(size),
            Err(why) => {
                errors.push(body_error(&field("screen"), why));
                None
            }
        },
        None => {
            errors.push(body_error(&field("screen"), "is required"));
            None
        }
        Some(_) => {
            errors.push(body_error(&field("screen"), "must be a string"));
            None
        }
    };
    let point = |name: &str, errors: &mut Vec<FieldError>| -> u32 {
        let most = size.map(|(w, h)| if name.ends_with('x') { w } else { h });
        match fields.get(name).and_then(Value::as_u64) {
            Some(v) if most.is_none_or(|m| v < u64::from(m)) => v as u32,
            Some(_) => {
                errors.push(body_error(&field(name), "must be on the screen"));
                0
            }
            None => {
                errors.push(body_error(
                    &field(name),
                    "is required: a whole number of pixels",
                ));
                0
            }
        }
    };
    let action = fields.get("action").and_then(Value::as_str).unwrap_or("");
    let act = match action {
        "click" | "double_click" | "right_click" => {
            let (x, y) = (point("x", &mut errors), point("y", &mut errors));
            match action {
                "click" => Act::Click { x, y },
                "double_click" => Act::DoubleClick { x, y },
                _ => Act::RightClick { x, y },
            }
        }
        "drag" => Act::Drag {
            x: point("x", &mut errors),
            y: point("y", &mut errors),
            to_x: point("to_x", &mut errors),
            to_y: point("to_y", &mut errors),
        },
        "type" => {
            let text = match fields.get("text") {
                // Spaces alone are typed text too: only the length and NUL count.
                Some(Value::String(s)) => {
                    let length = s.chars().count();
                    if !(1..=MAX_TYPED).contains(&length) {
                        errors.push(body_error(
                            &field("text"),
                            format!("must be 1 to {MAX_TYPED} characters: it has {length}"),
                        ));
                    } else if s.contains('\0') {
                        errors.push(body_error(
                            &field("text"),
                            "must not contain a NUL character",
                        ));
                    }
                    s.clone()
                }
                _ => {
                    errors.push(body_error(&field("text"), "is required: the text typed"));
                    String::new()
                }
            };
            let input = match fields.get("input") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if skills::valid_input(s) => Some(s.clone()),
                Some(_) => {
                    errors.push(body_error(&field("input"), skills::INPUT_RULE));
                    None
                }
            };
            Act::Type { text, input }
        }
        "key" => {
            let keys = match fields.get("keys") {
                Some(Value::String(s))
                    if !s.is_empty()
                        && s.chars().count() <= MAX_KEYS
                        && s.chars().all(|c| c.is_ascii_graphic()) =>
                {
                    s.clone()
                }
                _ => {
                    errors.push(body_error(
                        &field("keys"),
                        format!(
                            "is required: the keys pressed, as ctrl+l or Return (1 to {MAX_KEYS} characters, no space)"
                        ),
                    ));
                    String::new()
                }
            };
            Act::Key { keys }
        }
        _ => {
            errors.push(body_error(
                &field("action"),
                format!("must be one of {}", ACTIONS.join(", ")),
            ));
            Act::Key {
                keys: String::new(),
            }
        }
    };
    if !matches!(act, Act::Type { .. }) && fields.get("input").is_some_and(|v| !v.is_null()) {
        errors.push(body_error(&field("input"), "marks typed text alone"));
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let screen = fields
        .get("screen")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Ok(Step { act, screen })
}

/// What the model is told: who it is and what to write.
fn system(target: &str, about: &str) -> String {
    format!(
        "You write skills for Salsa, where agents use computers as people do. A skill is a \
         repeatable task another agent carries out from its instructions alone. A person just \
         did a task once on the computer {target} ({about}), to teach it: you are shown each of \
         their steps, in words, with the screen it acted on, and the screen once they were done.\n\n\
         Write the skill with one call of {WRITE_TOOL}:\n\
         - name: a short name for it, lowercase words joined by hyphens (restart-service).\n\
         - description: what it does, in one line of at most {MAX_DESCRIPTION} characters.\n\
         - instructions: how to do it, in Markdown, as numbered steps an agent follows on the \
         screen. Say what each step acts on as a person sees it (a window, a field's label, a \
         button's text), and add where it was only as a hint: windows move. Say what the screen \
         shows once the task is done, so the agent knows it is.\n\
         - inputs: the names of the values a run fills in. Each typed value the person marked as \
         an input is one, by its name: write the instructions with that name (type the input \
         `service`), never the value typed this time. Keep any other typed value as it was typed."
    )
}

/// The Messages API request for a draft of `demo`, on the provider's `model`.
pub(crate) fn request(demo: &Demonstration, about: &str, model: &str) -> Value {
    let mut content: Vec<Value> = vec![json!({
        "type": "text",
        "text": format!(
            "The demonstration on {}: {} step{}, each with the screen it acted on.",
            demo.target,
            demo.steps.len(),
            if demo.steps.len() == 1 { "" } else { "s" }
        ),
    })];
    let image = |png: &str| json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": png}});
    for (i, step) in demo.steps.iter().enumerate() {
        content
            .push(json!({"type": "text", "text": format!("Step {}: {}", i + 1, step.act.words())}));
        content.push(image(&step.screen));
    }
    if let Some(end) = &demo.end {
        content.push(json!({"type": "text", "text": "The screen once they were done:"}));
        content.push(image(end));
    }
    let inputs = demo.inputs();
    content.push(json!({
        "type": "text",
        "text": if inputs.is_empty() {
            format!("Now write the skill with {WRITE_TOOL}. The person marked no input.")
        } else {
            format!(
                "Now write the skill with {WRITE_TOOL}. Its inputs: {}.",
                inputs.join(", ")
            )
        },
    }));
    json!({
        "model": model,
        "max_tokens": MAX_TOKENS,
        "system": system(&demo.target, about),
        "tools": [{
            "name": WRITE_TOOL,
            "description": "Writes the skill the person demonstrated, for them to read, edit and save.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "name": {"type": "string", "description": "Lowercase words joined by hyphens: ^[a-z0-9][a-z0-9-]{0,62}$"},
                    "description": {"type": "string", "description": format!("What it does, in one line of at most {MAX_DESCRIPTION} characters")},
                    "instructions": {"type": "string", "description": "How to do it, in Markdown: numbered steps"},
                    "inputs": {"type": "array", "items": {"type": "string"}, "description": "The inputs' names: ^[a-z][a-z0-9_]{0,31}$"},
                },
                "required": ["name", "description", "instructions", "inputs"],
            },
        }],
        "messages": [{"role": "user", "content": content}],
    })
}

/// The draft in a Messages API answer, made fit for `skill_put`; or why there is none.
pub(crate) fn draft_of(answer: &Value, demo: &Demonstration) -> Result<Value, String> {
    let blocks = answer
        .get("content")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let call = blocks.iter().find(|b| {
        b.get("type").and_then(Value::as_str) == Some("tool_use")
            && b.get("name").and_then(Value::as_str) == Some(WRITE_TOOL)
    });
    let Some(input) = call.and_then(|c| c.get("input")).and_then(Value::as_object) else {
        let words: String = blocks
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        let words: String = words.split_whitespace().collect::<Vec<_>>().join(" ");
        return Err(
            if answer.get("stop_reason").and_then(Value::as_str) == Some("max_tokens") {
                "The model's answer was cut off at its limit before it wrote the skill.".into()
            } else if words.is_empty() {
                "The model answered without writing a skill.".into()
            } else {
                format!(
                    "The model answered without writing a skill: {}",
                    clipped(&words, 300)
                )
            },
        );
    };
    let text = |k: &str| input.get(k).and_then(Value::as_str).unwrap_or("").trim();
    let instructions = text("instructions");
    if instructions.is_empty() || instructions.contains('\0') {
        return Err("The model wrote a skill with no instructions.".into());
    }
    let instructions = clipped(instructions, MAX_INSTRUCTIONS);
    let mut description: String = text("description")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if description.is_empty() {
        description = format!("A task demonstrated on {}", demo.target);
    }
    let description = clipped(&description, MAX_DESCRIPTION);
    let mut inputs = demo.inputs();
    for name in input
        .get("inputs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if skills::valid_input(name)
            && !inputs.iter().any(|n| n == name)
            && inputs.len() < MAX_INPUTS
        {
            inputs.push(name.to_owned());
        }
    }
    Ok(json!({
        "name": name_of(text("name")),
        "description": description,
        "instructions": instructions,
        "inputs": inputs,
        "targets": [demo.target],
    }))
}

/// At most `most` characters of `text`: cut one shorter, with an ellipsis.
fn clipped(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(most - 1).collect();
    out.push('…');
    out
}

/// The model's name as a skill's: lowercase, other characters as hyphens, at most 63; or
/// [`FALLBACK_NAME`].
fn name_of(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.trim().chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let mut out: String = out.chars().take(63).collect();
    while out.ends_with('-') {
        out.pop();
    }
    if skills::check_name(&out).is_ok() {
        out
    } else {
        FALLBACK_NAME.to_owned()
    }
}

/// `POST /skill-drafts`: the draft, or why there is none; 400 for a body, target or provider
/// that is wrong.
pub(crate) async fn draft(
    state: &AppState,
    principal: &Principal,
    headers: &axum::http::HeaderMap,
    body: axum::body::Body,
) -> Result<Value, ApiError> {
    let doc = crate::admin_api::json_body_within(headers, body, MAX_BODY).await?;
    let demo = check(&doc).map_err(ApiError::fields)?;
    draft_of_demonstration(state, principal, demo).await
}

/// The draft of a checked demonstration, or why there is none; 400 for a target or provider the
/// caller may not use.
pub(crate) async fn draft_of_demonstration(
    state: &AppState,
    principal: &Principal,
    demo: Demonstration,
) -> Result<Value, ApiError> {
    let (who, wanted) = (principal.clone(), demo.target.clone());
    let target = state
        .db
        .run(move |s| s.usable_target(&who, &wanted))
        .await
        .map_err(ApiError::store_failed)?
        .ok_or_else(|| {
            ApiError::fields(vec![body_error(
                "/target",
                format!("no target {} that you may use", demo.target),
            )])
        })?;
    let provider = crate::providers_api::chosen(state, principal, demo.provider.as_deref()).await?;
    let about = crate::runs::about(target.kind, &target.tags);
    let body = request(&demo, &about, &provider.settings.model);
    let trouble = |why: String| json!({"draft": null, "trouble": why});
    let answer = match ask(state, &provider, &body).await {
        Ok(answer) => answer,
        Err(why) => return Ok(trouble(why)),
    };
    let steps = demo.steps.len();
    Ok(match draft_of(&answer, &demo) {
        Ok(draft) => {
            tracing::info!(by = %principal.id(), provider = %provider.name, target = %demo.target, steps, "skill drafted");
            json!({"draft": draft, "trouble": null})
        }
        Err(why) => trouble(why),
    })
}

/// The Messages API request `body` as `wire` speaks it, with the path it is sent to. A draft asks
/// once, so no cache's prefix is at stake: every screen of the demonstration is sent, on each wire.
fn translated(wire: Wire, body: &Value) -> Result<(&'static str, Value), String> {
    Ok(match wire {
        Wire::Messages => ("/v1/messages", body.clone()),
        Wire::Responses => (
            crate::runner::openai::PATH,
            crate::runner::openai::request_every_screen(body)?,
        ),
        Wire::Interactions => (
            crate::runner::gemini::PATH,
            crate::runner::gemini::request_every_screen(body)?,
        ),
    })
}

/// Sends the Messages API request `body` to `provider`, as its kind speaks: its answer as the
/// Messages API's, or why none came, in words for the person.
async fn ask(
    state: &AppState,
    provider: &salsa_control::providers::Provider,
    body: &Value,
) -> Result<Value, String> {
    let named = &provider.name;
    let wire = Wire::of(&provider.settings.kind).ok_or_else(|| {
        format!(
            "Salsa can't draft a skill with a provider of kind {}.",
            provider.settings.kind
        )
    })?;
    let (path, sent) = translated(wire, body)?;
    let key = match state.keys.provider_key(named).await {
        Ok(Some(key)) => key,
        Ok(None) => return Err(format!("The provider {named} has no key.")),
        Err(e) => return Err(format!("The provider {named}'s key couldn't be read: {e}")),
    };
    let Some(egress) = state.runs.egress.clone() else {
        return Err("This server has no egress to providers.".into());
    };
    let request = provider::Request {
        path: path.to_owned(),
        betas: Vec::new(),
        body: serde_json::to_vec(&sent).map_err(|e| e.to_string())?,
        content_type: provider::JSON.into(),
    };
    let user_agent = format!("salsa/{}", state.config.server_version);
    let sent = provider::send(egress.as_ref(), provider, &key, request, &user_agent).await;
    drop(key);
    let answer = sent.map_err(|t| format!("The provider {named} couldn't answer: {}.", t.why))?;
    if !(200..300).contains(&answer.status) {
        tracing::warn!(provider = %named, status = answer.status, "a skill's draft was refused");
        return Err(format!(
            "The provider {named} answered {}{}.",
            answer.status,
            crate::runs::error_words(&answer.body)
        ));
    }
    let value: Value = serde_json::from_slice(&answer.body)
        .map_err(|_| format!("The provider {named}'s answer isn't JSON."))?;
    match wire {
        Wire::Messages => Ok(value),
        Wire::Responses => crate::runner::openai::answer(&value),
        Wire::Interactions => crate::runner::gemini::answer(&value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2 × 1 PNG, as base64.
    fn png(w: u32, h: u32) -> String {
        let mut bytes = PNG_MAGIC.to_vec();
        bytes.extend_from_slice(&13u32.to_be_bytes());
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&w.to_be_bytes());
        bytes.extend_from_slice(&h.to_be_bytes());
        bytes.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
        STANDARD.encode(bytes)
    }

    fn body(steps: Value) -> Value {
        json!({"target": "dev-vnc", "provider": "fake", "steps": steps, "end": png(800, 600)})
    }

    fn names(errors: &[FieldError]) -> Vec<String> {
        errors.iter().map(|e| e.name.clone()).collect()
    }

    #[test]
    fn a_demonstration_is_checked_step_by_step() {
        let s = png(800, 600);
        let demo = check(&body(json!([
            {"action": "click", "x": 400, "y": 300, "screen": s},
            {"action": "type", "text": "nginx", "input": "service", "screen": s},
            {"action": "type", "text": "  ", "screen": s},
            {"action": "key", "keys": "Return", "screen": s},
            {"action": "drag", "x": 1, "y": 2, "to_x": 3, "to_y": 4, "screen": s},
        ])))
        .unwrap();
        assert_eq!(demo.target, "dev-vnc");
        assert_eq!(demo.provider.as_deref(), Some("fake"));
        assert_eq!(demo.steps.len(), 5);
        assert_eq!(demo.steps[0].act, Act::Click { x: 400, y: 300 });
        assert_eq!(demo.inputs(), ["service"]);

        let errors = check(&body(json!([
            {"action": "click", "x": 800, "y": 3, "screen": s},
            {"action": "fly", "screen": s},
            {"action": "type", "text": "a", "input": "Bad", "screen": s},
            {"action": "key", "keys": "ctrl l", "screen": s},
            {"action": "click", "x": 1, "y": 1, "screen": "bm90IGEgcG5n"},
            {"action": "click", "x": 1, "y": 1, "input": "x", "screen": s},
            {"action": "type", "text": "one", "input": "word", "screen": s},
            {"action": "type", "text": "two", "input": "word", "screen": s},
            {"action": "click", "x": 1, "y": 1, "screen": s, "extra": 1},
        ])))
        .unwrap_err();
        assert_eq!(
            names(&errors),
            [
                "/steps/0/x",
                "/steps/1/action",
                "/steps/2/input",
                "/steps/3/keys",
                "/steps/4/screen",
                "/steps/5/input",
                "/steps/8/extra",
                "/steps/7/input",
            ]
        );

        let errors = check(&json!({"steps": [], "bogus": 1})).unwrap_err();
        assert_eq!(names(&errors), ["/bogus", "/target", "/steps"]);
        let many: Vec<Value> = (0..=MAX_STEPS)
            .map(|_| json!({"action": "key", "keys": "a", "screen": png(2, 1)}))
            .collect();
        assert_eq!(names(&check(&body(json!(many))).unwrap_err()), ["/steps"]);
    }

    #[test]
    fn the_model_is_shown_each_step_with_its_screen_and_told_the_inputs() {
        let s = png(800, 600);
        let demo = check(&body(json!([
            {"action": "click", "x": 400, "y": 300, "screen": s},
            {"action": "type", "text": "nginx", "input": "service", "screen": s},
            {"action": "key", "keys": "Return", "screen": s},
        ])))
        .unwrap();
        let sent = request(&demo, "a desktop, over VNC", "claude-opus-5-5");
        assert_eq!(sent["model"], "claude-opus-5-5");
        assert_eq!(sent["tools"][0]["name"], WRITE_TOOL);
        assert!(
            sent["system"]
                .as_str()
                .unwrap()
                .contains("dev-vnc (a desktop, over VNC)")
        );
        let content = sent["messages"][0]["content"].as_array().unwrap();
        let texts: Vec<&str> = content.iter().filter_map(|b| b["text"].as_str()).collect();
        assert_eq!(texts[1], "Step 1: Clicked at (400, 300).");
        assert!(texts[2].starts_with("Step 2: Typed the input `service`: this time \"nginx\"."));
        assert_eq!(texts[3], "Step 3: Pressed Return.");
        assert_eq!(
            texts.last().unwrap(),
            &"Now write the skill with write_skill. Its inputs: service."
        );
        // Each step's screen and the last: four images.
        assert_eq!(content.iter().filter(|b| b["type"] == "image").count(), 4);
    }

    #[test]
    fn every_screen_of_the_longest_demonstration_is_sent_on_each_wire() {
        // Each step's screen is a PNG of its own, and the end's another.
        let screens: Vec<String> = (1..=MAX_STEPS as u32 + 1).map(|w| png(w, 1)).collect();
        let steps: Vec<Value> = screens[..MAX_STEPS]
            .iter()
            .map(|s| json!({"action": "key", "keys": "a", "screen": s}))
            .collect();
        let mut doc = body(json!(steps));
        doc["end"] = json!(screens[MAX_STEPS]);
        let demo = check(&doc).unwrap();
        let body = request(&demo, "a desktop, over VNC", "a-model");

        /// The demonstration's screens `v` holds, in its order, and any of its strings that stands
        /// for a screen that isn't there.
        fn walk(v: &Value, screens: &[String], out: &mut Vec<String>, stand_ins: &mut Vec<String>) {
            match v {
                Value::String(s) => {
                    let png = s.strip_prefix("data:image/png;base64,").unwrap_or(s);
                    if screens.iter().any(|x| x == png) {
                        out.push(png.to_owned());
                    } else if png == crate::runner::openai::BLANK_PNG
                        || s.contains(crate::runner::openai::SCREEN_LEFT_OUT)
                    {
                        stand_ins.push(s.clone());
                    }
                }
                Value::Array(list) => list.iter().for_each(|v| walk(v, screens, out, stand_ins)),
                Value::Object(map) => map.values().for_each(|v| walk(v, screens, out, stand_ins)),
                _ => {}
            }
        }
        for wire in [Wire::Messages, Wire::Responses, Wire::Interactions] {
            let (_, sent) = translated(wire, &body).unwrap();
            let (mut out, mut stand_ins) = (Vec::new(), Vec::new());
            walk(&sent, &screens, &mut out, &mut stand_ins);
            assert_eq!(out, screens, "{wire:?}: every screen, in order");
            assert!(stand_ins.is_empty(), "{wire:?}: {stand_ins:?}");
        }
    }

    #[test]
    fn the_draft_is_made_fit_for_skill_put() {
        let s = png(8, 6);
        let demo = check(&body(json!([
            {"action": "type", "text": "nginx", "input": "service", "screen": s},
        ])))
        .unwrap();
        let answer = json!({"stop_reason": "tool_use", "content": [
            {"type": "text", "text": "Here it is."},
            {"type": "tool_use", "id": "t", "name": WRITE_TOOL, "input": {
                "name": "Restart the Service!", "description": "Restarts\na service",
                "instructions": "1. Type the input `service`.", "inputs": ["region", "Bad", "service"],
            }},
        ]});
        let draft = draft_of(&answer, &demo).unwrap();
        assert_eq!(
            draft,
            json!({
                "name": "restart-the-service", "description": "Restarts a service",
                "instructions": "1. Type the input `service`.", "inputs": ["service", "region"],
                "targets": ["dev-vnc"],
            })
        );
        let worded = json!({"stop_reason": "end_turn", "content": [{"type": "text", "text": "I can't\nsee it."}]});
        assert_eq!(
            draft_of(&worded, &demo).unwrap_err(),
            "The model answered without writing a skill: I can't see it."
        );
        let cut = json!({"stop_reason": "max_tokens", "content": []});
        assert!(draft_of(&cut, &demo).unwrap_err().contains("cut off"));
        let empty = json!({"stop_reason": "tool_use", "content": [
            {"type": "tool_use", "id": "t", "name": WRITE_TOOL, "input": {"name": "", "instructions": " "}},
        ]});
        assert_eq!(
            draft_of(&empty, &demo).unwrap_err(),
            "The model wrote a skill with no instructions."
        );
        assert_eq!(name_of("--"), FALLBACK_NAME);
        assert_eq!(name_of(&"a".repeat(80)).len(), 63);
    }
}
