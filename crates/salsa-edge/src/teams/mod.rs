//! Microsoft Teams: Salsa's bot, through which a person hears what their runs
//! need where they already are, confirms a held action there, and a run messages a person.
//!
//! - **The bot** is an Azure Bot an admin registers, with `[teams]`'s app id and client secret,
//!   and `PUBLIC_URL/teams/messages` as its messaging endpoint ([`messages`]). Everything it sends
//!   goes to the Bot Framework's connector: an activity POSTed to the conversation's service URL,
//!   with a token Entra gives the bot for its client secret ([`Teams::token`], kept until it is
//!   five minutes from its end). Every connection is the dialer's ([`crate::oauth::cimd::Egress::chat`]): the stand-in
//!   `[teams] bot_framework` names (tests) as a provider is, any other host on a public address
//!   alone. TLS (the web PKI's roots) and HTTP/1.1 run here, one request per connection.
//! - **What comes in** is checked as the Bot Framework says a bot must ([`Teams::verify`]): a
//!   bearer JWT, RS256, signed by a key the Bot Framework's OpenID document lists (kept a day, and
//!   read again for a key it doesn't know, at most every five minutes), endorsed for the
//!   activity's channel when the key says, from `https://api.botframework.com`, for the bot's app
//!   id, in its time (five minutes' skew), and naming the activity's service URL. Anything else is
//!   401, and nothing of it is read.
//! - **Linking** a person's Teams account ([`salsa_control::teams`]): Preferences gives the
//!   signed-in person a code ([`crate::chat::Codes::code`]: eight letters and digits, ten minutes, one at a time),
//!   which they send to the bot from Teams in their chat with it, `link CODE`. Only someone signed in
//!   to both can link the two: a link sent by someone else's bot chat links no one. `chat.linked`
//!   and `chat.unlinked` are audited.
//! - **Notified there** ([`notify`]): each of a person's notifications ([`crate::notify`]) goes to
//!   their chat with the bot too, as a card with the run's name, what it needs and a button that
//!   opens it in Salsa. A held confirmation's card says what is held (the action and its command,
//!   cut), and has Confirm and Decline ([`card_of`]), which come back as the card's submit: the
//!   linked person's own pending confirmation is decided (`via` `teams`, audited as the page's
//!   is), and the bot says so.
//! - **A run messages a person** ([`message`]): `message_person`, a runner's tool, which the
//!   policy decides as `person.message` (the built-in holds it for the run's person), sends a
//!   card to a Salsa user who linked Teams: the agent's words, as text that is never markup,
//!   and its link as a button. `person.messaged` is audited (to whom, and the length).
//! - **Someone who isn't a Salsa user**: an address `[teams]
//!   other_recipients` allows (by itself or its domain) is found in the tenant's directory by
//!   Microsoft Graph ([`find`]: `GET /v1.0/users` by `mail` or `userPrincipalName`, with a token
//!   for Graph's scope, which needs the bot's app `User.Read.All`), before anything is held. Once
//!   the message is confirmed, the bot opens its chat with them ([`open_chat`]: the Bot
//!   Framework's `createConversation`, with their Entra object id, which needs the bot's Teams
//!   app installed for them) and sends the same card there. Anyone else is refused before the
//!   policy is asked.
//! - **Untrusted text** (an agent's words, a held command) goes in a card's `TextRun`, which Teams
//!   shows as it is: never Markdown, so it can't make a link look like Salsa's.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hyper::header::AUTHORIZATION;
use salsa_control::audit::Event;
use salsa_control::shared::Shared;
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::AppState;
use crate::api::{ApiError, Code};
use crate::chat::{Chat, Codes, MAX_HELD, Offer, Request, SKEW_S, Url, cut};
use crate::config::Teams as Config;
use crate::notify::{Kind, Note};

/// The chat's name, in audit entries and `via`.
pub(crate) const CHAT: &str = "teams";
/// Where the Bot Framework's tokens come from: their `iss`.
pub(crate) const ISSUER: &str = "https://api.botframework.com";
/// The Bot Framework's OpenID document, which lists its signing keys.
pub(crate) const OPENID: &str = "https://login.botframework.com/v1/.well-known/openidconfiguration";
/// Entra's host, which gives the bot its token.
pub(crate) const LOGIN: &str = "https://login.microsoftonline.com";
/// The scope of the bot's token.
pub(crate) const SCOPE: &str = "https://api.botframework.com/.default";
/// Microsoft Graph, where the tenant's people are found by their email.
pub(crate) const GRAPH: &str = "https://graph.microsoft.com";
/// The scope of the bot's token for Graph.
pub(crate) const GRAPH_SCOPE: &str = "https://graph.microsoft.com/.default";
/// The Bot Framework's global service URL for Teams, where the bot opens a chat with someone who
/// never wrote to it.
pub(crate) const SERVICE_URL: &str = "https://smba.trafficmanager.net/teams/";
/// The largest activity read from the Bot Framework.
pub(crate) const MAX_ACTIVITY: usize = 256 * 1024;
/// How long the Bot Framework's keys are kept.
const KEYS_TTL: Duration = Duration::from_secs(24 * 3600);
/// How soon the keys are read again for a key they don't list.
const KEYS_AGAIN: Duration = Duration::from_secs(300);

/// The bot's state in the edge: link codes, its token, and the Bot Framework's keys.
pub(crate) struct Teams {
    /// Its link codes ([`crate::chat::Codes`]).
    pub(crate) codes: Codes,
    /// Its tokens, by scope.
    tokens: tokio::sync::Mutex<HashMap<&'static str, (String, Instant)>>,
    keys: tokio::sync::Mutex<Option<Keys>>,
}

impl std::fmt::Debug for Teams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Teams").finish_non_exhaustive()
    }
}

impl Default for Teams {
    /// Link codes in this process alone: for tests.
    fn default() -> Self {
        Self::on(
            Arc::new(salsa_control::shared::Memory::default()),
            Arc::default(),
        )
    }
}

/// The Bot Framework's signing keys, as last read.
struct Keys {
    keys: Vec<Value>,
    read: Instant,
}

impl Teams {
    /// Link codes held in `shared`, each found by its tag under `sealer`'s key.
    pub(crate) fn on(shared: Arc<dyn Shared>, sealer: Arc<crate::mcp::state::Sealer>) -> Self {
        Self {
            codes: Codes::on(Chat::Teams, shared, sealer),
            tokens: tokio::sync::Mutex::default(),
            keys: tokio::sync::Mutex::default(),
        }
    }

    /// The bot's token for `scope` ([`SCOPE`] or [`GRAPH_SCOPE`]): the one kept, or a new one from
    /// Entra.
    async fn token(
        &self,
        state: &AppState,
        config: &Config,
        scope: &'static str,
    ) -> Result<String, String> {
        let mut kept = self.tokens.lock().await;
        if let Some((token, until)) = kept.get(scope)
            && *until > Instant::now()
        {
            return Ok(token.clone());
        }
        let Some(password) = &config.password else {
            return Err("the bot's client secret wasn't read".into());
        };
        let secret = std::str::from_utf8(password.expose())
            .map_err(|_| "the bot's client secret isn't UTF-8".to_owned())?;
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("grant_type", "client_credentials")
            .append_pair("client_id", &config.app_id)
            .append_pair("client_secret", secret)
            .append_pair("scope", scope)
            .finish();
        let url = token_url(config);
        let (status, body) = fetch(
            state,
            config,
            Request {
                method: "POST",
                url: &url,
                content_type: Some("application/x-www-form-urlencoded"),
                authorization: None,
                body: form.into_bytes(),
            },
        )
        .await?;
        let answer: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        if status != 200 {
            let why = answer["error"].as_str().unwrap_or("no error named");
            return Err(format!("Entra refused the bot's token ({status}: {why})"));
        }
        let token = answer["access_token"]
            .as_str()
            .filter(|t| !t.is_empty())
            .ok_or("Entra's answer had no access_token")?
            .to_owned();
        let life = answer["expires_in"].as_u64().unwrap_or(3600);
        let until = Instant::now() + Duration::from_secs(life.saturating_sub(300).max(60));
        kept.insert(scope, (token.clone(), until));
        Ok(token)
    }

    /// Forgets the token for `scope`, which an endpoint refused: the next request asks for a new one.
    async fn forget_token(&self, scope: &'static str) {
        self.tokens.lock().await.remove(scope);
    }

    /// The Bot Framework's keys: those kept, or read now (`again`: read now unless they were read
    /// in the last [`KEYS_AGAIN`]).
    async fn keys(
        &self,
        state: &AppState,
        config: &Config,
        again: bool,
    ) -> Result<Vec<Value>, String> {
        let mut kept = self.keys.lock().await;
        if let Some(k) = kept.as_ref() {
            let age = k.read.elapsed();
            if age < KEYS_TTL && (!again || age < KEYS_AGAIN) {
                return Ok(k.keys.clone());
            }
        }
        let get = |url: String| async move {
            let (status, body) = fetch(
                state,
                config,
                Request {
                    method: "GET",
                    url: &url,
                    content_type: None,
                    authorization: None,
                    body: Vec::new(),
                },
            )
            .await?;
            if status != 200 {
                return Err(format!("{url} answered {status}"));
            }
            serde_json::from_slice::<Value>(&body).map_err(|e| format!("{url}: {e}"))
        };
        let openid = get(openid_url(config)).await?;
        let jwks = openid["jwks_uri"]
            .as_str()
            .ok_or("the Bot Framework's OpenID document has no jwks_uri")?
            .to_owned();
        if !same_site(&jwks, config) {
            return Err(format!("the Bot Framework's jwks_uri {jwks} isn't https"));
        }
        let keys = get(jwks).await?["keys"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        *kept = Some(Keys {
            keys: keys.clone(),
            read: Instant::now(),
        });
        Ok(keys)
    }

    /// Checks the Bot Framework's `Authorization` on `activity` (the module's "What comes in").
    pub(crate) async fn verify(
        &self,
        state: &AppState,
        config: &Config,
        authorization: Option<&str>,
        activity: &Value,
    ) -> Result<(), String> {
        let token = authorization
            .and_then(|a| a.strip_prefix("Bearer "))
            .ok_or("no bearer token")?;
        let (header, _, _) = parts(token)?;
        let kid = header["kid"].as_str().ok_or("the token names no key")?;
        let mut keys = self.keys(state, config, false).await?;
        if !keys.iter().any(|k| k["kid"] == kid) {
            keys = self.keys(state, config, true).await?;
        }
        let key = keys
            .iter()
            .find(|k| k["kid"] == kid)
            .ok_or_else(|| format!("the Bot Framework lists no key {kid}"))?;
        check_token(
            token,
            key,
            &config.app_id,
            activity,
            salsa_control::store::now(),
        )
    }
}

/// A JWT, read: its header, its claims, and its signing input and signature.
type Jwt = (Value, Value, (String, Vec<u8>));

/// A JWT's header and claims, and its signing input and signature.
fn parts(token: &str) -> Result<Jwt, String> {
    let mut dots = token.split('.');
    let (Some(h), Some(c), Some(s), None) = (dots.next(), dots.next(), dots.next(), dots.next())
    else {
        return Err("the token isn't a JWT".into());
    };
    let decode = |part: &str| {
        URL_SAFE_NO_PAD
            .decode(part)
            .map_err(|_| "the token isn't base64url".to_owned())
    };
    let json = |bytes: Vec<u8>| {
        serde_json::from_slice::<Value>(&bytes).map_err(|_| "the token isn't JSON".to_owned())
    };
    Ok((
        json(decode(h)?)?,
        json(decode(c)?)?,
        (format!("{h}.{c}"), decode(s)?),
    ))
}

/// Checks a Bot Framework token against `key` (a JWK) for the bot `app_id`, at `now`, for
/// `activity`: its signature (RS256), its endorsements, issuer, audience, times and service URL.
pub(crate) fn check_token(
    token: &str,
    key: &Value,
    app_id: &str,
    activity: &Value,
    now: i64,
) -> Result<(), String> {
    let (header, claims, (input, signature)) = parts(token)?;
    if header["alg"] != "RS256" || key["kty"] != "RSA" {
        return Err("the token isn't RS256".into());
    }
    let component = |name: &str| {
        key[name]
            .as_str()
            .and_then(|v| URL_SAFE_NO_PAD.decode(v).ok())
            .ok_or_else(|| format!("the key has no {name}"))
    };
    let public = ring::signature::RsaPublicKeyComponents {
        n: component("n")?,
        e: component("e")?,
    };
    public
        .verify(
            &ring::signature::RSA_PKCS1_2048_8192_SHA256,
            input.as_bytes(),
            &signature,
        )
        .map_err(|_| "the token's signature doesn't verify".to_owned())?;
    // A key that lists endorsements signs for those channels alone: an activity that names none
    // isn't one of them.
    if let Some(endorsed) = key["endorsements"].as_array() {
        let channel = activity["channelId"].as_str().unwrap_or_default();
        if channel.is_empty() || !endorsed.iter().any(|e| e == channel) {
            return Err(format!("the key isn't endorsed for channel {channel:?}"));
        }
    }
    if claims["iss"] != ISSUER {
        return Err("the token isn't the Bot Framework's".into());
    }
    let audience_ok = match &claims["aud"] {
        Value::String(aud) => aud == app_id,
        Value::Array(auds) => auds.iter().any(|a| a == app_id),
        _ => false,
    };
    if !audience_ok {
        return Err("the token isn't for this bot".into());
    }
    let exp = claims["exp"].as_i64().ok_or("the token has no exp")?;
    if exp + SKEW_S < now {
        return Err("the token expired".into());
    }
    if claims["nbf"].as_i64().is_some_and(|nbf| nbf - SKEW_S > now) {
        return Err("the token isn't valid yet".into());
    }
    let service = activity["serviceUrl"].as_str().unwrap_or_default();
    if claims["serviceurl"].as_str() != Some(service) || service.is_empty() {
        return Err("the token names another service URL".into());
    }
    Ok(())
}

/// Entra's token endpoint for the bot, or the stand-in's.
fn token_url(config: &Config) -> String {
    match &config.bot_framework {
        Some(stand_in) => format!("{}/{}/oauth2/v2.0/token", stand_in.origin(), config.tenant),
        None => format!("{LOGIN}/{}/oauth2/v2.0/token", config.tenant),
    }
}

/// The Bot Framework's OpenID document, or the stand-in's.
fn openid_url(config: &Config) -> String {
    match &config.bot_framework {
        Some(stand_in) => format!("{}/v1/.well-known/openidconfiguration", stand_in.origin()),
        None => OPENID.to_owned(),
    }
}

/// Whether `url` is one the bot may fetch: `https:`, or on the stand-in's origin.
fn same_site(url: &str, config: &Config) -> bool {
    match Url::parse(url, config.bot_framework.as_ref()) {
        Ok(u) => u.tls || config.bot_framework.is_some(),
        Err(_) => false,
    }
}

/// Sends `request` through the egress, the stand-in `[teams] bot_framework` allowed.
async fn fetch(
    state: &AppState,
    config: &Config,
    request: Request<'_>,
) -> Result<(u16, Vec<u8>), String> {
    crate::chat::fetch(state, config.bot_framework.as_ref(), request).await
}

/// Sends `activity` to the conversation `conversation` at `service_url`: the connector's status,
/// or why it wasn't sent.
async fn send(
    state: &AppState,
    config: &Config,
    service_url: &str,
    conversation: &str,
    activity: &Value,
) -> Result<(), String> {
    let token = state.teams.token(state, config, SCOPE).await?;
    let url = format!(
        "{}/v3/conversations/{}/activities",
        service_url.trim_end_matches('/'),
        crate::notify::segment(conversation)
    );
    let (status, _) = fetch(
        state,
        config,
        Request {
            method: "POST",
            url: &url,
            content_type: Some("application/json"),
            authorization: Some(format!("Bearer {token}")),
            body: serde_json::to_vec(activity).unwrap_or_default(),
        },
    )
    .await?;
    if !(200..300).contains(&status) {
        if status == 401 || status == 403 {
            // A token the connector no longer takes: the next send asks for a new one.
            state.teams.forget_token(SCOPE).await;
        }
        return Err(format!("the Bot Framework answered {status}"));
    }
    Ok(())
}

/// Sends `activity` to `link`'s chat with the bot.
async fn send_to(
    state: &AppState,
    link: &salsa_control::teams::Link,
    activity: &Value,
) -> Result<(), String> {
    let Some(config) = state.config.targets.teams.as_ref() else {
        return Err("this server has no Teams bot".into());
    };
    send(
        state,
        config,
        &link.service_url,
        &link.conversation,
        activity,
    )
    .await
}

/// A plain text message.
fn text_activity(text: &str) -> Value {
    json!({"type": "message", "text": text, "textFormat": "plain"})
}

/// A card's message: `body`'s elements and `actions`, with `summary` for the notification.
fn card(summary: &str, body: Vec<Value>, actions: Vec<Value>) -> Value {
    json!({
        "type": "message",
        "summary": summary,
        "attachments": [{
            "contentType": "application/vnd.microsoft.card.adaptive",
            "content": {
                "type": "AdaptiveCard",
                "$schema": "http://adaptivecards.io/schemas/adaptive-card.json",
                "version": "1.4",
                "body": body,
                "actions": actions,
            },
        }],
    })
}

/// Text Teams shows as it is: a `RichTextBlock`'s `TextRun`, never Markdown.
fn plain(text: &str, monospace: bool) -> Value {
    let mut run = json!({"type": "TextRun", "text": text});
    if monospace {
        run["fontType"] = json!("Monospace");
    }
    json!({"type": "RichTextBlock", "inlines": [run]})
}

/// A bold heading of Salsa's own words.
fn heading(text: &str) -> Value {
    json!({"type": "TextBlock", "text": text, "weight": "Bolder", "wrap": true, "size": "Medium"})
}

/// A card's button that opens `url`.
fn open(title: &str, url: &str) -> Value {
    json!({"type": "Action.OpenUrl", "title": title, "url": url})
}

/// A confirmation's button: the card's submit that decides `approval`.
fn decide(title: &str, approval: &str, decision: &str) -> Value {
    submit(
        title,
        json!({"salsa": "decide", "approval": approval, "decision": decision}),
    )
}

/// A card's button that sends the bot `data`, and the card's field with it.
fn submit(title: &str, data: Value) -> Value {
    json!({"type": "Action.Submit", "title": title, "data": data})
}

/// The card of `note`, which `public` (Salsa's URL) opens; a held confirmation's says what is held
/// and can be decided.
pub(crate) fn card_of(note: &Note, public: &str, offer: &Offer) -> Value {
    let mut body = vec![heading(&note.title), plain(&note.body, false)];
    let mut actions = Vec::new();
    if let Some(said) = &offer.said {
        body.push(plain(said, false));
    }
    if let Some(what) = &offer.held {
        body.push(plain(&cut(what, MAX_HELD), true));
    }
    if offer.cut && !offer.withheld {
        body.push(plain(crate::chat::CUT, false));
    }
    if offer.withheld {
        body.push(plain(crate::chat::WITHHELD, false));
    }
    if let Some(approval) = &offer.decides {
        if !offer.cut {
            actions.push(decide("Confirm", approval, "confirm"));
        }
        actions.push(decide("Decline", approval, "decline"));
    }
    if let Some(question) = &offer.reply {
        body.push(json!({
            "type": "Input.Text",
            "id": "text",
            "label": "Your reply",
            "isMultiline": true,
            "maxLength": crate::runs::MAX_MESSAGE,
        }));
        actions.push(submit(
            "Send reply",
            json!({"salsa": "reply", "question": question}),
        ));
    }
    actions.push(open("Open in Salsa", &format!("{public}{}", note.url)));
    if let Some(run) = &offer.run {
        actions.push(submit("Stop run", json!({"salsa": "stop", "run": run})));
    }
    card(&note.title, body, actions)
}

/// Sends `note` to `owner`'s Teams chat, if they linked one and their preferences choose `kind`
/// (the caller checked them): a held confirmation's with what is held, and its buttons.
pub(crate) async fn notify(state: &AppState, owner: &str, kind: Kind, note: &Note, event: &Value) {
    if state.config.targets.teams.is_none() {
        return;
    }
    let who = owner.to_owned();
    let link = match state.db.run(move |s| s.teams_link(&who)).await {
        Ok(Some(link)) => link,
        Ok(None) => return,
        Err(e) => {
            tracing::warn!(owner, "teams: reading the store: {e:#}");
            return;
        }
    };
    let offer = Offer::of(state, Chat::Teams, owner, kind, note, event);
    let activity = card_of(note, state.public_url(), &offer);
    match send_to(state, &link, &activity).await {
        Ok(()) => tracing::info!(owner, kind = kind.as_str(), "teams notification sent"),
        Err(e) => tracing::warn!(
            owner,
            kind = kind.as_str(),
            "teams notification not sent: {e}"
        ),
    }
}

/// Who a run's message goes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Recipient {
    /// A Salsa user who linked Teams: their chat with the bot.
    Linked(salsa_control::teams::Link),
    /// Someone `[teams] other_recipients` allows, found in the tenant's
    /// directory: their email, and their Entra object id.
    Other {
        email: String,
        aad_object_id: String,
    },
}

impl Recipient {
    /// Who it is in the audit and the logs: a Salsa user's principal, or the email.
    pub(crate) fn who(&self) -> &str {
        match self {
            Self::Linked(link) => &link.principal,
            Self::Other { email, .. } => email,
        }
    }
}

/// Who `message_person`'s `to` names: a Salsa user's email, whose Teams chat it reaches, or an
/// address `[teams] other_recipients` allows, found in the tenant's directory; or why it can't be
/// sent there. Checked before the policy holds the message, so that the person isn't asked to
/// confirm one that can't go.
pub(crate) async fn recipient(state: &AppState, to: &str) -> Result<Recipient, ApiError> {
    let Some(config) = state.config.targets.teams.as_ref() else {
        return Err(ApiError::new(
            Code::Forbidden,
            "this server has no Microsoft Teams bot: an admin sets one up ([teams])",
        ));
    };
    let email = to.to_owned();
    let found = state
        .db
        .run(move |s| s.teams_link_of_email(&email))
        .await
        .map_err(|e| ApiError::new(Code::Internal, format!("reading the store: {e:#}")))?;
    let user = match found {
        (_, Some(link)) => return Ok(Recipient::Linked(link)),
        (user, None) => user,
    };
    if allowed(config, to) {
        let aad_object_id = find(state, config, to).await?;
        return Ok(Recipient::Other {
            email: to.to_ascii_lowercase(),
            aad_object_id,
        });
    }
    Err(if user {
        ApiError::new(
            Code::NotFound,
            format!(
                "{to} hasn't linked Microsoft Teams to Salsa, so Salsa can't message them there"
            ),
        )
    } else {
        ApiError::new(
            Code::Forbidden,
            format!(
                "{to} isn't a Salsa user's email, and Salsa's admin hasn't allowed runs to message \
                 it ([teams] other_recipients): name a Salsa user by their email, or someone the \
                 admin allowed"
            ),
        )
    })
}

/// Whether `[teams] other_recipients` allows `email`.
fn allowed(config: &Config, email: &str) -> bool {
    config.other_recipients.iter().any(|r| r.allows(email))
}

/// Microsoft Graph's origin, or the stand-in's.
fn graph_origin(config: &Config) -> String {
    match &config.bot_framework {
        Some(stand_in) => stand_in.origin(),
        None => GRAPH.to_owned(),
    }
}

/// Where the bot opens a chat: the Bot Framework's service URL for Teams, or the stand-in's.
fn service_url(config: &Config) -> String {
    match &config.bot_framework {
        Some(stand_in) => format!("{}/", stand_in.origin()),
        None => SERVICE_URL.to_owned(),
    }
}

/// Graph's query for the person whose email or sign-in name is `email`: `$filter` and `$select`,
/// spaces as `%20` (OData reads a `+` as itself).
pub(crate) fn users_query(email: &str) -> String {
    let quoted = email.replace('\'', "''");
    url::form_urlencoded::Serializer::new(String::new())
        .append_pair(
            "$filter",
            &format!("mail eq '{quoted}' or userPrincipalName eq '{quoted}'"),
        )
        .append_pair("$select", "id,mail,userPrincipalName")
        .finish()
        .replace('+', "%20")
}

/// The Entra object id of the person in the tenant's directory whose email (or sign-in name) is
/// `email`, from Microsoft Graph; or why there is none.
async fn find(state: &AppState, config: &Config, email: &str) -> Result<String, ApiError> {
    let unavailable = |why: String| {
        tracing::warn!("teams: finding a person in the directory: {why}");
        ApiError::new(
            Code::Internal,
            format!("Salsa couldn't look {email} up in Microsoft Teams' directory: {why}"),
        )
    };
    let token = state
        .teams
        .token(state, config, GRAPH_SCOPE)
        .await
        .map_err(unavailable)?;
    let url = format!("{}/v1.0/users?{}", graph_origin(config), users_query(email));
    let (status, body) = fetch(
        state,
        config,
        Request {
            method: "GET",
            url: &url,
            content_type: None,
            authorization: Some(format!("Bearer {token}")),
            body: Vec::new(),
        },
    )
    .await
    .map_err(unavailable)?;
    if status == 401 || status == 403 {
        state.teams.forget_token(GRAPH_SCOPE).await;
        return Err(unavailable(format!(
            "Microsoft Graph refused the bot ({status}): its app needs the User.Read.All \
             application permission, with an admin's consent"
        )));
    }
    if status != 200 {
        return Err(unavailable(format!("Microsoft Graph answered {status}")));
    }
    let answer: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let ids: Vec<&str> = answer["value"]
        .as_array()
        .map(|people| people.iter().filter_map(|p| p["id"].as_str()).collect())
        .unwrap_or_default();
    match ids.as_slice() {
        [id] if !id.is_empty() && id.len() <= salsa_control::teams::MAX_FIELD => {
            Ok((*id).to_owned())
        }
        [] => Err(ApiError::new(
            Code::NotFound,
            format!("no one in your organisation's Microsoft Teams has the email {email}"),
        )),
        [_] => Err(unavailable(
            "Microsoft Graph answered an id that isn't one".into(),
        )),
        _ => Err(ApiError::new(
            Code::NotFound,
            format!(
                "more than one person in your organisation's Microsoft Teams has the email \
                 {email}: name one by an address of theirs alone"
            ),
        )),
    }
}

/// Opens the bot's chat with the person `aad_object_id` (the Bot Framework's createConversation,
/// which answers the chat they have with it already, if any): the service URL and the chat's id.
async fn open_chat(
    state: &AppState,
    config: &Config,
    aad_object_id: &str,
) -> Result<(String, String), String> {
    let token = state.teams.token(state, config, SCOPE).await?;
    let service = service_url(config);
    let url = format!("{}/v3/conversations", service.trim_end_matches('/'));
    let body = json!({
        "isGroup": false,
        "bot": {"id": format!("28:{}", config.app_id)},
        "members": [{"id": aad_object_id}],
        "tenantId": config.tenant,
        "channelData": {"tenant": {"id": config.tenant}},
    });
    let (status, answer) = fetch(
        state,
        config,
        Request {
            method: "POST",
            url: &url,
            content_type: Some("application/json"),
            authorization: Some(format!("Bearer {token}")),
            body: serde_json::to_vec(&body).unwrap_or_default(),
        },
    )
    .await?;
    match status {
        200..=299 => {}
        401 => {
            state.teams.forget_token(SCOPE).await;
            return Err("the Bot Framework answered 401".into());
        }
        403 => {
            return Err(
                "the Bot Framework answered 403: the bot's Teams app must be installed for them \
                 (an admin installs it for the organisation's people)"
                    .into(),
            );
        }
        _ => return Err(format!("the Bot Framework answered {status}")),
    }
    let answer: Value = serde_json::from_slice(&answer).unwrap_or(Value::Null);
    let conversation = answer["id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= salsa_control::teams::MAX_FIELD)
        .ok_or("the Bot Framework's answer named no chat")?
        .to_owned();
    // A service URL it answers is the person's region's; it must be one the bot may reach.
    let service = answer["serviceUrl"]
        .as_str()
        .filter(|u| Url::parse(u, config.bot_framework.as_ref()).is_ok())
        .map_or(service, str::to_owned);
    Ok((service, conversation))
}

/// The card of a run's message to a person: who sent it, the agent's words, and its link.
pub(crate) fn message_card(sender: &str, text: &str, link: Option<&str>) -> Value {
    let title = crate::chat::message_title(sender);
    let mut actions = Vec::new();
    if let Some(link) = link {
        actions.push(open("Open the link", link));
    }
    card(
        &title,
        vec![
            heading(&title),
            plain(text, false),
            json!({"type": "TextBlock", "text": crate::chat::MESSAGE_FOOTER, "wrap": true, "isSubtle": true, "size": "Small"}),
        ],
        actions,
    )
}

/// Sends a run's message to `to`'s Teams chat, for `owner` (the run's person): once its policy
/// passed. Audited.
pub(crate) async fn message(
    state: &AppState,
    owner: &str,
    actor: &str,
    to: &Recipient,
    text: &str,
    link: Option<&str>,
) -> Result<(), ApiError> {
    let sender = crate::chat::sender(state, owner).await;
    let card = message_card(&sender, text, link);
    let sent = match to {
        Recipient::Linked(chat) => send_to(state, chat, &card).await,
        Recipient::Other { aad_object_id, .. } => match state.config.targets.teams.as_ref() {
            None => Err("this server has no Teams bot".into()),
            Some(config) => match open_chat(state, config, aad_object_id).await {
                Ok((service, chat)) => send(state, config, &service, &chat, &card).await,
                Err(why) => Err(format!("the bot couldn't open a chat with them: {why}")),
            },
        },
    };
    sent.map_err(|why| {
        tracing::warn!(owner, to = %to.who(), "teams message not sent: {why}");
        ApiError::new(
            Code::Internal,
            format!("Microsoft Teams didn't take the message: {why}"),
        )
    })?;
    tracing::info!(owner, to = %to.who(), "teams message sent");
    state.audit.append(
        actor,
        to.who(),
        Event::PersonMessaged {
            to: to.who().to_owned(),
            chat: CHAT,
            chars: text.chars().count() as u64,
        },
    );
    Ok(())
}

/// `POST /teams/messages`: the bot's messaging endpoint, the Bot Framework's requests. 404 with no
/// `[teams]`; 401 unless [`Teams::verify`] passes; else 200 at once, the activity handled after.
pub(crate) async fn messages(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let Some(config) = state.config.targets.teams.clone() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(bytes) = axum::body::to_bytes(body, MAX_ACTIVITY).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let Ok(activity) = serde_json::from_slice::<Value>(&bytes) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let authorization = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok());
    if let Err(why) = state
        .teams
        .verify(&state, &config, authorization, &activity)
        .await
    {
        tracing::warn!("teams: an activity refused: {why}");
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let handled = state.clone();
    state.tracker.spawn(async move {
        if let Some(reply) = answer(&handled, &activity).await {
            let service = activity["serviceUrl"].as_str().unwrap_or_default();
            let conversation = activity["conversation"]["id"].as_str().unwrap_or_default();
            if let Err(e) = send(&handled, &config, service, conversation, &reply).await {
                tracing::warn!("teams: the bot's answer wasn't sent: {e}");
            }
        }
    });
    StatusCode::OK.into_response()
}

/// What the bot says to `activity`, after doing what it asks.
pub(crate) async fn answer(state: &AppState, activity: &Value) -> Option<Value> {
    let personal = matches!(
        activity["conversation"]["conversationType"].as_str(),
        None | Some("personal")
    );
    match activity["type"].as_str()? {
        "message" if !personal => Some(text_activity(
            "I answer only in a chat of our own: open a chat with me to link Salsa or confirm.",
        )),
        "message" if activity["value"]["salsa"].is_string() => Some(pressed(state, activity).await),
        "message" => {
            let text = activity["text"].as_str().unwrap_or_default().trim();
            let words: Vec<&str> = text.split_whitespace().collect();
            match words.as_slice() {
                [link, code] if link.eq_ignore_ascii_case("link") => {
                    Some(linked(state, activity, code).await)
                }
                _ => Some(text_activity(&match sender_link(state, activity).await {
                    Some(link) => crate::chat::wrote(state, &link.principal, text).await,
                    None => welcome(state),
                })),
            }
        }
        "conversationUpdate" if personal => {
            let bot = activity["recipient"]["id"].as_str()?;
            let added = activity["membersAdded"].as_array()?;
            added
                .iter()
                .any(|m| m["id"] == bot)
                .then(|| text_activity(&welcome(state)))
        }
        _ => None,
    }
}

/// How a person links their Teams account.
fn welcome(state: &AppState) -> String {
    crate::chat::welcome(state, Chat::Teams)
}

/// The link of the Teams user who sent `activity`, if one is.
async fn sender_link(state: &AppState, activity: &Value) -> Option<salsa_control::teams::Link> {
    let user = activity["from"]["id"].as_str()?.to_owned();
    state
        .db
        .run(move |s| s.teams_link_of_user(&user))
        .await
        .ok()
        .flatten()
}

/// `link CODE`: links the sender's Teams account to the person the code was given to.
async fn linked(state: &AppState, activity: &Value, code: &str) -> Value {
    let Some(principal) = state.teams.codes.redeem(code) else {
        return text_activity(crate::chat::NO_SUCH_CODE);
    };
    let field = |v: &Value| {
        v.as_str()
            .filter(|s| s.len() <= salsa_control::teams::MAX_FIELD)
            .unwrap_or_default()
            .to_owned()
    };
    let link = salsa_control::teams::Link {
        principal: principal.clone(),
        user_id: field(&activity["from"]["id"]),
        aad_object_id: field(&activity["from"]["aadObjectId"]),
        name: field(&activity["from"]["name"]),
        tenant: {
            let t = field(&activity["conversation"]["tenantId"]);
            if t.is_empty() {
                field(&activity["channelData"]["tenant"]["id"])
            } else {
                t
            }
        },
        service_url: field(&activity["serviceUrl"]),
        conversation: field(&activity["conversation"]["id"]),
        linked_at: salsa_control::store::now(),
    };
    if link.user_id.is_empty() || link.conversation.is_empty() || link.service_url.is_empty() {
        return text_activity("Teams didn't say who you are: try again from our chat.");
    }
    let stored = link.clone();
    match state.db.run(move |s| s.put_teams_link(&stored)).await {
        Ok(taken) => {
            if let Some(other) = taken {
                state
                    .audit
                    .append(&other, &other, Event::ChatUnlinked { chat: CHAT });
            }
            state
                .audit
                .append(&principal, &principal, Event::ChatLinked { chat: CHAT });
            tracing::info!(principal, "teams account linked");
            text_activity(crate::chat::LINKED)
        }
        Err(e) => {
            tracing::warn!(principal, "teams: linking: {e:#}");
            text_activity("Salsa couldn't link your account just now: try again.")
        }
    }
}

/// A card's button: decides the sender's own pending confirmation, or replies to or stops their
/// run.
async fn pressed(state: &AppState, activity: &Value) -> Value {
    let Some(link) = sender_link(state, activity).await else {
        return text_activity(&format!(
            "Your Teams account isn't linked to Salsa, so I can't do that for you. {}",
            welcome(state)
        ));
    };
    let value = &activity["value"];
    let run = value["run"].as_str().unwrap_or_default();
    match value["salsa"].as_str() {
        Some("reply") => {
            let text = value["text"].as_str().unwrap_or_default();
            // A card sent before questions had numbers names its run alone.
            let question = value["question"].as_str().unwrap_or(run);
            return text_activity(&crate::chat::reply(state, &link.principal, question, text));
        }
        Some("stop") => return text_activity(&crate::chat::stop(state, &link.principal, run)),
        _ => {}
    }
    let id = value["approval"].as_str().unwrap_or_default();
    let confirm = match value["decision"].as_str() {
        Some("confirm") => true,
        Some("decline") => false,
        _ => return text_activity("That button decides nothing."),
    };
    text_activity(&crate::chat::decide(state, Chat::Teams, &link.principal, id, confirm).await)
}

#[cfg(test)]
mod tests;
