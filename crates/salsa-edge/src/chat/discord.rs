//! Discord: Salsa's bot as a Discord application's.
//!
//! - **The application** is one an admin makes in Discord's developer portal, its bot in a server
//!   its people are in, and its Interactions Endpoint URL `PUBLIC_URL/discord/interactions`
//!   ([`interactions`]). `[discord]` holds its id, its public key and its bot's token. Everything
//!   it sends is a call of Discord's API (v10) with `Authorization: Bot TOKEN`, through the
//!   dialer ([`super::fetch`]).
//! - **What comes in** is checked as Discord says ([`verify`]): `X-Signature-Ed25519`, the
//!   application's key's signature of `X-Signature-Timestamp` and the body, the timestamp within
//!   five minutes. Anything else is 401. Discord takes the answer in the response itself, so the
//!   bot answers there: a `PING` its `PONG`, a command or a button a message.
//! - **Linking:** Discord sends a bot no direct message over HTTP, so linking is the
//!   application's `/link` command, with the code, run in a direct message with the bot. Salsa
//!   registers the command (`PUT /applications/{id}/commands`) the first time a person asks for a
//!   code. The link keeps their id, name and that direct-message channel.
//! - **Notified there:** an embed with the note's heading and words (Markdown escaped), what is held
//!   in a code block, and Confirm, Decline (whose `custom_id`s name the confirmation), Open in
//!   Salsa and Stop run buttons. A run that waits for a reply has Reply, which opens a form (a
//!   modal) whose answer is the reply: a bot hears no direct message over HTTP. No
//!   message mentions anyone (`allowed_mentions` empty).

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use salsa_control::chats::ChatLink;
use serde_json::{Value, json};

use super::{Chat, MAX_HELD, Offer, Request, cut};
use crate::AppState;
use crate::config::Discord as Config;
use crate::notify::Note;

/// Discord's API.
pub(crate) const API: &str = "https://discord.com";
/// The longest URL a link button takes, in bytes.
const MAX_BUTTON_URL: usize = 512;
/// What Discord's `/link` command is.
pub(crate) const COMMAND: &str = "link";

/// The heads of the `custom_id`s of a run's buttons, before its id.
const REPLY: &str = "salsa:reply:";
const STOP: &str = "salsa:stop:";

fn config(state: &AppState) -> Result<&Config, String> {
    state
        .config
        .targets
        .discord
        .as_ref()
        .ok_or_else(|| "this server has no Discord bot".to_owned())
}

/// Checks Discord's signature on `body` with the application's `key`, at `now` (Unix seconds).
pub(crate) fn verify(
    key: &[u8; 32],
    timestamp: Option<&str>,
    signature: Option<&str>,
    body: &[u8],
    now: i64,
) -> Result<(), String> {
    let timestamp = timestamp.ok_or("no X-Signature-Timestamp")?;
    let at: i64 = timestamp
        .parse()
        .map_err(|_| "X-Signature-Timestamp isn't a number")?;
    if (now - at).abs() > super::SKEW_S {
        return Err(format!("signed at {at}, not within five minutes of {now}"));
    }
    let signature = signature
        .filter(|s| s.len() == 128)
        .and_then(|s| {
            Some([
                crate::config::hex32(&s[..64])?,
                crate::config::hex32(&s[64..])?,
            ])
        })
        .ok_or("no Ed25519 signature")?
        .concat();
    let mut signed = timestamp.as_bytes().to_vec();
    signed.extend_from_slice(body);
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(&signed, &signature)
        .map_err(|_| "the signature doesn't match".into())
}

/// An API path's URL: discord.com's, or the stand-in's.
fn api_url(config: &Config, path: &str) -> String {
    let origin = config
        .api
        .as_ref()
        .map_or_else(|| API.to_owned(), crate::config::PushService::origin);
    format!("{origin}/api/v10{path}")
}

/// Calls the API: `method` on `path`, with the bot's token.
async fn call(
    state: &AppState,
    method: &'static str,
    path: &str,
    body: &Value,
) -> Result<Value, String> {
    let config = config(state)?;
    let Some(token) = &config.bot_token else {
        return Err("the bot's token wasn't read".into());
    };
    let token = std::str::from_utf8(token.0.expose())
        .map_err(|_| "the bot's token isn't UTF-8".to_owned())?;
    let url = api_url(config, path);
    let (status, answer) = super::fetch(
        state,
        config.api.as_ref(),
        Request {
            method,
            url: &url,
            content_type: Some("application/json"),
            authorization: Some(format!("Bot {token}")),
            body: serde_json::to_vec(body).unwrap_or_default(),
        },
    )
    .await?;
    let answer: Value = serde_json::from_slice(&answer).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        let why = answer["message"].as_str().unwrap_or("no reason given");
        return Err(format!("Discord answered {status}: {why}"));
    }
    Ok(answer)
}

/// Registers the application's `/link` command, once a process: in a direct message with the bot
/// (and, to say where it links, in a server).
pub(crate) async fn register(state: &AppState) {
    let Ok(config) = config(state) else {
        return;
    };
    let mut done = state.chats.discord_command.lock().await;
    if *done {
        return;
    }
    let commands = json!([{
        "name": COMMAND,
        "type": 1,
        "description": "Link your Discord account to Salsa, with the code Salsa's Preferences shows",
        "options": [{"type": 3, "name": "code", "description": "The code from Salsa's Preferences", "required": true}],
        "contexts": [0, 1],
    }]);
    let path = format!("/applications/{}/commands", config.application_id);
    match call(state, "PUT", &path, &commands).await {
        Ok(_) => {
            *done = true;
            tracing::info!("discord: the /link command is registered");
        }
        Err(e) => tracing::warn!("discord: registering the /link command: {e}"),
    }
}

/// `text` as Discord shows it as it is: each Markdown mark escaped.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(
            c,
            '\\' | '*'
                | '_'
                | '~'
                | '`'
                | '|'
                | '>'
                | '<'
                | '#'
                | '-'
                | '['
                | ']'
                | '('
                | ')'
                | '@'
                | ':'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `text` in a code block, which Discord shows as it is: a fence inside broken.
pub(crate) fn code_block(text: &str) -> String {
    format!("```\n{}\n```", text.replace("```", "`\u{200b}``"))
}

/// A button that opens `url`, if Discord takes one that long.
fn open(label: &str, url: &str) -> Option<Value> {
    (url.len() <= MAX_BUTTON_URL)
        .then(|| json!({"type": 2, "style": 5, "label": label, "url": url}))
}

/// A message: `embed` and its buttons, mentioning no one.
fn message(embed: Value, buttons: Vec<Value>) -> Value {
    let mut m = json!({"embeds": [embed], "allowed_mentions": {"parse": []}});
    if !buttons.is_empty() {
        m["components"] = json!([{"type": 1, "components": buttons}]);
    }
    m
}

/// The message of `note`, which `public` (Salsa's URL) opens; a held confirmation's says what is
/// held and can be decided.
pub(crate) fn note_message(note: &Note, public: &str, offer: &Offer) -> Value {
    let mut description = escape(&note.body);
    let mut buttons = Vec::new();
    if let Some(said) = &offer.said {
        description.push('\n');
        description.push_str(&code_block(said));
    }
    if let Some(what) = &offer.held {
        description.push('\n');
        description.push_str(&code_block(&cut(what, MAX_HELD)));
    }
    if offer.cut && !offer.withheld {
        description.push('\n');
        description.push_str(&escape(super::CUT));
    }
    if offer.withheld {
        description.push('\n');
        description.push_str(&escape(super::WITHHELD));
    }
    if let Some(approval) = &offer.decides {
        if !offer.cut {
            buttons.push(json!({"type": 2, "style": 3, "label": "Confirm", "custom_id": format!("salsa:confirm:{approval}")}));
        }
        buttons.push(json!({"type": 2, "style": 4, "label": "Decline", "custom_id": format!("salsa:decline:{approval}")}));
    }
    if let Some(question) = &offer.reply {
        buttons.push(
            json!({"type": 2, "style": 1, "label": "Reply", "custom_id": format!("{REPLY}{question}")}),
        );
    }
    let url = format!("{public}{}", note.url);
    match open("Open in Salsa", &url) {
        Some(b) => buttons.push(b),
        None => description.push_str(&format!("\n{url}")),
    }
    if let Some(run) = &offer.run {
        buttons.push(json!({"type": 2, "style": 2, "label": "Stop run", "custom_id": format!("{STOP}{run}")}));
    }
    message(
        json!({"title": cut(&note.title, 250), "description": description}),
        buttons,
    )
}

/// The message of a run's message: who sent it, the agent's words, and its link.
pub(crate) fn message_message(sender: &str, text: &str, link: Option<&str>) -> Value {
    let mut description = code_block(text);
    let mut buttons = Vec::new();
    if let Some(link) = link {
        match open("Open the link", link) {
            Some(b) => buttons.push(b),
            None => description.push_str(&format!("\nThe link: {link}")),
        }
    }
    message(
        json!({
            "title": cut(&super::message_title(sender), 250),
            "description": description,
            "footer": {"text": super::MESSAGE_FOOTER},
        }),
        buttons,
    )
}

/// Posts `message` to `channel`.
async fn post(state: &AppState, channel: &str, message: &Value) -> Result<(), String> {
    let path = format!("/channels/{}/messages", crate::notify::segment(channel));
    call(state, "POST", &path, message).await.map(drop)
}

/// Sends `note` to `link`'s direct messages with the bot.
pub(crate) async fn send_note(
    state: &AppState,
    link: &ChatLink,
    note: &Note,
    offer: &Offer,
) -> Result<(), String> {
    post(
        state,
        &link.channel,
        &note_message(note, state.public_url(), offer),
    )
    .await
}

/// Sends a run's message to `link`'s direct messages with the bot.
pub(crate) async fn send_message(
    state: &AppState,
    link: &ChatLink,
    sender: &str,
    text: &str,
    url: Option<&str>,
) -> Result<(), String> {
    post(state, &link.channel, &message_message(sender, text, url)).await
}

/// An interaction's answer: a message for the one who acted alone.
fn reply(text: &str) -> Value {
    json!({"type": 4, "data": {"content": text, "flags": 64, "allowed_mentions": {"parse": []}}})
}

/// The `custom_id` of the button pressed or the form sent.
fn custom_id(interaction: &Value) -> &str {
    interaction["data"]["custom_id"]
        .as_str()
        .unwrap_or_default()
}

/// The form a Reply button opens (a modal), whose `custom_id` is the button's: it names the question.
fn reply_form(custom: &str) -> Value {
    json!({"type": 9, "data": {
        "custom_id": custom,
        "title": "Reply to the agent",
        "components": [{"type": 1, "components": [{
            "type": 4,
            "custom_id": "text",
            "style": 2,
            "label": "Your reply",
            "max_length": crate::runs::MAX_MESSAGE,
            "required": true,
        }]}],
    }})
}

/// `POST /discord/interactions`: the application's interactions. 404 with no `[discord]`; 401
/// unless [`verify`] passes; else the answer.
pub(crate) async fn interactions(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let Some(config) = state.config.targets.discord.clone() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(bytes) = axum::body::to_bytes(body, super::MAX_REQUEST).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    if let Err(why) = verify(
        &config.public_key,
        header("x-signature-timestamp"),
        header("x-signature-ed25519"),
        &bytes,
        salsa_control::store::now(),
    ) {
        tracing::warn!("discord: an interaction refused: {why}");
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(interaction) = serde_json::from_slice::<Value>(&bytes) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match answer(&state, &interaction).await {
        Some(answer) => axum::Json(answer).into_response(),
        None => StatusCode::BAD_REQUEST.into_response(),
    }
}

/// What the bot answers `interaction`, after doing what it asks.
pub(crate) async fn answer(state: &AppState, interaction: &Value) -> Option<Value> {
    // In a direct message the user is `user`; in a server, `member.user`.
    let user = if interaction["user"].is_object() {
        &interaction["user"]
    } else {
        &interaction["member"]["user"]
    };
    let direct = interaction.get("guild_id").is_none_or(Value::is_null);
    match interaction["type"].as_u64()? {
        1 => Some(json!({"type": 1})),
        2 if interaction["data"]["name"] == COMMAND => {
            if !direct {
                return Some(reply(
                    "Run /link in a direct message with me, not in a server: that is where I \
                     tell you what your Salsa runs need.",
                ));
            }
            let code = interaction["data"]["options"]
                .as_array()
                .and_then(|o| o.iter().find(|o| o["name"] == "code"))
                .and_then(|o| o["value"].as_str())
                .unwrap_or_default();
            let channel = interaction["channel_id"]
                .as_str()
                .or_else(|| interaction["channel"]["id"].as_str())
                .unwrap_or_default();
            Some(reply(&linked(state, user, channel, code).await))
        }
        // Reply opens the form its reply is written in, for whoever presses it: who they are is
        // checked when they send it. Its own person hears at once that the run has moved on.
        3 if custom_id(interaction).starts_with(REPLY) => {
            let custom = custom_id(interaction);
            let id = user["id"].as_str().unwrap_or_default();
            let late = super::link_of_user(state, Chat::Discord, id)
                .await
                .and_then(|l| super::late(state, &l.principal, custom.strip_prefix(REPLY)?));
            Some(late.map_or_else(|| reply_form(custom), |why| reply(&why)))
        }
        // A button, or that form sent.
        3 | 5 => Some(reply(&pressed(state, user, interaction).await)),
        _ => Some(reply(&super::welcome(state, Chat::Discord))),
    }
}

/// `/link CODE` from `user` in `channel` (their direct messages with the bot): links them to the
/// person the code was given to.
async fn linked(state: &AppState, user: &Value, channel: &str, code: &str) -> String {
    let Some(principal) = state.chats.discord.redeem(code) else {
        return super::NO_SUCH_CODE.into();
    };
    let name = [&user["global_name"], &user["username"]]
        .into_iter()
        .map(super::field)
        .find(|n| !n.is_empty())
        .unwrap_or_default();
    let link = ChatLink {
        principal,
        chat: Chat::Discord.as_str().into(),
        user_id: super::field(&user["id"]),
        workspace: String::new(),
        name,
        channel: super::field(&json!(channel)),
        linked_at: salsa_control::store::now(),
    };
    if link.user_id.is_empty() || link.channel.is_empty() {
        return "Discord didn't say who you are: try again in our direct messages.".into();
    }
    super::put_link(state, Chat::Discord, link).await
}

/// A Confirm or Decline button pressed: decides the presser's own pending confirmation.
async fn pressed(state: &AppState, user: &Value, interaction: &Value) -> String {
    let id = user["id"].as_str().unwrap_or_default();
    let Some(link) = super::link_of_user(state, Chat::Discord, id).await else {
        return format!(
            "Your Discord account isn't linked to Salsa, so I can't do that for you. {}",
            super::welcome(state, Chat::Discord)
        );
    };
    let custom = custom_id(interaction);
    if let Some(question) = custom.strip_prefix(REPLY) {
        let text = interaction["data"]["components"][0]["components"][0]["value"].as_str();
        return super::reply(state, &link.principal, question, text.unwrap_or_default());
    }
    if let Some(run) = custom.strip_prefix(STOP) {
        return super::stop(state, &link.principal, run);
    }
    let (confirm, approval) = if let Some(id) = custom.strip_prefix("salsa:confirm:") {
        (true, id)
    } else if let Some(id) = custom.strip_prefix("salsa:decline:") {
        (false, id)
    } else {
        return "That button decides nothing.".into();
    };
    super::decide(state, Chat::Discord, &link.principal, approval, confirm).await
}
