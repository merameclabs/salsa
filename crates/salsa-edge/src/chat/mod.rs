//! The chats: Microsoft Teams ([`crate::teams`]), Slack ([`slack`]) and
//! Discord ([`discord`]), behind one abstraction, so that notifications and `message_person` name
//! a chat rather than Teams.
//!
//! Each chat is a bot an admin sets up in the config (`[teams]`, `[slack]`, `[discord]`), with the
//! same four pieces:
//!
//! - **Linking** ([`Codes`]): Preferences gives the signed-in person a code (eight letters and
//!   digits, ten minutes, one at a time, held in the store so that any node redeems it), which they
//!   send to the bot from the chat (`link CODE`; Discord's `/link` command). Only someone signed
//!   in to both can link the two. `chat.linked` and `chat.unlinked` are audited.
//! - **Notified there** ([`notify`]): each of a person's notifications goes to every chat they
//!   linked, for the kinds they chose. A held confirmation's says what is held, with Confirm and
//!   Decline, which decide the linked person's own pending confirmation ([`decide`], `via` the
//!   chat, audited as the page's is).
//! - **Answered there** ([`Offer`]): a message says what the agent said (its question, its request's
//!   reason, its result), and has Stop run while the run goes. One that waits for a reply takes it
//!   there ([`reply`]): in the message's own field (Discord's Reply button opens one), or, in Teams
//!   and Slack, written to the bot when one run alone waits ([`wrote`]). The message's field and
//!   button answer the question they came with: once the run has moved on, nothing is sent.
//! - **The agent's words kept out** ([`Chat::words`]): with `agent_words = false` in a chat's table,
//!   its notifications say neither what the agent said nor what is held; their buttons stay.
//! - **A run messages a person** ([`recipient`], [`message`]): `message_person` reaches a Salsa
//!   user (by their verified email) in the chat they linked last, of those the server has; or,
//!   on Teams alone, someone `[teams] other_recipients` allows.
//! - **The platform's own:** what comes in is checked as the platform says (Teams' JWT, Slack's
//!   HMAC signature, Discord's Ed25519 one), and everything sent goes through the dialer
//!   ([`fetch`]): the stand-in the config names (tests), any other host on a public address alone.
//!
//! Untrusted text (an agent's words, a held command) is shown as text, never markup: Teams'
//! `TextRun`, Slack's `plain_text` and `rich_text`, Discord's code blocks.

pub(crate) mod discord;
pub(crate) mod slack;

use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::header::{AUTHORIZATION, CONNECTION, CONTENT_TYPE, HOST, USER_AGENT};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use salsa_control::audit::Event;
use salsa_control::chats::ChatLink;
use salsa_control::shared::Shared;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::AppState;
use crate::api::{ApiError, Code};
use crate::config::PushService;
use crate::notify::{Kind, Note};
use crate::oauth::cimd::Egress;

/// A chat platform Salsa's bot is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Chat {
    Teams,
    Slack,
    Discord,
}

impl Chat {
    pub(crate) const ALL: [Chat; 3] = [Chat::Teams, Chat::Slack, Chat::Discord];

    /// Its name in the API, audit entries and `via`.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Teams => "teams",
            Self::Slack => "slack",
            Self::Discord => "discord",
        }
    }

    /// Its name for a person.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Teams => "Microsoft Teams",
            Self::Slack => "Slack",
            Self::Discord => "Discord",
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == text)
    }

    /// Whether this server has its bot.
    pub(crate) fn configured(self, state: &AppState) -> bool {
        let t = &state.config.targets;
        match self {
            Self::Teams => t.teams.is_some(),
            Self::Slack => t.slack.is_some(),
            Self::Discord => t.discord.is_some(),
        }
    }

    /// Whether its notifications carry the agent's words (`agent_words` in its table).
    pub(crate) fn words(self, state: &AppState) -> bool {
        let t = &state.config.targets;
        match self {
            Self::Teams => t.teams.as_ref().is_some_and(|c| c.agent_words),
            Self::Slack => t.slack.as_ref().is_some_and(|c| c.agent_words),
            Self::Discord => t.discord.as_ref().is_some_and(|c| c.agent_words),
        }
    }

    /// What the person sends the bot to link, with `code`.
    pub(crate) fn command(self, code: &str) -> String {
        match self {
            Self::Discord => format!("/link {code}"),
            Self::Teams | Self::Slack => format!("link {code}"),
        }
    }
}

/// The chats' state in the edge besides Teams' own ([`crate::teams::Teams`]): Slack's and Discord's
/// link codes, and whether Discord's `/link` command is registered.
pub(crate) struct Chats {
    pub(crate) slack: Codes,
    pub(crate) discord: Codes,
    /// Set once this process has registered Discord's `/link` command.
    pub(crate) discord_command: tokio::sync::Mutex<bool>,
}

impl std::fmt::Debug for Chats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Chats").finish_non_exhaustive()
    }
}

impl Default for Chats {
    /// Link codes in this process alone: for tests.
    fn default() -> Self {
        Self::on(
            Arc::new(salsa_control::shared::Memory::default()),
            Arc::default(),
        )
    }
}

impl Chats {
    pub(crate) fn on(shared: Arc<dyn Shared>, sealer: Arc<crate::mcp::state::Sealer>) -> Self {
        Self {
            slack: Codes::on(Chat::Slack, shared.clone(), sealer.clone()),
            discord: Codes::on(Chat::Discord, shared, sealer),
            discord_command: tokio::sync::Mutex::new(false),
        }
    }
}

/// `chat`'s link codes.
pub(crate) fn codes(state: &AppState, chat: Chat) -> &Codes {
    match chat {
        Chat::Teams => &state.teams.codes,
        Chat::Slack => &state.chats.slack,
        Chat::Discord => &state.chats.discord,
    }
}

/// How long a link code lives.
pub(crate) const CODE_TTL: Duration = Duration::from_secs(600);
/// A link code's letters: no 0, O, 1, I or L, which people misread.
pub(crate) const CODE_LETTERS: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
/// A link code's length.
pub(crate) const CODE_LEN: usize = 8;

/// A link code, as the API gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LinkCode {
    pub(crate) code: String,
    /// Unix seconds.
    pub(crate) expires_at: i64,
}

/// A chat's link codes, held in the store, so that a code one node gave links through any:
/// by each code's tag under the edge's key, its person; and by the SHA-256 of
/// each person, their code. The edge's store seals what it holds; the tag keeps a code of 40 bits
/// from being worked back from its id, as its SHA-256 would be.
pub(crate) struct Codes {
    chat: Chat,
    shared: Arc<dyn Shared>,
    sealer: Arc<crate::mcp::state::Sealer>,
}

impl Codes {
    pub(crate) fn on(
        chat: Chat,
        shared: Arc<dyn Shared>,
        sealer: Arc<crate::mcp::state::Sealer>,
    ) -> Self {
        Self {
            chat,
            shared,
            sealer,
        }
    }

    /// The kinds the store holds them as (Teams' as they were before the other chats).
    fn kinds(&self) -> (&'static str, &'static str) {
        match self.chat {
            Chat::Teams => ("teams-code", "teams-waiting"),
            Chat::Slack => ("slack-code", "slack-waiting"),
            Chat::Discord => ("discord-code", "discord-waiting"),
        }
    }

    fn sha(text: &str) -> [u8; 32] {
        ring::digest::digest(&ring::digest::SHA256, text.as_bytes())
            .as_ref()
            .try_into()
            .expect("SHA-256 is 32 bytes")
    }

    /// The id a code is held by ([`crate::mcp::state::Sealer::tag`]).
    fn code_id(&self, code: &str) -> [u8; 32] {
        let purpose: &[u8] = match self.chat {
            Chat::Teams => b"salsa teams link code v1",
            Chat::Slack => b"salsa slack link code v1",
            Chat::Discord => b"salsa discord link code v1",
        };
        self.sealer.tag(purpose, code.as_bytes())
    }

    fn failed(&self, e: &anyhow::Error) {
        tracing::error!(chat = self.chat.as_str(), error = %format!("{e:#}"), "a chat link code couldn't be kept");
    }

    /// A new link code for `principal`, replacing theirs.
    pub(crate) fn code(&self, principal: &str) -> LinkCode {
        let (code_kind, waiting_kind) = self.kinds();
        self.forget(principal);
        let now = salsa_control::store::now();
        let expires_at = now + CODE_TTL.as_secs() as i64;
        let code = loop {
            let mut bytes = [0u8; CODE_LEN];
            // The system's randomness; a byte's bias over 31 letters is under 1%.
            if ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes).is_err()
            {
                continue;
            }
            let code: String = bytes
                .iter()
                .map(|b| CODE_LETTERS[usize::from(*b) % CODE_LETTERS.len()] as char)
                .collect();
            if !matches!(
                self.shared.peek(code_kind, &self.code_id(&code)),
                Ok(Some(_))
            ) {
                break code;
            }
        };
        let waiting = json!({"code": code, "expires_at": expires_at}).to_string();
        let held = self
            .shared
            .hold(
                code_kind,
                &self.code_id(&code),
                principal.as_bytes(),
                now,
                expires_at,
                usize::MAX,
            )
            .and_then(|_| {
                self.shared.hold(
                    waiting_kind,
                    &Self::sha(principal),
                    waiting.as_bytes(),
                    now,
                    expires_at,
                    usize::MAX,
                )
            });
        if let Err(e) = held {
            self.failed(&e);
        }
        LinkCode { code, expires_at }
    }

    /// The code waiting for `principal`, if one is.
    pub(crate) fn waiting(&self, principal: &str) -> Option<LinkCode> {
        let (waiting, ends_at) = self
            .shared
            .peek(self.kinds().1, &Self::sha(principal))
            .ok()??;
        if salsa_control::store::now() >= ends_at {
            return None;
        }
        let waiting: Value = serde_json::from_slice(&waiting).ok()?;
        Some(LinkCode {
            code: waiting["code"].as_str()?.to_owned(),
            expires_at: waiting["expires_at"].as_i64()?,
        })
    }

    /// Takes `code` (any case, spaces and dashes aside): the principal it was given to, while it
    /// lives. A code is used once, on any node.
    pub(crate) fn redeem(&self, code: &str) -> Option<String> {
        let (code_kind, waiting_kind) = self.kinds();
        let code: String = code
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .map(|c| c.to_ascii_uppercase())
            .collect();
        let id = self.code_id(&code);
        let (principal, ends_at) = self.shared.peek(code_kind, &id).ok()??;
        if !self
            .shared
            .swap(code_kind, &id, &principal, None)
            .unwrap_or(false)
        {
            return None;
        }
        let principal = String::from_utf8(principal).ok()?;
        if let Err(e) = self.shared.remove(waiting_kind, &Self::sha(&principal)) {
            self.failed(&e);
        }
        (salsa_control::store::now() < ends_at).then_some(principal)
    }

    /// Forgets `principal`'s code.
    pub(crate) fn forget(&self, principal: &str) {
        let (code_kind, waiting_kind) = self.kinds();
        if let Some(waiting) = self.waiting(principal)
            && let Err(e) = self.shared.remove(code_kind, &self.code_id(&waiting.code))
        {
            self.failed(&e);
        }
        if let Err(e) = self.shared.remove(waiting_kind, &Self::sha(principal)) {
            self.failed(&e);
        }
    }
}

/// How long one exchange with a chat's endpoint may take: the dial, TLS and the answer.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(20);
/// The most bytes of an answer read.
const MAX_ANSWER: usize = 256 * 1024;
/// The largest request a chat's endpoint reads.
pub(crate) const MAX_REQUEST: usize = 256 * 1024;
/// The most characters of what is held that a confirmation's message shows; Confirm goes with the
/// whole alone ([`Offer::cut`]).
pub(crate) const MAX_HELD: usize = 2000;
/// The longest message `message_person` sends, in characters.
pub(crate) const MAX_MESSAGE: usize = 2000;
/// The longest link `message_person` sends, in bytes.
pub(crate) const MAX_LINK: usize = 2048;
/// The clock skew a signed request's time is allowed, in seconds.
pub(crate) const SKEW_S: i64 = 300;

/// A URL a bot fetches, checked.
pub(crate) struct Url {
    pub(crate) tls: bool,
    pub(crate) host: String,
    pub(crate) port: u16,
    authority: String,
    target: String,
}

impl Url {
    /// `https:`, or `http:` on the stand-in's origin; no user or fragment.
    pub(crate) fn parse(text: &str, stand_in: Option<&PushService>) -> Result<Self, String> {
        let url = url::Url::parse(text).map_err(|_| format!("{text:?} isn't a URL"))?;
        if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
            return Err(format!("{text} has a user or a fragment"));
        }
        let host = match url.host() {
            Some(url::Host::Domain(d)) => d.to_ascii_lowercase(),
            Some(url::Host::Ipv4(ip)) => ip.to_string(),
            Some(url::Host::Ipv6(ip)) => ip.to_string(),
            None => return Err(format!("{text} has no host")),
        };
        let port = url.port_or_known_default().ok_or("no port")?;
        let tls = match url.scheme() {
            "https" => true,
            "http" if stand_in.is_some_and(|s| !s.tls && s.host == host && s.port == port) => false,
            _ => return Err(format!("{text} isn't https")),
        };
        let authority = match url.port() {
            Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
            None => url.host_str().unwrap_or_default().to_owned(),
        };
        let mut target = url.path().to_owned();
        if let Some(q) = url.query() {
            target.push('?');
            target.push_str(q);
        }
        Ok(Self {
            tls,
            host,
            port,
            authority,
            target,
        })
    }
}

/// One request of a bot's.
pub(crate) struct Request<'a> {
    pub(crate) method: &'static str,
    pub(crate) url: &'a str,
    pub(crate) content_type: Option<&'static str>,
    pub(crate) authorization: Option<String>,
    pub(crate) body: Vec<u8>,
}

/// Sends `request` through the egress (`stand_in` the config's, which `http:` may reach): the
/// answer's status and body.
pub(crate) async fn fetch(
    state: &AppState,
    stand_in: Option<&PushService>,
    request: Request<'_>,
) -> Result<(u16, Vec<u8>), String> {
    let Some(egress) = state.runs.egress.clone() else {
        return Err("this edge has no egress to send through".into());
    };
    let url = Url::parse(request.url, stand_in)?;
    match tokio::time::timeout(TIMEOUT, exchange(egress.as_ref(), url, request, state)).await {
        Ok(answered) => answered,
        Err(_) => Err(format!("no answer within {} s", TIMEOUT.as_secs())),
    }
}

async fn exchange(
    egress: &dyn Egress,
    url: Url,
    request: Request<'_>,
    state: &AppState,
) -> Result<(u16, Vec<u8>), String> {
    let tcp = egress.chat(&url.host, url.port).await.map_err(|r| {
        format!(
            "the dialer refused {} ({}): {}",
            url.host, r.reason, r.detail
        )
    })?;
    let mut builder = hyper::Request::builder()
        .method(request.method)
        .uri(&url.target)
        .header(HOST, &url.authority)
        .header(USER_AGENT, format!("salsa/{}", state.config.server_version))
        .header(CONNECTION, "close");
    if let Some(t) = request.content_type {
        builder = builder.header(CONTENT_TYPE, t);
    }
    if let Some(a) = request.authorization {
        builder = builder.header(AUTHORIZATION, a);
    }
    let http = builder
        .body(Full::new(Bytes::from(request.body)))
        .map_err(|e| format!("the request: {e}"))?;
    if url.tls {
        let tls = salsa_control::oidc::http::tls_connector(&[]).map_err(|e| format!("TLS: {e}"))?;
        let name =
            ServerName::try_from(url.host.clone()).map_err(|e| format!("{}: {e}", url.host))?;
        let stream = tls
            .connect(name, tcp)
            .await
            .map_err(|e| format!("TLS with {}: {e}", url.host))?;
        over(stream, http).await
    } else {
        over(tcp, http).await
    }
}

async fn over<S>(stream: S, request: hyper::Request<Full<Bytes>>) -> Result<(u16, Vec<u8>), String>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let broken = |e: hyper::Error| format!("no HTTP answer: {e}");
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(broken)?;
    let conn = tokio::spawn(async move {
        let _ = conn.await;
    });
    let response = sender.send_request(request).await.map_err(broken)?;
    let status = response.status().as_u16();
    let mut body = response.into_body();
    let mut read = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(broken)?;
        if let Some(data) = frame.data_ref() {
            if read.len() + data.len() > MAX_ANSWER {
                return Err(format!("an answer larger than {MAX_ANSWER} bytes"));
            }
            read.extend_from_slice(data);
        }
    }
    conn.abort();
    Ok((status, read))
}

/// `text` cut to `max` characters, with an ellipsis when cut.
pub(crate) fn cut(text: &str, max: usize) -> String {
    let mut out: String = text.chars().take(max).collect();
    if text.chars().count() > max {
        out.push('…');
    }
    out
}

/// A chat's member (an id, a name) as a link keeps it: a string of at most
/// [`salsa_control::chats::MAX_FIELD`] bytes, else `""`.
pub(crate) fn field(v: &Value) -> String {
    v.as_str()
        .filter(|s| s.len() <= salsa_control::chats::MAX_FIELD)
        .unwrap_or_default()
        .to_owned()
}

/// A held confirmation `event` tells `owner` of, still theirs to decide and pending: its id, and
/// what is held (its words). One held for an approver (approver role) is told of to its approvers
/// alone, never to its user ([`crate::notify::approvers`]): its buttons are theirs.
pub(crate) fn held(
    state: &AppState,
    owner: &str,
    kind: Kind,
    event: &Value,
) -> Option<(String, String)> {
    if kind != Kind::Confirm {
        return None;
    }
    event["detail"]["approval"]
        .as_str()
        .and_then(|id| state.approvals.get(id))
        .filter(|a| {
            a.status == crate::approvals::Status::Pending
                && (a.approver == owner || (a.for_approver() && a.user() != owner))
        })
        .map(|a| (a.id.clone(), crate::visible::visible(&a.whole())))
}

/// What a note's message has in a chat besides the note's words.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Offer {
    /// The confirmation it decides.
    pub(crate) decides: Option<String>,
    /// What is held (its words), what hides in them written out. Untrusted text.
    pub(crate) held: Option<String>,
    /// Whether the message doesn't show all of what is held: it then has no Confirm, which Salsa's
    /// page has beside the whole.
    pub(crate) cut: bool,
    /// What the agent said: its question, why it asks for a person, or its result. Untrusted text.
    pub(crate) said: Option<String>,
    /// The run, while it goes on: Stop run stops it.
    pub(crate) run: Option<String>,
    /// The question the run waits on, whose reply the message takes ([`answers`]).
    pub(crate) reply: Option<String>,
    /// Whether the chat's setting kept the agent's words out ([`WITHHELD`] says so).
    pub(crate) withheld: bool,
}

/// What a message says in place of the agent's words, in a chat whose setting keeps them out.
pub(crate) const WITHHELD: &str =
    "This chat doesn't show what the agent says or does: read it in Salsa.";

/// What a message says under what is held when it is cut.
pub(crate) const CUT: &str =
    "It is too long to show whole here: Open in Salsa shows all of it, and confirms it there.";

/// The question `number` of `run`, as a message's button names it.
fn answers(run: &str, number: u64) -> String {
    format!("{run}:{number}")
}

impl Offer {
    /// What `owner`'s message of `event` in `chat` offers, about the run `note` names (its tag) when it is
    /// theirs.
    pub(crate) fn of(
        state: &AppState,
        chat: Chat,
        owner: &str,
        kind: Kind,
        note: &Note,
        event: &Value,
    ) -> Self {
        let run = state.runs.get(owner, &note.tag);
        // The question and its number are read together: the reply is to the words shown.
        let asks = run
            .as_ref()
            .filter(|_| kind == Kind::Reply)
            .and_then(|r| Some((r.id.clone(), r.question()?)));
        let (reply, question) = match asks {
            Some((id, (number, words))) => (Some(answers(&id, number)), words),
            None => (None, None),
        };
        let said = match kind {
            Kind::Reply => question,
            Kind::Request => event["detail"]["request"]["reason"]
                .as_str()
                .map(str::to_owned),
            Kind::Ended | Kind::Failed if event["detail"]["state"] == "done" => {
                event["text"].as_str().map(str::to_owned)
            }
            _ => None,
        };
        let run = run.filter(|r| !r.state().ended()).map(|r| r.id.clone());
        let said = said
            .map(|s| cut(s.trim(), MAX_MESSAGE))
            .filter(|s| !s.is_empty());
        let (decides, held) = held(state, owner, kind, event).unzip();
        let words = chat.words(state);
        Self {
            cut: held
                .as_ref()
                .is_some_and(|h| !words || h.chars().count() > MAX_HELD),
            withheld: !words && (said.is_some() || held.is_some()),
            decides,
            held: held.filter(|_| words),
            said: said.filter(|_| words),
            reply,
            run,
        }
    }
}

/// Sends `note` to each chat `owner` linked, for the kinds their preferences choose (the caller
/// checked them): a held confirmation's with what is held, and its buttons.
pub(crate) async fn notify(state: &AppState, owner: &str, kind: Kind, note: &Note, event: &Value) {
    crate::teams::notify(state, owner, kind, note, event).await;
    for chat in [Chat::Slack, Chat::Discord] {
        if !chat.configured(state) {
            continue;
        }
        let who = owner.to_owned();
        let link = match state
            .db
            .run(move |s| s.chat_link(&who, chat.as_str()))
            .await
        {
            Ok(Some(link)) => link,
            Ok(None) => continue,
            Err(e) => {
                tracing::warn!(
                    owner,
                    chat = chat.as_str(),
                    "chat: reading the store: {e:#}"
                );
                continue;
            }
        };
        let offer = Offer::of(state, chat, owner, kind, note, event);
        let sent = match chat {
            Chat::Slack => slack::send_note(state, &link, note, &offer).await,
            Chat::Discord => discord::send_note(state, &link, note, &offer).await,
            Chat::Teams => unreachable!("Teams is notified above"),
        };
        match sent {
            Ok(()) => tracing::info!(
                owner,
                chat = chat.as_str(),
                kind = kind.as_str(),
                "chat notification sent"
            ),
            Err(e) => tracing::warn!(
                owner,
                chat = chat.as_str(),
                kind = kind.as_str(),
                "chat notification not sent: {e}"
            ),
        }
    }
}

/// The person linked to a chat, by their id: `--dev`'s `dev`, else a user.
fn person(id: &str) -> salsa_control::Principal {
    if id == "dev" {
        salsa_control::Principal::Dev
    } else {
        salsa_control::Principal::User(id.to_owned())
    }
}

/// What a chat's Confirm or Decline did, decided for `principal` (the person linked to the chat
/// account that pressed it): the bot's answer. One held for an approver (approver role) is
/// decided by an approver who isn't its user, read from the store now.
pub(crate) async fn decide(
    state: &AppState,
    chat: Chat,
    principal: &str,
    approval: &str,
    confirm: bool,
) -> String {
    let Some(held) = state.approvals.get(approval) else {
        return unknown(state);
    };
    let approves = held.for_approver()
        && crate::admin_api::approves(state, &person(principal))
            .await
            .unwrap_or(false);
    if !held.decided_by(principal, approves) {
        return unknown(state);
    }
    match state.approvals.decide(approval, confirm) {
        Ok(decided) => {
            let via = match chat {
                Chat::Teams => crate::approvals::Via::Teams,
                Chat::Slack => crate::approvals::Via::Slack,
                Chat::Discord => crate::approvals::Via::Discord,
            };
            crate::approvals::decided(state, &decided, via, principal, None);
            if confirm {
                "Confirmed: the agent goes on.".into()
            } else {
                "Declined: the agent hears that you declined it.".into()
            }
        }
        Err(Some(status)) => format!(
            "That confirmation is {} already: only a waiting one can be decided.",
            status.as_str()
        ),
        Err(None) => unknown(state),
    }
}

/// What a bot says of a run that has ended, isn't the person's, or is on another of a cluster's
/// nodes, whose own chat messages reach it.
fn no_run(state: &AppState) -> String {
    format!(
        "That run has ended, or I can't reach it from here. Your runs are in Salsa: {}/app/runs",
        state.public_url()
    )
}

/// What a bot says of a reply to a question the run no longer waits on.
fn moved_on(state: &AppState, run: &crate::runs::Run) -> String {
    let now = if run.question().is_some() {
        "It asks something else now: answer its newest message, or"
    } else {
        "To tell it something more,"
    };
    format!(
        "That question of “{}” was answered already, so I sent nothing. {now} open the run in \
         Salsa: {}/app/runs",
        run.name(),
        state.public_url()
    )
}

/// The run and the question's number a message's button names ([`answers`]). One with no number
/// (sent before Salsa numbered them) names no question.
fn named(answers: &str) -> (&str, Option<u64>) {
    match answers.split_once(':') {
        Some((run, number)) => (run, number.parse().ok()),
        None => (answers, None),
    }
}

/// Why `principal` can't reply to the question `answers` names, when its run has moved on: said
/// before they write the reply, where the chat asks first.
pub(crate) fn late(state: &AppState, principal: &str, answers: &str) -> Option<String> {
    let (id, number) = named(answers);
    let run = state.runs.get(principal, id)?;
    let asks = number.is_some_and(|n| run.asks(n));
    (!asks && !run.state().ended()).then(|| moved_on(state, &run))
}

/// Sends `text` to `principal`'s run as the reply to the question `answers` names, as the run's
/// page does ([`crate::runs::message`]): the bot's answer.
pub(crate) fn reply(state: &AppState, principal: &str, answers: &str, text: &str) -> String {
    use crate::runs::{MAX_MESSAGE, Unsaid};
    let (id, number) = named(answers);
    // An Ask is answered beside the screen it is about.
    let Some(run) = state
        .runs
        .get(principal, id)
        .filter(|r| r.spec.guide.is_none())
    else {
        return no_run(state);
    };
    // One with no number is of an old message, whose question nothing tells from today's.
    let Some(number) = number else {
        return moved_on(state, &run);
    };
    let text = text.trim();
    if text.is_empty() || text.contains('\0') {
        return "Write your reply first, then send it.".into();
    }
    if text.chars().count() > MAX_MESSAGE {
        return format!("That is too long: a reply is at most {MAX_MESSAGE} characters.");
    }
    match crate::runs::message(state, &run, text, None, Some(number)) {
        Ok(_) => format!("Sent to the agent of “{}”.", run.name()),
        Err(Unsaid::Ended) => no_run(state),
        Err(Unsaid::Answered) => moved_on(state, &run),
        Err(Unsaid::Full) => {
            "The agent hasn't read your last messages yet: wait for its next turn.".into()
        }
    }
}

/// Stops `principal`'s run `id`, as its page does: the bot's answer.
pub(crate) fn stop(state: &AppState, principal: &str, id: &str) -> String {
    match state.runs.get(principal, id) {
        Some(run) if run.stop(principal) => {
            tracing::info!(run = %run.id, "run stopped from a chat");
            format!("Stopping “{}”.", run.name())
        }
        _ => no_run(state),
    }
}

/// What `principal` wrote to the bot, neither a link nor a button: a reply to their one run that
/// waits for one. With none waiting, it says who they are linked as; with several, how to say
/// which.
pub(crate) async fn wrote(state: &AppState, principal: &str, text: &str) -> String {
    let waiting: Vec<_> = state
        .runs
        .of(principal)
        .into_iter()
        .filter(|r| r.spec.guide.is_none())
        .filter_map(|r| Some(answers(&r.id, r.question()?.0)))
        .collect();
    match waiting.as_slice() {
        [] => linked_as(state, principal).await,
        [question] => reply(state, principal, question, text),
        several => format!(
            "{} runs wait for your reply, so I didn't send that: answer each in the field of its \
             own message above.",
            several.len()
        ),
    }
}

/// What a bot says of a confirmation it doesn't know as the sender's: another person's, or one
/// Salsa forgot (long expired, or held before Salsa restarted, when the run holds its action again
/// under a new confirmation).
pub(crate) fn unknown(state: &AppState) -> String {
    format!(
        "That confirmation isn't one of yours, or Salsa has forgotten it (it restarted, say). What \
         waits for you now is in Salsa's Inbox: {}/app/inbox",
        state.public_url()
    )
}

/// How a person links their account in `chat`.
pub(crate) fn welcome(state: &AppState, chat: Chat) -> String {
    let send = match chat {
        Chat::Discord => "run my /link command with the code it shows",
        Chat::Teams | Chat::Slack => "send me the code it shows: link CODE",
    };
    format!(
        "Hello: I'm Salsa's bot. I tell you here what your Salsa runs need, and you can confirm \
         their held actions, reply to them and stop them here. To link your account, open Preferences in Salsa \
         ({}/app/preferences), choose Link {}, and {send}.",
        state.public_url(),
        chat.name(),
    )
}

/// What a bot says once linked.
pub(crate) const LINKED: &str = "Linked: I'll tell you here what your Salsa runs need, and you \
     can confirm their held actions, reply to them and stop them here. Preferences in Salsa unlinks it.";
/// What a bot says to a code it doesn't know.
pub(crate) const NO_SUCH_CODE: &str =
    "That code isn't one Salsa gave, or it expired: ask Preferences in Salsa for a new one.";

/// Links `link` (Slack's or Discord's, its principal the code's): the bot's answer.
pub(crate) async fn put_link(state: &AppState, chat: Chat, link: ChatLink) -> String {
    let principal = link.principal.clone();
    match state.db.run(move |s| s.put_chat_link(&link)).await {
        Ok(taken) => {
            if let Some(other) = taken {
                state.audit.append(
                    &other,
                    &other,
                    Event::ChatUnlinked {
                        chat: chat.as_str(),
                    },
                );
            }
            state.audit.append(
                &principal,
                &principal,
                Event::ChatLinked {
                    chat: chat.as_str(),
                },
            );
            tracing::info!(principal, chat = chat.as_str(), "chat account linked");
            LINKED.into()
        }
        Err(e) => {
            tracing::warn!(principal, chat = chat.as_str(), "chat: linking: {e:#}");
            "Salsa couldn't link your account just now: try again.".into()
        }
    }
}

/// The link of `chat`'s account `user`, if one is and its person isn't turned off: who the bot
/// acts for when that account speaks or presses a button.
pub(crate) async fn link_of_user(state: &AppState, chat: Chat, user: &str) -> Option<ChatLink> {
    let user = user.to_owned();
    state
        .db
        .run(move |s| s.chat_link_of_user(chat.as_str(), &user))
        .await
        .ok()
        .flatten()
}

/// The answer to anything but a link or a decision from a linked person: who they are linked as.
pub(crate) async fn linked_as(state: &AppState, principal: &str) -> String {
    let who = principal.to_owned();
    let shown = state
        .db
        .run(move |s| Ok(s.user(&who)?.and_then(|u| u.email)))
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| principal.to_owned());
    format!(
        "You're linked to Salsa as {shown}. I'll tell you here what your runs need. To unlink, \
         open Preferences in Salsa ({}/app/preferences).",
        state.public_url()
    )
}

/// Who a run's message goes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Recipient {
    /// Someone in Microsoft Teams.
    Teams(crate::teams::Recipient),
    /// A Salsa user who linked Slack or Discord: their direct messages with the bot.
    Linked(ChatLink),
}

impl Recipient {
    /// The chat it goes to.
    pub(crate) fn chat(&self) -> Chat {
        match self {
            Self::Teams(_) => Chat::Teams,
            Self::Linked(link) => Chat::parse(&link.chat).unwrap_or(Chat::Slack),
        }
    }
}

/// Who `message_person`'s `to` names, and in which chat; or why it can't be sent. A Salsa user's
/// verified email reaches the chat they linked last, of those this server has; on Teams, an
/// address `[teams] other_recipients` allows reaches someone in the tenant's directory. Checked
/// before the policy holds the message, so that the person isn't asked to confirm one that can't
/// go.
pub(crate) async fn recipient(state: &AppState, to: &str) -> Result<Recipient, ApiError> {
    let chats: Vec<Chat> = Chat::ALL
        .into_iter()
        .filter(|c| c.configured(state))
        .collect();
    if chats.is_empty() {
        return Err(ApiError::new(
            Code::Forbidden,
            "this server has no chat bot: an admin sets one up ([teams], [slack] or [discord])",
        ));
    }
    if chats == [Chat::Teams] {
        return crate::teams::recipient(state, to)
            .await
            .map(Recipient::Teams);
    }
    let email = to.to_owned();
    let wanted = chats.clone();
    let found = state
        .db
        .run(move |s| {
            let users = s.users_of_email(&email)?;
            for user in &users {
                // The link of theirs made last, in a chat this server has.
                let mut best: Option<(i64, Option<ChatLink>)> = None;
                for chat in &wanted {
                    let at = match chat {
                        Chat::Teams => s.teams_link(user)?.map(|l| (l.linked_at, None)),
                        _ => s
                            .chat_link(user, chat.as_str())?
                            .map(|l| (l.linked_at, Some(l))),
                    };
                    if let Some(at) = at
                        && best.as_ref().is_none_or(|b| at.0 > b.0)
                    {
                        best = Some(at);
                    }
                }
                if let Some((_, link)) = best {
                    return Ok((true, Some(link)));
                }
            }
            Ok((!users.is_empty(), None))
        })
        .await
        .map_err(|e| ApiError::new(Code::Internal, format!("reading the store: {e:#}")))?;
    match found {
        // Teams is theirs: its own finds which of them, as a message to Teams alone does.
        (_, Some(None)) => crate::teams::recipient(state, to)
            .await
            .map(Recipient::Teams),
        (_, Some(Some(link))) => Ok(Recipient::Linked(link)),
        (false, None) if chats.contains(&Chat::Teams) => crate::teams::recipient(state, to)
            .await
            .map(Recipient::Teams),
        (user, None) => {
            let names: Vec<&str> = chats.iter().map(|c| c.name()).collect();
            let names = match names.as_slice() {
                [one] => (*one).to_owned(),
                [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
                [] => String::new(),
            };
            Err(if user {
                ApiError::new(
                    Code::NotFound,
                    format!(
                        "{to} hasn't linked {names} to Salsa, so Salsa can't message them there"
                    ),
                )
            } else {
                ApiError::new(
                    Code::Forbidden,
                    format!(
                        "{to} isn't a Salsa user's email: name a Salsa user by their email, who \
                         linked {names}"
                    ),
                )
            })
        }
    }
}

/// Who sent a run's message, as its recipient reads it: the run's person's email or name.
pub(crate) async fn sender(state: &AppState, owner: &str) -> String {
    let who = owner.to_owned();
    state
        .db
        .run(move |s| Ok(s.user(&who)?.and_then(|u| u.email.or(u.name))))
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| {
            if owner == "dev" {
                "the dev user".to_owned()
            } else {
                owner.to_owned()
            }
        })
}

/// The heading of a run's message.
pub(crate) fn message_title(sender: &str) -> String {
    format!("A message from {sender}'s agent")
}

/// What a run's message says under its words.
pub(crate) const MESSAGE_FOOTER: &str =
    "Sent by an agent run in Salsa, once its person confirmed it.";

/// Sends a run's message to `to` in its chat, for `owner` (the run's person): once its policy
/// passed. Audited.
pub(crate) async fn message(
    state: &AppState,
    owner: &str,
    actor: &str,
    to: &Recipient,
    text: &str,
    link: Option<&str>,
) -> Result<(), ApiError> {
    let chat_link = match to {
        Recipient::Teams(to) => {
            return crate::teams::message(state, owner, actor, to, text, link).await;
        }
        Recipient::Linked(chat_link) => chat_link,
    };
    let chat = to.chat();
    let from = sender(state, owner).await;
    let sent = match chat {
        Chat::Slack => slack::send_message(state, chat_link, &from, text, link).await,
        Chat::Discord => discord::send_message(state, chat_link, &from, text, link).await,
        Chat::Teams => unreachable!("Teams' recipient is Recipient::Teams"),
    };
    sent.map_err(|why| {
        tracing::warn!(owner, to = %chat_link.principal, chat = chat.as_str(), "chat message not sent: {why}");
        ApiError::new(
            Code::Internal,
            format!("{} didn't take the message: {why}", chat.name()),
        )
    })?;
    tracing::info!(owner, to = %chat_link.principal, chat = chat.as_str(), "chat message sent");
    state.audit.append(
        actor,
        &chat_link.principal,
        Event::PersonMessaged {
            to: chat_link.principal.clone(),
            chat: chat.as_str(),
            chars: text.chars().count() as u64,
        },
    );
    Ok(())
}

#[cfg(test)]
mod tests;
