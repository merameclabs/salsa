//! Slack: Salsa's bot as a Slack app.
//!
//! - **The app** is one an admin makes in Slack, with a bot token (`chat:write`, `im:history`,
//!   `users:read`), its Messages tab on, the `message.im` event, and both its Events API's request
//!   URL and its interactivity's at `PUBLIC_URL/slack/events` ([`events`]). `[slack]` holds the bot
//!   token and the signing secret. Everything it sends is a Web API call (`chat.postMessage`,
//!   `users.info`) with the bot token, through the dialer ([`super::fetch`]).
//! - **What comes in** is checked as Slack says ([`verify`]): `X-Slack-Signature`, `v0=` and the
//!   HMAC-SHA256 under the signing secret of `v0:TIMESTAMP:BODY`, with `X-Slack-Request-Timestamp`
//!   within five minutes. Anything else is 401, and nothing of it is read. It answers 200 at once
//!   and handles the event in a task (Slack waits three seconds); a retry Slack sends because an
//!   answer was late is answered and dropped.
//! - **Linking:** the person sends `link CODE` to the bot in its Messages tab; the link keeps their
//!   user id, workspace, name (`users.info`) and that direct-message channel.
//! - **Notified there:** Block Kit: the note's heading and words as `plain_text`, what is held as
//!   a `rich_text` preformatted block (never mrkdwn), and Confirm, Decline, Open in Salsa and
//!   Stop run buttons. A button's `block_actions` decides the presser's own pending confirmation,
//!   or replies to (with the message's input field, in the payload's `state`) or stops their run.

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use salsa_control::chats::ChatLink;
use serde_json::{Value, json};

use super::{Chat, MAX_HELD, Offer, Request, cut};
use crate::AppState;
use crate::config::Slack as Config;
use crate::notify::Note;

/// Slack's Web API.
pub(crate) const API: &str = "https://slack.com";
/// A Confirm button's `action_id`; Decline's is [`DECLINE`].
pub(crate) const CONFIRM: &str = "salsa-confirm";
pub(crate) const DECLINE: &str = "salsa-decline";

/// The `action_id`s of a run's message, whose `value` names the run (Send reply's, its question
/// too), and its field's.
pub(crate) const REPLY: &str = "salsa-reply";
pub(crate) const REPLY_TEXT: &str = "salsa-reply-text";
pub(crate) const STOP: &str = "salsa-stop";

fn config(state: &AppState) -> Result<&Config, String> {
    state
        .config
        .targets
        .slack
        .as_ref()
        .ok_or_else(|| "this server has no Slack app".to_owned())
}

/// Checks Slack's signature on `body` (the module's "What comes in"), at `now` (Unix seconds).
pub(crate) fn verify(
    secret: &[u8],
    timestamp: Option<&str>,
    signature: Option<&str>,
    body: &[u8],
    now: i64,
) -> Result<(), String> {
    let timestamp = timestamp.ok_or("no X-Slack-Request-Timestamp")?;
    let at: i64 = timestamp
        .parse()
        .map_err(|_| "X-Slack-Request-Timestamp isn't a number")?;
    if (now - at).abs() > super::SKEW_S {
        return Err(format!("signed at {at}, not within five minutes of {now}"));
    }
    let signature = signature
        .and_then(|s| s.strip_prefix("v0="))
        .and_then(crate::config::hex32)
        .ok_or("no v0= signature")?;
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
    let mut signed = format!("v0:{timestamp}:").into_bytes();
    signed.extend_from_slice(body);
    ring::hmac::verify(&key, &signed, &signature).map_err(|_| "the signature doesn't match".into())
}

/// A Web API method's URL: slack.com's, or the stand-in's.
fn method_url(config: &Config, method: &str) -> String {
    let origin = config
        .api
        .as_ref()
        .map_or_else(|| API.to_owned(), crate::config::PushService::origin);
    format!("{origin}/api/{method}")
}

/// Calls the Web API's `method` with the bot token: its answer, once `ok`.
async fn call(
    state: &AppState,
    method: &str,
    query: &str,
    body: Option<&Value>,
) -> Result<Value, String> {
    let config = config(state)?;
    let Some(token) = &config.bot_token else {
        return Err("the bot's token wasn't read".into());
    };
    let token = std::str::from_utf8(token.0.expose())
        .map_err(|_| "the bot's token isn't UTF-8".to_owned())?;
    let mut url = method_url(config, method);
    if !query.is_empty() {
        url.push('?');
        url.push_str(query);
    }
    let (status, answer) = super::fetch(
        state,
        config.api.as_ref(),
        Request {
            method: if body.is_some() { "POST" } else { "GET" },
            url: &url,
            content_type: body.map(|_| "application/json; charset=utf-8"),
            authorization: Some(format!("Bearer {token}")),
            body: body
                .map(|b| serde_json::to_vec(b).unwrap_or_default())
                .unwrap_or_default(),
        },
    )
    .await?;
    let answer: Value = serde_json::from_slice(&answer).unwrap_or(Value::Null);
    if status != 200 {
        return Err(format!("Slack answered {status} to {method}"));
    }
    if answer["ok"] != true {
        let why = answer["error"].as_str().unwrap_or("no error named");
        return Err(format!("Slack refused {method}: {why}"));
    }
    Ok(answer)
}

/// Posts `text` (the notification's words) and `blocks` to `channel`.
async fn post(state: &AppState, channel: &str, text: &str, blocks: Value) -> Result<(), String> {
    let mut body = json!({
        "channel": channel,
        "text": escape(text),
        "unfurl_links": false,
        "unfurl_media": false,
    });
    if !blocks.is_null() {
        body["blocks"] = blocks;
    }
    call(state, "chat.postMessage", "", Some(&body))
        .await
        .map(drop)
}

/// `text` as Slack's message text shows it as it is: `&`, `<` and `>` escaped.
pub(crate) fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// What a person typed, as Slack's events have it: [`escape`]'s three characters back.
fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Text Slack shows as it is.
fn plain(text: &str) -> Value {
    json!({"type": "plain_text", "text": text, "emoji": false})
}

fn header(text: &str) -> Value {
    json!({"type": "header", "text": plain(&cut(text, 140))})
}

fn section(text: &str) -> Value {
    json!({"type": "section", "text": plain(&cut(text, 2900))})
}

/// Text in a preformatted block: monospace, never mrkdwn.
fn preformatted(text: &str) -> Value {
    json!({"type": "rich_text", "elements": [{
        "type": "rich_text_preformatted",
        "elements": [{"type": "text", "text": text}],
    }]})
}

fn button(text: &str) -> Value {
    json!({"type": "button", "text": plain(text)})
}

/// The blocks of `note`, which `public` (Salsa's URL) opens; a held confirmation's say what is
/// held and can be decided.
pub(crate) fn note_blocks(note: &Note, public: &str, offer: &Offer) -> Value {
    let mut blocks = vec![header(&note.title), section(&note.body)];
    let mut actions = Vec::new();
    let act = |title: &str, id: &str, value: &str, style: Option<&str>| {
        let mut b = button(title);
        b["action_id"] = json!(id);
        b["value"] = json!(value);
        if let Some(style) = style {
            b["style"] = json!(style);
        }
        b
    };
    if let Some(said) = &offer.said {
        blocks.push(preformatted(said));
    }
    if let Some(what) = &offer.held {
        blocks.push(preformatted(&cut(what, MAX_HELD)));
    }
    if offer.cut && !offer.withheld {
        blocks.push(section(super::CUT));
    }
    if offer.withheld {
        blocks.push(section(super::WITHHELD));
    }
    if let Some(approval) = &offer.decides {
        if !offer.cut {
            actions.push(act("Confirm", CONFIRM, approval, Some("primary")));
        }
        actions.push(act("Decline", DECLINE, approval, Some("danger")));
    }
    if let Some(question) = &offer.reply {
        blocks.push(json!({
            "type": "input",
            "block_id": REPLY,
            "label": plain("Your reply"),
            "element": {"type": "plain_text_input", "action_id": REPLY_TEXT, "multiline": true},
        }));
        actions.push(act("Send reply", REPLY, question, Some("primary")));
    }
    let mut open = button("Open in Salsa");
    open["action_id"] = json!("salsa-open");
    open["url"] = json!(format!("{public}{}", note.url));
    actions.push(open);
    if let Some(run) = &offer.run {
        actions.push(act("Stop run", STOP, run, None));
    }
    blocks.push(json!({"type": "actions", "elements": actions}));
    Value::Array(blocks)
}

/// The blocks of a run's message: who sent it, the agent's words, and its link.
pub(crate) fn message_blocks(sender: &str, text: &str, link: Option<&str>) -> Value {
    let mut blocks = vec![
        header(&super::message_title(sender)),
        section(text),
        json!({"type": "context", "elements": [plain(super::MESSAGE_FOOTER)]}),
    ];
    if let Some(link) = link {
        let mut open = button("Open the link");
        open["action_id"] = json!("salsa-link");
        open["url"] = json!(link);
        blocks.push(json!({"type": "actions", "elements": [open]}));
    }
    Value::Array(blocks)
}

/// Sends `note` to `link`'s direct messages with the bot.
pub(crate) async fn send_note(
    state: &AppState,
    link: &ChatLink,
    note: &Note,
    offer: &Offer,
) -> Result<(), String> {
    let blocks = note_blocks(note, state.public_url(), offer);
    post(state, &link.channel, &note.title, blocks).await
}

/// Sends a run's message to `link`'s direct messages with the bot.
pub(crate) async fn send_message(
    state: &AppState,
    link: &ChatLink,
    sender: &str,
    text: &str,
    url: Option<&str>,
) -> Result<(), String> {
    let blocks = message_blocks(sender, text, url);
    post(state, &link.channel, &super::message_title(sender), blocks).await
}

/// `POST /slack/events`: the app's Events API and interactivity. 404 with no `[slack]`; 401
/// unless [`verify`] passes; a URL verification's challenge answered; else 200 at once, the event
/// or the button handled after.
pub(crate) async fn events(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let Some(config) = state.config.targets.slack.clone() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(bytes) = axum::body::to_bytes(body, super::MAX_REQUEST).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let Some(secret) = &config.signing_secret else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if let Err(why) = verify(
        secret.0.expose(),
        header("x-slack-request-timestamp"),
        header("x-slack-signature"),
        &bytes,
        salsa_control::store::now(),
    ) {
        tracing::warn!("slack: a request refused: {why}");
        return StatusCode::UNAUTHORIZED.into_response();
    }
    // Interactivity is a form whose `payload` is JSON; the Events API is JSON.
    let form =
        header("content-type").is_some_and(|t| t.starts_with("application/x-www-form-urlencoded"));
    let body: Value = if form {
        url::form_urlencoded::parse(&bytes)
            .find(|(k, _)| k == "payload")
            .and_then(|(_, v)| serde_json::from_str(&v).ok())
            .unwrap_or(Value::Null)
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    if body.is_null() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if body["type"] == "url_verification" {
        return axum::Json(json!({"challenge": body["challenge"]})).into_response();
    }
    if header("x-slack-retry-num").is_some() {
        // Answered once already, late: handled then.
        return StatusCode::OK.into_response();
    }
    let handled = state.clone();
    state.tracker.spawn(async move {
        if let Some((channel, reply)) = answer(&handled, &body).await
            && let Err(e) = post(&handled, &channel, &reply, Value::Null).await
        {
            tracing::warn!("slack: the bot's answer wasn't sent: {e}");
        }
    });
    StatusCode::OK.into_response()
}

/// What the bot says to `body` (an event or a button), and where, after doing what it asks.
pub(crate) async fn answer(state: &AppState, body: &Value) -> Option<(String, String)> {
    match body["type"].as_str()? {
        "block_actions" => {
            // A link's button opens it, and Slack tells of it too: nothing to say.
            let action = body["actions"][0]["action_id"].as_str()?;
            if ![CONFIRM, DECLINE, REPLY, STOP].contains(&action) {
                return None;
            }
            let channel = body["channel"]["id"].as_str()?.to_owned();
            Some((channel, pressed(state, body).await))
        }
        "event_callback" => {
            let event = &body["event"];
            // A person's message in their direct messages with the bot: none of a bot's, and no
            // edit or join.
            if event["type"] != "message"
                || event["channel_type"] != "im"
                || event.get("bot_id").is_some()
                || event.get("subtype").is_some()
            {
                return None;
            }
            let user = event["user"].as_str()?;
            let channel = event["channel"].as_str()?.to_owned();
            let text = event["text"].as_str().unwrap_or_default().trim();
            let words: Vec<&str> = text.split_whitespace().collect();
            let reply = match words.as_slice() {
                [link, code] if link.eq_ignore_ascii_case("link") => {
                    let team = body["team_id"].as_str().unwrap_or_default();
                    linked(state, user, team, &channel, code).await
                }
                _ => match super::link_of_user(state, Chat::Slack, user).await {
                    Some(link) => super::wrote(state, &link.principal, &unescape(text)).await,
                    None => super::welcome(state, Chat::Slack),
                },
            };
            Some((channel, reply))
        }
        _ => None,
    }
}

/// `link CODE` from `user` of `team`, in `channel`: links them to the person the code was given to.
async fn linked(state: &AppState, user: &str, team: &str, channel: &str, code: &str) -> String {
    let Some(principal) = state.chats.slack.redeem(code) else {
        return super::NO_SUCH_CODE.into();
    };
    // The name Slack shows for them, if it says.
    let name = match call(
        state,
        "users.info",
        &format!("user={}", crate::notify::segment(user)),
        None,
    )
    .await
    {
        Ok(info) => {
            let u = &info["user"];
            [&u["profile"]["display_name"], &u["real_name"], &u["name"]]
                .into_iter()
                .map(super::field)
                .find(|n| !n.is_empty())
                .unwrap_or_else(|| user.to_owned())
        }
        Err(e) => {
            tracing::warn!("slack: users.info: {e}");
            user.to_owned()
        }
    };
    let link = ChatLink {
        principal,
        chat: Chat::Slack.as_str().into(),
        user_id: super::field(&json!(user)),
        workspace: super::field(&json!(team)),
        name,
        channel: super::field(&json!(channel)),
        linked_at: salsa_control::store::now(),
    };
    if link.user_id.is_empty() || link.channel.is_empty() {
        return "Slack didn't say who you are: try again from our messages.".into();
    }
    super::put_link(state, Chat::Slack, link).await
}

/// A Confirm or Decline button pressed: decides the presser's own pending confirmation.
async fn pressed(state: &AppState, body: &Value) -> String {
    let user = body["user"]["id"].as_str().unwrap_or_default();
    let link = super::link_of_user(state, Chat::Slack, user)
        .await
        .filter(|l| {
            l.workspace.is_empty() || body["team"]["id"].as_str().is_none_or(|t| t == l.workspace)
        });
    let Some(link) = link else {
        return format!(
            "Your Slack account isn't linked to Salsa, so I can't do that for you. {}",
            super::welcome(state, Chat::Slack)
        );
    };
    let action = &body["actions"][0];
    let id = action["value"].as_str().unwrap_or_default();
    let confirm = match action["action_id"].as_str() {
        Some(CONFIRM) => true,
        Some(DECLINE) => false,
        Some(REPLY) => {
            let text = body["state"]["values"][REPLY][REPLY_TEXT]["value"].as_str();
            return super::reply(state, &link.principal, id, text.unwrap_or_default());
        }
        Some(STOP) => return super::stop(state, &link.principal, id),
        _ => return "That button decides nothing.".into(),
    };
    super::decide(state, Chat::Slack, &link.principal, id, confirm).await
}
