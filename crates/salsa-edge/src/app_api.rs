//! The operations under the API's conventions ([`Op`]): `me`, `target_list`, `target_get`,
//! `launch_create` and `ticket_redeem` here, and the admin's, the recordings', the runs' and the
//! rest in their own modules, with the `session` security scheme a browser's sign-in calls them
//! by.
//!
//! - **Errors** are RFC 9457 problem details ([`problem`]), `application/problem+json`, with the
//!   envelope's `code` and `retryable`, and `errors` naming each parameter or member that broke its
//!   rule. The agent API's operations keep the envelope.
//! - **The order**: the operation is found first ([`Op::find`]), then a foreign
//!   `Origin` is 403 (in `api::handle`), then the scheme the request uses:
//!   - an `Authorization` header is authenticated by it alone, as DPoP; it is 401 for an operation
//!     that doesn't take `dpop`, and the cookie is never read;
//!   - with none, an operation that takes `session` reads the cookie in login mode, after its
//!     `Sec-Fetch-Site` rule (`same-origin`, or `none` for a `GET`; a missing header is
//!     cross-site), and in `--dev` is the dev user;
//!   - with none, `ticket_redeem` (security `[]`) needs `Sec-Fetch-Site: same-origin` in login
//!     mode: its code is the credential.
//!   - `Authorization: Playback GRANT` is a playback grant's, which `recording_records`,
//!     `recording_checkpoint` and `recording_cast` alone take, for its recording; `Authorization:
//!     Files GRANT` (embed-terminal-files) a file grant's, which the operations on a session's
//!     files alone take, for its session. A request from an origin `[embed]` lists (which
//!     `api::handle` lets through to those) takes nothing else.
//!   - `Authorization: Guacamole SESSION` is a sign-in by
//!     Guacamole's encrypted JSON, from the iframe page at `/guacamole/`, which holds its session
//!     where a browser holds the cookie: `launch_create` alone takes it.
//! - **Kills and `[limits]`** apply to DPoP principals only, and a grant's: a person's calls
//!   aren't an agent's.
//! - **Nothing here is recorded** in a session: no operation names a handle.
//! - **Logs** never hold a cookie, a launch code or a ticket.

use axum::body::Body;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, RETRY_AFTER};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use salsa_control::Principal;
use salsa_control::inventory::{TargetKind, TargetQuery};
use salsa_control::store::rfc3339;
use salsa_control::ticket::{Jwk, Launch};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::AppState;
use crate::api::{ApiError, Code, FieldError, Format, json_object};
use crate::auth::{self, Authed};
use crate::http::Fetch;

#[cfg(test)]
pub(crate) mod tests;

/// The problem details' media type.
pub const PROBLEM_JSON: &str = "application/problem+json";
/// `limit`'s default and largest values.
pub const DEFAULT_LIMIT: usize = 50;
pub const MAX_LIMIT: usize = 200;
/// The longest `cursor`, in bytes.
pub const MAX_CURSOR: usize = 512;
/// The longest `q`, a target's name in a path, and a launch's or a redeem's values, in bytes.
pub const MAX_NAME: usize = 128;

/// One of the operations, found by its method and path under `/api/v1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Op {
    Me,
    TargetList,
    /// The folders a person browses.
    TargetGroupList,
    /// The path's `{name}` segment, still percent-encoded.
    TargetGet(String),
    LaunchCreate,
    TicketRedeem,
    /// One of the admin's, under `/api/v1/admin/`.
    Admin(crate::admin_api::AdminOp),
    /// The caller's preferences.
    PreferencesGet,
    PreferencesPut,
    /// The targets the caller opened last: the session scheme alone.
    RecentTargets,
    /// The caller's own passkeys: the session scheme alone.
    Passkey(crate::passkeys_api::PasskeyOp),
    /// The recordings.
    Recording(crate::recordings_api::RecordingOp),
    /// The live sessions' list (Live sessions and the audit log).
    LiveSessionList,
    /// A live session's thumbnail: the path's `{id}`, still
    /// percent-encoded.
    LiveSessionThumbnail(String),
    /// A file of the caller's own terminal session's target, downloaded or uploaded:
    /// the path's `{id}`, still percent-encoded. The session scheme alone.
    SessionFileDownload(String),
    SessionFileUpload(String),
    /// A session's files, folders and transfers, for the person who opened it: the session scheme
    /// or a file grant.
    Files(crate::files::api::FilesOp),
    /// The caller's own running session, shared to watch: the path's `{id}`,
    /// still percent-encoded. The session scheme alone.
    LiveSessionShare(String),
    /// A person's Ask about their own desktop's screen: whether they may
    /// (`GET`), and one asked (`POST`).
    LiveSessionAskGet(String),
    LiveSessionAsk(String),
    /// The audit log (Live sessions and the audit log).
    Audit(crate::audit_api::AuditOp),
    /// A person's own agents' access: their connected apps, connector
    /// tokens and kill switch, the session scheme alone.
    Mine(crate::me_agents_api::MeOp),
    /// A person's agent runs and the providers they may use (Agents in the app), and an embedder's
    /// backend's (the embed kit, with DPoP).
    Run(crate::runs_api::RunOp),
    /// A person's skills, and a service principal's.
    Skill(crate::skills_api::SkillOp),
    /// A person's browsers' push subscriptions: the session scheme alone.
    Push(crate::push_api::PushOp),
    /// A person's chat links: the session scheme alone.
    Chat(crate::chat_api::ChatOp),
    /// A clip said aloud, transcribed: a person's, and an
    /// embedder's backend's.
    SpeechTranscribe,
}

impl Op {
    /// The operation `method` and `path` name, if it is one of these.
    pub(crate) fn find(method: &Method, path: &str) -> Option<Self> {
        let rest = path.strip_prefix("/api/v1/")?;
        if let Some(admin) = rest.strip_prefix("admin/") {
            return crate::admin_api::AdminOp::find(method, admin).map(Self::Admin);
        }
        if let Some(passkeys) = rest.strip_prefix("me/passkeys") {
            return crate::passkeys_api::PasskeyOp::find(method, passkeys).map(Self::Passkey);
        }
        if let Some(push) = rest.strip_prefix("me/push-subscriptions") {
            return crate::push_api::PushOp::find(method, push).map(Self::Push);
        }
        if let Some(chat) = rest.strip_prefix("me/")
            && chat.starts_with("chats/")
        {
            return crate::chat_api::ChatOp::find(method, chat).map(Self::Chat);
        }
        if let Some(me) = rest.strip_prefix("me/")
            && let Some(op) = crate::me_agents_api::MeOp::find(method, me)
        {
            return Some(Self::Mine(op));
        }
        if let Some(op) = crate::runs_api::RunOp::find(method, rest) {
            return Some(Self::Run(op));
        }
        if let Some(op) = crate::skills_api::SkillOp::find(method, rest) {
            return Some(Self::Skill(op));
        }
        if let Some(recordings) = rest.strip_prefix("recordings")
            && (recordings.is_empty() || recordings.starts_with('/'))
        {
            return crate::recordings_api::RecordingOp::find(method, recordings)
                .map(Self::Recording);
        }
        if let Some(audit) = rest.strip_prefix("audit")
            && (audit.is_empty() || audit.starts_with('/'))
        {
            return crate::audit_api::AuditOp::find(method, audit).map(Self::Audit);
        }
        if let Some(id) = rest
            .strip_prefix("live-sessions/")
            .and_then(|r| r.strip_suffix("/thumbnail"))
            && !id.is_empty()
            && !id.contains('/')
        {
            return (method == Method::GET).then(|| Self::LiveSessionThumbnail(id.to_owned()));
        }
        if let Some(id) = rest
            .strip_prefix("live-sessions/")
            .and_then(|r| r.strip_suffix("/share"))
            && !id.is_empty()
            && !id.contains('/')
        {
            return (method == Method::POST).then(|| Self::LiveSessionShare(id.to_owned()));
        }
        if let Some(id) = rest
            .strip_prefix("live-sessions/")
            .and_then(|r| r.strip_suffix("/ask"))
            && !id.is_empty()
            && !id.contains('/')
        {
            return match *method {
                Method::GET => Some(Self::LiveSessionAskGet(id.to_owned())),
                Method::POST => Some(Self::LiveSessionAsk(id.to_owned())),
                _ => None,
            };
        }
        if let Some(files) = rest
            .strip_prefix("live-sessions/")
            .and_then(|r| crate::files::api::FilesOp::find(method, r))
        {
            return Some(Self::Files(files));
        }
        if let Some(id) = rest
            .strip_prefix("live-sessions/")
            .and_then(|r| r.strip_suffix("/file"))
            && !id.is_empty()
            && !id.contains('/')
        {
            return match *method {
                Method::GET => Some(Self::SessionFileDownload(id.to_owned())),
                Method::POST => Some(Self::SessionFileUpload(id.to_owned())),
                _ => None,
            };
        }
        match (method, rest) {
            (&Method::GET, "live-sessions") => Some(Self::LiveSessionList),
            (&Method::GET, "me") => Some(Self::Me),
            (&Method::GET, "me/preferences") => Some(Self::PreferencesGet),
            (&Method::PUT, "me/preferences") => Some(Self::PreferencesPut),
            (&Method::GET, "me/recent-targets") => Some(Self::RecentTargets),
            (&Method::GET, "targets") => Some(Self::TargetList),
            (&Method::GET, "target-groups") => Some(Self::TargetGroupList),
            (&Method::POST, "launches") => Some(Self::LaunchCreate),
            (&Method::POST, "tickets") => Some(Self::TicketRedeem),
            (&Method::POST, "speech/transcriptions") => Some(Self::SpeechTranscribe),
            (&Method::GET, _) => match rest.strip_prefix("targets/") {
                Some(name) if !name.contains('/') => Some(Self::TargetGet(name.to_owned())),
                _ => None,
            },
            _ => None,
        }
    }

    pub(crate) fn id(&self) -> &'static str {
        match self {
            Self::Me => "me",
            Self::TargetList => "target_list",
            Self::TargetGroupList => "target_group_list",
            Self::TargetGet(_) => "target_get",
            Self::LaunchCreate => "launch_create",
            Self::TicketRedeem => "ticket_redeem",
            Self::Admin(admin) => admin.id(),
            Self::PreferencesGet => "preferences_get",
            Self::PreferencesPut => "preferences_put",
            Self::RecentTargets => "recent_target_list",
            Self::Passkey(op) => op.id(),
            Self::Recording(op) => op.id(),
            Self::LiveSessionList => "live_session_list",
            Self::LiveSessionThumbnail(_) => "live_session_thumbnail",
            Self::SessionFileDownload(_) => "session_file_download",
            Self::SessionFileUpload(_) => "session_file_upload",
            Self::Files(op) => op.id(),
            Self::LiveSessionShare(_) => "live_session_share",
            Self::LiveSessionAskGet(_) => "live_session_ask_get",
            Self::LiveSessionAsk(_) => "live_session_ask",
            Self::Audit(op) => op.id(),
            Self::Mine(op) => op.id(),
            Self::Run(op) => op.id(),
            Self::Skill(op) => op.id(),
            Self::Push(op) => op.id(),
            Self::Chat(op) => op.id(),
            Self::SpeechTranscribe => "speech_transcribe",
        }
    }

    /// Whether its security names `dpop`.
    fn takes_dpop(&self) -> bool {
        matches!(
            self,
            Self::Me
                | Self::TargetList
                | Self::TargetGroupList
                | Self::TargetGet(_)
                | Self::Admin(_)
                | Self::PreferencesGet
                | Self::PreferencesPut
                | Self::Recording(_)
                | Self::LiveSessionList
                | Self::LiveSessionThumbnail(_)
                | Self::Audit(_)
                | Self::Run(_)
                | Self::Skill(_)
                | Self::SpeechTranscribe
                // An embedder's backend pauses and hands back its runs' sessions.
                | Self::Mine(crate::me_agents_api::MeOp::SessionLease(_))
        )
    }

    /// Whether its security names `session`.
    fn takes_session(&self) -> bool {
        !matches!(self, Self::TicketRedeem)
    }
}

/// Who calls, by how the request was authenticated.
#[derive(Debug)]
enum Caller {
    /// A DPoP-bound access token and its proof: a service principal, or `--dev`'s dev principal.
    Dpop(Principal),
    /// Login mode's sign-in cookie.
    Session(Authed),
    /// `--dev`'s browser: a same-origin request with no credentials.
    DevBrowser,
    /// No credentials at all: `ticket_redeem`, whose code is the credential.
    Code,
    /// A playback grant: `recording_records`, `recording_checkpoint` or `recording_cast` of
    /// the grant's recording, as the principal that asked for it; or a file grant
    /// (embed-terminal-files): `session_file_download` or `session_file_upload` of its session.
    Grant(Principal),
}

impl Caller {
    /// The sign-in session, for a browser's signed-in user.
    fn session(&self) -> Option<&Authed> {
        match self {
            Self::Session(authed) => Some(authed),
            _ => None,
        }
    }

    /// The principal, unless the operation takes no credentials.
    fn principal(&self) -> Option<Principal> {
        match self {
            Self::Dpop(p) | Self::Grant(p) => Some(p.clone()),
            Self::Session(authed) => Some(Principal::User(authed.user_id.clone())),
            Self::DevBrowser => Some(Principal::Dev),
            Self::Code => None,
        }
    }
}

/// One of the operations, after `api::handle`'s `Origin` check: `cross` when the request
/// comes from an origin `[embed]` lists, which only a playback or a file grant may make.
pub(crate) async fn handle(
    state: &AppState,
    op: Op,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
    cross: bool,
) -> Response {
    // An operation on a session another node holds is carried there whole, and
    // that node checks the caller.
    let body = match crate::relay::carry_api(state, &op, method, uri, headers, body).await {
        Ok(carried) => return carried,
        Err(body) => body,
    };
    let caller = match authenticate(state, &op, method, uri, headers, cross).await {
        Ok(caller) => caller,
        Err(refused) => return *refused,
    };
    let call = serve(state, &op, &caller, uri, headers, body);
    let answer = match &caller {
        Caller::Dpop(p) | Caller::Grant(p) => crate::kills::admit(state, p.id(), call, Err).await,
        _ => call.await,
    };
    answer.unwrap_or_else(problem)
}

/// The scheme the request uses, by the operation's security.
async fn authenticate(
    state: &AppState,
    op: &Op,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    cross: bool,
) -> Result<Caller, Box<Response>> {
    // A playback grant reads its recording's records, checkpoint or cast, and
    // nothing else; from an origin `[embed]` lists, it is the only credential taken.
    if let Some(secret) = crate::embed::playback::sent(headers) {
        let Some(id) = (match op {
            Op::Recording(op) => crate::embed::playback::readable(op),
            _ => None,
        }) else {
            return Err(Box::new(problem(ApiError::new(
                Code::Unauthenticated,
                format!(
                    "{} takes no playback grant: only recording_records, recording_checkpoint and \
                     recording_cast do",
                    op.id()
                ),
            ))));
        };
        return match crate::embed::playback::authenticate(state, secret, id).await {
            Ok(principal) => Ok(Caller::Grant(principal)),
            Err(refusal) => Err(Box::new(problem(refusal))),
        };
    }
    // A download's own address, for a page with no cookie here: its key reads it, and nothing else.
    if let Op::Files(files) = op
        && let Some(key) = crate::files::api::key_of(files, uri)
    {
        return crate::files::api::by_key(state, files, &key)
            .await
            .map(Caller::Grant)
            .map_err(|refusal| Box::new(problem(refusal)));
    }
    // A file grant (embed-terminal-files) moves its embed session's files, and nothing else; from
    // an origin `[embed]` lists, it is the only credential those two operations take.
    if let Some(secret) = crate::embed::files::sent(headers) {
        let Some(raw) = (match op {
            Op::SessionFileDownload(raw) | Op::SessionFileUpload(raw) => Some(raw),
            Op::Files(op) if op.is_lent() => Some(&op.session),
            _ => None,
        }) else {
            return Err(Box::new(problem(ApiError::new(
                Code::Unauthenticated,
                format!(
                    "{} takes no file grant: only the operations on a session's files do",
                    op.id()
                ),
            ))));
        };
        let session = percent_decode(raw).unwrap_or_default();
        return match crate::embed::files::authenticate(state, secret, &session).await {
            Ok(principal) => Ok(Caller::Grant(principal)),
            Err(refusal) => Err(Box::new(problem(refusal))),
        };
    }
    if cross {
        return Err(Box::new(problem(ApiError::new(
            Code::Forbidden,
            "from an embedding origin, a recording is read with a playback grant alone \
             (Authorization: Playback GRANT, from embed_playback), and a session's file moved \
             with a file grant alone (Authorization: Files GRANT, from embed_files)",
        ))));
    }
    // A sign-in by Guacamole's encrypted JSON in the iframe page, which has no cookie:
    // its session, for `launch_create` alone.
    if let Some(session) = crate::guacamole_json::sent(headers) {
        // Only Salsa's own page holds it: login mode's rule for a call with the cookie holds, as
        // `launch_create`'s 403 says.
        if let Some(login) = &state.login
            && !crate::http::fetch_allowed(Fetch::SameOrigin, login, headers)
        {
            return Err(Box::new(problem(ApiError::new(
                Code::Forbidden,
                "a Guacamole sign-in's request must come from Salsa's own page at /guacamole/ \
                 (Sec-Fetch-Site: same-origin)",
            ))));
        }
        return match crate::guacamole_json::authenticate(state, op, session).await {
            Ok(authed) => Ok(Caller::Session(authed)),
            Err(refusal) => Err(Box::new(problem(refusal))),
        };
    }
    if headers.contains_key(AUTHORIZATION) {
        // An Authorization header is authenticated by it alone: never by the cookie.
        if !op.takes_dpop() {
            return Err(Box::new(problem(ApiError::new(
                Code::Unauthenticated,
                format!(
                    "{} takes no Authorization header: a browser calls it with its sign-in \
                     session{}",
                    op.id(),
                    if op.takes_session() {
                        ""
                    } else {
                        " or with nothing but its code"
                    }
                ),
            ))));
        }
        return match crate::oauth::authenticate(state, method, uri, headers).await {
            Ok(principal) => Ok(Caller::Dpop(principal)),
            Err(refusal) => Err(Box::new(refusal.response_as(Format::Problem))),
        };
    }
    let forbidden = || {
        Box::new(problem(ApiError::new(
            Code::Forbidden,
            if headers.contains_key("sec-fetch-site") || headers.contains_key("cookie") {
                "a browser's request must come from Salsa's own pages (Sec-Fetch-Site: same-origin)"
            } else {
                "the request has no credentials: a program signs each one as a service principal \
                 (Authorization: DPoP and a DPoP proof, which the SDKs and `salsa headers` make), \
                 and a browser's comes from Salsa's own pages (Sec-Fetch-Site: same-origin)"
            },
        )))
    };
    // Login mode's `Sec-Fetch-Site` rule: a typed URL or a bookmark (`none`) only for a GET with
    // the cookie.
    let rule = if op.takes_session() && method == Method::GET {
        Fetch::SameOriginOrNone
    } else {
        Fetch::SameOrigin
    };
    let Some(login) = &state.login else {
        if !op.takes_session() {
            return Ok(Caller::Code);
        }
        // `--dev`'s browser: a browser's request names its site, and one from another
        // site is refused as in login mode; a request without the header (a tool's) is the dev
        // user.
        let site = headers.get(crate::http::SEC_FETCH_SITE);
        if site.is_some() && !crate::http::site_allowed(rule, headers) {
            return Err(forbidden());
        }
        return Ok(Caller::DevBrowser);
    };
    if !crate::http::fetch_allowed(rule, login, headers) {
        return Err(forbidden());
    }
    if !op.takes_session() {
        return Ok(Caller::Code);
    }
    match auth::signed_in(state, headers).await {
        // A sign-in by Guacamole's encrypted JSON calls only what opens its
        // connections.
        Ok(Some(authed))
            if authed.method == salsa_control::guacamole::json::store::METHOD
                && !crate::guacamole_json::allows(op) =>
        {
            Err(Box::new(problem(ApiError::new(
                Code::Forbidden,
                crate::guacamole_json::NOT_ALLOWED,
            ))))
        }
        Ok(Some(authed)) => Ok(Caller::Session(authed)),
        Ok(None) => Err(Box::new(problem(ApiError::new(
            Code::Unauthenticated,
            "sign in first: no live sign-in session, and no Authorization header",
        )))),
        Err(e) => Err(Box::new(problem(ApiError::store_failed(e)))),
    }
}

/// The operation, for its caller.
async fn serve(
    state: &AppState,
    op: &Op,
    caller: &Caller,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let principal = || {
        caller
            .principal()
            .ok_or_else(|| ApiError::new(Code::Internal, "no principal"))
    };
    let answer = match op {
        Op::Admin(admin) => {
            return crate::admin_api::serve(state, admin, principal()?, uri, headers, body).await;
        }
        Op::PreferencesGet => return crate::prefs_api::get(state, principal()?, uri).await,
        Op::Passkey(op) => {
            return crate::passkeys_api::serve(state, op, caller.session(), uri, headers, body)
                .await;
        }
        Op::PreferencesPut => {
            return crate::prefs_api::put(state, principal()?, uri, headers, body).await;
        }
        Op::Recording(op) => {
            return crate::recordings_api::serve(state, op, principal()?, uri, headers).await;
        }
        Op::LiveSessionList => {
            return crate::live_api::list(state, &principal()?, uri).await;
        }
        Op::LiveSessionThumbnail(raw) => {
            return crate::live_api::thumbnail(state, &principal()?, raw, uri, headers).await;
        }
        Op::SessionFileDownload(raw) => {
            return crate::files::download(state, &principal()?, raw, uri).await;
        }
        Op::SessionFileUpload(raw) => {
            return crate::files::upload(state, &principal()?, raw, uri, headers, body).await;
        }
        Op::Files(op) => {
            let embed = matches!(caller, Caller::Grant(_));
            return crate::files::api::serve(state, op, &principal()?, embed, uri, headers, body)
                .await;
        }
        Op::LiveSessionShare(raw) => {
            return crate::live_api::share(state, &principal()?, raw, uri).await;
        }
        Op::LiveSessionAskGet(raw) => {
            return crate::runs_api::ask_get(state, &principal()?, raw, uri).await;
        }
        Op::LiveSessionAsk(raw) => {
            return crate::runs_api::ask(state, &principal()?, raw, uri, headers, body).await;
        }
        Op::Audit(op) => return crate::audit_api::serve(state, op, principal()?, uri).await,
        Op::Run(op) => {
            return crate::runs_api::serve(state, op, principal()?, uri, headers, body).await;
        }
        Op::Skill(op) => {
            return crate::skills_api::serve(state, op, principal()?, uri, headers, body).await;
        }
        Op::SpeechTranscribe => {
            let answer =
                crate::speech_api::transcribe(state, &principal()?, uri, headers, body).await?;
            return Ok(axum::Json(answer).into_response());
        }
        Op::Push(op) => {
            return crate::push_api::serve(state, op, principal()?, uri, headers, body).await;
        }
        Op::Chat(op) => {
            return crate::chat_api::serve(state, *op, principal()?, uri, headers).await;
        }
        Op::Mine(op) => {
            return crate::me_agents_api::serve(
                state,
                op,
                principal()?,
                caller.session(),
                uri,
                headers,
                body,
            )
            .await;
        }
        Op::Me => {
            no_query(uri, "me")?;
            me(state, caller).await?
        }
        Op::TargetList => target_list(state, principal()?, uri).await?,
        Op::TargetGroupList => crate::groups_api::usable_list(state, principal()?, uri).await?,
        Op::RecentTargets => recent_targets(state, principal()?, uri).await?,
        Op::TargetGet(raw) => {
            no_query(uri, "target_get")?;
            target_get(state, principal()?, raw).await?
        }
        Op::LaunchCreate => {
            let login = caller.session().map(|authed| authed.login.clone());
            launch_create(state, principal()?, login, uri, headers, body).await?
        }
        Op::TicketRedeem => ticket_redeem(state, uri, headers, body).await?,
    };
    Ok(axum::Json(answer).into_response())
}

// ---------------------------------------------------------------------------------------------
// Problem details

/// The reason phrase RFC 9110 gives `status`.
fn title(status: StatusCode) -> &'static str {
    match status.as_u16() {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        410 => "Gone",
        412 => "Precondition Failed",
        413 => "Content Too Large",
        428 => "Precondition Required",
        429 => "Too Many Requests",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    }
}

/// `e` as problem details: `{type, title, status, detail, code, retryable,
/// errors}`, every member present; `errors` non-null exactly for `invalid_request`.
pub(crate) fn problem(e: ApiError) -> Response {
    let status = e.code.status();
    let errors = if e.code.as_str() == "invalid_request" {
        let mut fields = e.fields.clone();
        if fields.is_empty() {
            // A body that isn't a JSON object, or one over its limit: the whole body.
            fields.push(FieldError {
                place: "body",
                name: String::new(),
                detail: e.message.clone(),
            });
        }
        Value::Array(
            fields
                .into_iter()
                .map(|f| json!({"in": f.place, "name": f.name, "detail": f.detail}))
                .collect(),
        )
    } else {
        Value::Null
    };
    let body = json!({
        "type": "about:blank",
        "title": title(status),
        "status": status.as_u16(),
        "detail": e.message,
        "code": e.code.as_str(),
        "retryable": e.retryable(),
        "errors": errors,
    });
    let mut response = (
        status,
        [(CONTENT_TYPE, HeaderValue::from_static(PROBLEM_JSON))],
        body.to_string(),
    )
        .into_response();
    if let Some(limited) = e.limited {
        response
            .headers_mut()
            .insert(RETRY_AFTER, HeaderValue::from(limited.retry_after));
    }
    response
}

pub(crate) fn query_error(name: &str, detail: impl Into<String>) -> FieldError {
    FieldError {
        place: "query",
        name: name.to_owned(),
        detail: detail.into(),
    }
}

pub(crate) fn body_error(pointer: &str, detail: impl Into<String>) -> FieldError {
    FieldError {
        place: "body",
        name: pointer.to_owned(),
        detail: detail.into(),
    }
}

/// The query's parameters, decoded, each by its name: an error for each name `allowed` doesn't
/// list, and for each given more than once.
pub(crate) fn query_params<'a>(
    uri: &Uri,
    op: &str,
    allowed: &[&'a str],
    errors: &mut Vec<FieldError>,
) -> Vec<(&'a str, String)> {
    let mut seen: Vec<(String, usize)> = Vec::new();
    let pairs: Vec<(String, String)> =
        url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes())
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
    for (name, _) in &pairs {
        match seen.iter_mut().find(|(n, _)| n == name) {
            Some((_, count)) => *count += 1,
            None => seen.push((name.clone(), 1)),
        }
    }
    for (name, count) in &seen {
        if !allowed.contains(&name.as_str()) {
            errors.push(query_error(name, format!("isn't a parameter of {op}")));
        } else if *count > 1 {
            errors.push(query_error(name, "is given more than once"));
        }
    }
    pairs
        .into_iter()
        .filter_map(|(name, value)| {
            let known = allowed.iter().find(|a| **a == name)?;
            (seen.iter().any(|(n, c)| *n == name && *c == 1)).then_some((*known, value))
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// me

/// `GET /me`: who calls.
async fn me(state: &AppState, caller: &Caller) -> Result<Value, ApiError> {
    let dev = |method: &str| {
        json!({"id": "dev", "kind": "dev", "name": "dev", "email": null, "roles": [],
               "method": method, "expires_at": null, "admin": true, "auditor": true,
               "sysadmin": false})
    };
    match caller {
        Caller::DevBrowser => Ok(dev("dev")),
        Caller::Dpop(Principal::Dev) => Ok(dev("dpop")),
        // A sign-in by Guacamole's encrypted JSON: named by its username
        // and its key, with no role, and nothing of an admin's.
        Caller::Session(authed)
            if authed.method == salsa_control::guacamole::json::store::METHOD =>
        {
            let id = authed.user_id.clone();
            let found = state
                .db
                .run(move |s| s.guacamole_json_find(&id))
                .await
                .map_err(ApiError::store_failed)?;
            let Some(sign_in) = found else {
                return Err(ApiError::new(Code::Unauthenticated, "sign in first"));
            };
            Ok(json!({
                "id": sign_in.id, "kind": "guacamole_json", "name": sign_in.display(),
                "email": null, "roles": [], "method": authed.method,
                "expires_at": rfc3339(authed.expires_at), "admin": false, "auditor": false,
                "sysadmin": false,
            }))
        }
        Caller::Session(authed) => {
            let id = authed.user_id.clone();
            let found = state
                .db
                .run(move |s| Ok((s.user(&id)?, s.roles_of(&id)?)))
                .await
                .map_err(ApiError::store_failed)?;
            let (Some(user), roles) = found else {
                return Err(ApiError::new(Code::Unauthenticated, "sign in first"));
            };
            // Admin roles: `admin` is whether the admin API is theirs, and `sysadmin` whether
            // it is as a sysadmin, who gives and takes away no role that makes a kind of admin.
            let admin = crate::admin_api::Admin::of(state, &roles);
            // Whether they read every recording, as `plays` decides.
            let auditor = crate::recording::reads_every(state, &roles);
            Ok(json!({
                "id": user.id, "kind": "user", "name": user.name, "email": user.email,
                "roles": roles, "method": authed.method,
                "expires_at": rfc3339(authed.expires_at), "admin": admin.is_some(),
                "auditor": auditor,
                "sysadmin": matches!(admin, Some(crate::admin_api::Admin::Sysadmin(_))),
            }))
        }
        Caller::Dpop(Principal::Service(id)) => {
            let id = id.clone();
            let found = state
                .db
                .run(move |s| match s.principal_name(&id)? {
                    Some(name) => s.principal_named(&name),
                    None => Ok(None),
                })
                .await
                .map_err(ApiError::store_failed)?;
            let Some(sp) = found else {
                return Err(ApiError::new(
                    Code::Unauthenticated,
                    "the access token's service principal no longer exists",
                ));
            };
            let mut roles = sp.roles;
            roles.sort();
            let admin = crate::admin_api::Admin::of(state, &roles);
            Ok(json!({
                "id": sp.id, "kind": "service", "name": sp.name, "email": null,
                "roles": roles, "method": "dpop", "expires_at": null, "admin": admin.is_some(),
                "auditor": admin == Some(crate::admin_api::Admin::Full),
                "sysadmin": matches!(admin, Some(crate::admin_api::Admin::Sysadmin(_))),
            }))
        }
        _ => Err(ApiError::new(Code::Internal, "an unexpected caller")),
    }
}

// ---------------------------------------------------------------------------------------------
// Targets

/// `target_list`'s query, validated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListQuery {
    pub(crate) q: Option<String>,
    pub(crate) kind: Option<TargetKind>,
    pub(crate) limit: usize,
    /// The cursor's key: items come after it.
    pub(crate) after: Option<String>,
    /// The folder whose targets alone are listed, with its subfolders' when
    /// `deep`.
    pub(crate) group: Option<String>,
    pub(crate) deep: bool,
    /// The role whose targets alone are listed (`admin_target_list`'s).
    pub(crate) role: Option<String>,
}

/// What a cursor belongs to: a digest of the query's filters (a cursor used with
/// other filters is refused). The server's form, not a contract.
fn filters_digest(filters: &Value) -> String {
    let digest = Sha256::digest(filters.to_string().as_bytes());
    salsa_ipc::hex(&digest[..8])
}

/// The cursor after `key`, for the query's filters: base64url of `{"v": 1, "after", "f"}`.
pub(crate) fn cursor(key: &str, q: Option<&str>, kind: Option<&str>) -> String {
    cursor_for(key, &json!([q, kind]))
}

/// The cursor after `key`, for `filters` (any JSON naming them all, as given): the recordings' list
/// has six.
pub(crate) fn cursor_for(key: &str, filters: &Value) -> String {
    let inner = json!({"v": 1, "after": key, "f": filters_digest(filters)});
    URL_SAFE_NO_PAD.encode(inner.to_string())
}

/// A cursor's key, if `text` is one this server made for `filters` (as [`cursor_for`] made it);
/// else why not, `other` when it was made for other filters.
fn cursor_key_for(
    text: &str,
    filters: &Value,
    other: &'static str,
) -> Result<String, &'static str> {
    if text.len() > MAX_CURSOR {
        return Err("is over 512 bytes");
    }
    let parsed = URL_SAFE_NO_PAD
        .decode(text)
        .ok()
        .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok());
    let Some(Value::Object(fields)) = parsed else {
        return Err("isn't a cursor this server gave");
    };
    let (Some(1), Some(Value::String(after)), Some(Value::String(f)), 3) = (
        fields.get("v").and_then(Value::as_u64),
        fields.get("after"),
        fields.get("f"),
        fields.len(),
    ) else {
        return Err("isn't a cursor this server gave");
    };
    if *f != filters_digest(filters) {
        return Err(other);
    }
    Ok(after.clone())
}

/// `target_list`'s query, and `admin_target_list`'s: `q`, `kind`,
/// `limit` and `cursor`; and a folder's, `group` and `deep`; and the admin's, a
/// role's, `role`.
pub(crate) fn list_query(uri: &Uri, op: &str) -> Result<ListQuery, ApiError> {
    let mut errors = Vec::new();
    let known: &[&str] = if op == "admin_target_list" {
        &["q", "kind", "limit", "cursor", "group", "deep", "role"]
    } else {
        &["q", "kind", "limit", "cursor", "group", "deep"]
    };
    let params = query_params(uri, op, known, &mut errors);
    let get = |name: &str| {
        params
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    };
    let (q, kind_text) = (get("q"), get("kind"));
    let mut query = ListQuery {
        q: None,
        kind: None,
        limit: DEFAULT_LIMIT,
        after: None,
        group: None,
        deep: false,
        role: None,
    };
    if let Some(role) = get("role") {
        if salsa_control::validate::valid_name(role) {
            query.role = Some(role.to_owned());
        } else {
            errors.push(query_error("role", "must match ^[a-z0-9][a-z0-9-]{0,62}$"));
        }
    }
    if let Some(group) = get("group") {
        match salsa_control::groups::check_path("group", group) {
            Ok(()) => query.group = Some(group.to_owned()),
            Err(why) => errors.push(query_error("group", why)),
        }
    }
    match get("deep") {
        None | Some("false") => {}
        Some("true") if get("group").is_some() => query.deep = true,
        Some("true") => errors.push(query_error("deep", "is for a group: give group too")),
        Some(_) => errors.push(query_error("deep", "must be true or false")),
    }
    if let Some(q) = q {
        if q.is_empty() || q.len() > MAX_NAME {
            errors.push(query_error("q", "must be 1–128 bytes"));
        } else {
            query.q = Some(q.to_owned());
        }
    }
    if let Some(kind) = kind_text {
        match TargetKind::parse(kind) {
            Some(kind) => query.kind = Some(kind),
            None => errors.push(query_error("kind", "must be ssh, vnc or rdp")),
        }
    }
    (query.limit, query.after) = match (get("group"), get("role")) {
        // A folder's or a role's cursor belongs to it too; one of neither, to `q` and `kind` alone.
        (None, None) => paging(get, q, kind_text, &mut errors),
        (group, role) => paging_for(
            get,
            &query.filters(q, kind_text, group, role),
            "belongs to another query: use it with the same q, kind, group, deep and role it came with",
            &mut errors,
        ),
    };
    if errors.is_empty() {
        Ok(query)
    } else {
        Err(ApiError::fields(errors))
    }
}

/// A list's `limit` and `cursor` through `get`, the cursor belonging to the filters
/// `q` and `kind`: the limit (the default if none is given) and the cursor's key. A bad one is
/// added to `errors`.
pub(crate) fn paging<'a>(
    get: impl Fn(&str) -> Option<&'a str>,
    q: Option<&str>,
    kind: Option<&str>,
    errors: &mut Vec<FieldError>,
) -> (usize, Option<String>) {
    paging_for(
        get,
        &json!([q, kind]),
        "belongs to another query: use it with the same q and kind it came with",
        errors,
    )
}

/// A `limit` query parameter: decimal digits alone, from 1 to `max`; `default` if `text` is `None`.
/// A bad one is added to `errors` (and `default` answered).
fn limit_param(
    text: Option<&str>,
    default: usize,
    max: usize,
    errors: &mut Vec<FieldError>,
) -> usize {
    let Some(text) = text else {
        return default;
    };
    match text.parse::<usize>() {
        Ok(n) if text.bytes().all(|b| b.is_ascii_digit()) && (1..=max).contains(&n) => n,
        _ => {
            errors.push(query_error(
                "limit",
                format!("must be an integer from 1 to {max}"),
            ));
            default
        }
    }
}

/// [`paging`] for a cursor belonging to `filters`, as [`cursor_for`] made it; `other` says why one
/// made for other filters is refused.
pub(crate) fn paging_for<'a>(
    get: impl Fn(&str) -> Option<&'a str>,
    filters: &Value,
    other: &'static str,
    errors: &mut Vec<FieldError>,
) -> (usize, Option<String>) {
    let limit = limit_param(get("limit"), DEFAULT_LIMIT, MAX_LIMIT, errors);
    let mut after = None;
    if let Some(text) = get("cursor") {
        match cursor_key_for(text, filters, other) {
            Ok(key) => after = Some(key),
            Err(why) => errors.push(query_error("cursor", why)),
        }
    }
    (limit, after)
}

impl ListQuery {
    /// The store's query for this one's page and one row more, which says whether there is a next
    /// page (the filters, the search and the order are the store's).
    pub(crate) fn store_query(&self) -> TargetQuery<'_> {
        TargetQuery {
            deep: self.deep,
            group: self.group.as_deref(),
            q: self.q.as_deref(),
            kind: self.kind,
            after: self.after.as_deref(),
            limit: self.limit.saturating_add(1),
            role: self.role.as_deref(),
        }
    }

    /// What a cursor of a folder's or a role's list belongs to: its filters, a role's a fifth.
    fn filters(
        &self,
        q: Option<&str>,
        kind: Option<&str>,
        group: Option<&str>,
        role: Option<&str>,
    ) -> Value {
        match role {
            None => json!([q, kind, group, self.deep]),
            Some(role) => json!([q, kind, group, self.deep, role]),
        }
    }

    /// A cursor after `key` for this query's filters.
    pub(crate) fn cursor(&self, key: &str) -> String {
        let kind = self.kind.map(TargetKind::as_str);
        let (q, group, role) = (
            self.q.as_deref(),
            self.group.as_deref(),
            self.role.as_deref(),
        );
        match (group, role) {
            (None, None) => cursor(key, q, kind),
            _ => cursor_for(key, &self.filters(q, kind, group, role)),
        }
    }
}

/// A page of `items` (sorted by key) after the query's cursor: `{items, next_cursor}`.
pub(crate) fn page<T>(
    items: Vec<(String, T)>,
    after: Option<&str>,
    limit: usize,
    next: impl Fn(&str) -> String,
    show: impl Fn(String, T) -> Value,
) -> Value {
    let (shown, next_cursor) = page_of(items, after, limit, next);
    let items: Vec<Value> = shown
        .into_iter()
        .map(|(key, item)| show(key, item))
        .collect();
    json!({"items": items, "next_cursor": next_cursor})
}

/// The `limit` of `items` (sorted by key) after the query's cursor, and the cursor after them when
/// there are more: [`page`]'s, for a list that does more with its page before showing it.
pub(crate) fn page_of<T>(
    items: Vec<(String, T)>,
    after: Option<&str>,
    limit: usize,
    next: impl Fn(&str) -> String,
) -> (Vec<(String, T)>, Option<String>) {
    let mut rest = items
        .into_iter()
        .filter(|(key, _)| after.is_none_or(|a| key.as_bytes() > a.as_bytes()));
    let shown: Vec<(String, T)> = rest.by_ref().take(limit).collect();
    let next_cursor = match (rest.next().is_some(), shown.last()) {
        (true, Some((last, _))) => Some(next(last)),
        _ => None,
    };
    (shown, next_cursor)
}

/// `GET /targets`: the targets the caller may use, by name in byte order, filtered and paged.
async fn target_list(state: &AppState, principal: Principal, uri: &Uri) -> Result<Value, ApiError> {
    let query = list_query(uri, "target_list")?;
    let asked = query.clone();
    let rows = state
        .db
        .run(move |s| s.usable_targets_page(&principal, &asked.store_query()))
        .await
        .map_err(ApiError::store_failed)?;
    // The store read the page after the cursor and one row more.
    Ok(page(
        rows.into_iter().map(|t| (t.name.clone(), t)).collect(),
        None,
        query.limit,
        |last| query.cursor(last),
        |_, t| usable_item(&t, None),
    ))
}

/// A usable target as a list shows it: `{name, kind, host}`, `opened_at` for a recent one, and
/// `group`, its folder or null.
fn usable_item(t: &salsa_control::inventory::UsableTarget, opened_at: Option<String>) -> Value {
    let mut item = json!({"name": t.name, "kind": t.kind.as_str(), "host": t.host});
    if let Some(at) = opened_at {
        item["opened_at"] = json!(at);
    }
    item["group"] = json!(t.group);
    item
}

/// `recent_target_list`'s `limit`: its default and largest values.
pub const RECENT_DEFAULT: usize = 6;
pub const RECENT_MAX: usize = 50;

/// `GET /me/recent-targets`: the targets the caller opened last (the audit log's `session.opened`
/// entries of a person's own sessions), newest first, each once, of those it may use now.
async fn recent_targets(
    state: &AppState,
    principal: Principal,
    uri: &Uri,
) -> Result<Value, ApiError> {
    let mut errors = Vec::new();
    let params = query_params(uri, "recent_target_list", &["limit"], &mut errors);
    let text = params
        .iter()
        .find(|(n, _)| *n == "limit")
        .map(|(_, v)| v.as_str());
    let limit = limit_param(text, RECENT_DEFAULT, RECENT_MAX, &mut errors);
    if !errors.is_empty() {
        return Err(ApiError::fields(errors));
    }
    let recent = state
        .db
        .run(move |s| s.recent_usable_targets(&principal, limit))
        .await
        .map_err(ApiError::store_failed)?;
    let items: Vec<Value> = recent
        .into_iter()
        .map(|(t, at)| usable_item(&t, Some(at)))
        .collect();
    Ok(json!({ "items": items }))
}

/// `%XX`-decoding of a path or a segment, if it is valid UTF-8 after.
pub(crate) fn percent_decode(segment: &str) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `GET /targets/{name}`: one the caller may use; anything else is 404, alike.
async fn target_get(state: &AppState, principal: Principal, raw: &str) -> Result<Value, ApiError> {
    let name = percent_decode(raw).filter(|n| !n.is_empty() && n.len() <= MAX_NAME);
    let not_found =
        |name: &str| ApiError::new(Code::NotFound, format!("no target {name} that you may use"));
    let Some(name) = name else {
        return Err(not_found(raw.get(..MAX_NAME).unwrap_or("of that name")));
    };
    let lookup = name.clone();
    let target = state
        .db
        .run(move |s| s.usable_target(&principal, &lookup))
        .await
        .map_err(ApiError::store_failed)?
        .ok_or_else(|| not_found(&name))?;
    // Its file transfers: the app offers only what it allows.
    let files = target.files.mode();
    Ok(json!({"name": target.name, "kind": target.kind.as_str(), "files": files}))
}

// ---------------------------------------------------------------------------------------------
// The launch and its redeem

/// A query on an operation that takes none (`me`, `target_get`, `launch_create` and
/// `ticket_redeem`): each parameter is 400, as the conventions' filters rule says.
pub(crate) fn no_query(uri: &Uri, op: &str) -> Result<(), ApiError> {
    let mut errors = Vec::new();
    query_params(uri, op, &[], &mut errors);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(ApiError::fields(errors))
    }
}

/// An error for each member of the body that `schema` doesn't list in `allowed`.
pub(crate) fn unknown_members(
    fields: &Map<String, Value>,
    allowed: &[&str],
    schema: &str,
) -> Vec<FieldError> {
    fields
        .keys()
        .filter(|member| !allowed.contains(&member.as_str()))
        .map(|member| body_error(&format!("/{member}"), format!("isn't a member of {schema}")))
        .collect()
}

/// `LaunchRequest`'s members: the attachment's names, and a join's `unlisted` (invisible
/// monitoring).
const LAUNCH_MEMBERS: [&str; 6] = ["target", "join", "resume", "viewer", "unlisted", "jwk"];

/// `LaunchRequest`'s members that name something.
const LAUNCH_NAMES: [&str; 4] = ["target", "join", "resume", "viewer"];

/// A member that must be a string of 1–128 bytes.
fn short_string(fields: &Map<String, Value>, member: &str, errors: &mut Vec<FieldError>) {
    match fields.get(member) {
        Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_NAME => {}
        Some(_) => errors.push(body_error(
            &format!("/{member}"),
            "must be a string of 1–128 bytes",
        )),
        None => {}
    }
}

/// `POST /launches`: `{target}`, `{join}` (with `unlisted`, an admin's unlisted watch) or
/// `{resume, viewer}` → `{code, expires_at, ticket}`, by the launch rules, as the caller. With
/// `jwk`, the page's key, the launch is redeemed here too, and `ticket` is its ticket as
/// `ticket_redeem` answers it (the code is spent; `null` without one): the page that launches
/// for itself makes one
/// request, not two one after the other, each a round trip before its session's. A
/// browser's sign-in (`login`) goes with the launch to its ticket. A person's join of a session
/// they watch as an admin, which its owner didn't share with them, needs their recent passkey
/// (403 `step_up_required`, [`crate::step_up`]).
async fn launch_create(
    state: &AppState,
    principal: Principal,
    login: Option<String>,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Value, ApiError> {
    no_query(uri, "launch_create")?;
    let mut fields = json_object(headers, body, crate::tickets::MAX_BODY).await?;
    let mut errors = unknown_members(&fields, &LAUNCH_MEMBERS, "LaunchRequest");
    for member in LAUNCH_NAMES {
        short_string(&fields, member, &mut errors);
    }
    let unlisted = match fields.remove("unlisted") {
        None => false,
        Some(Value::Bool(b)) if fields.contains_key("join") => b,
        Some(Value::Bool(_)) => {
            errors.push(body_error("/unlisted", "goes only with join"));
            false
        }
        Some(_) => {
            errors.push(body_error("/unlisted", "must be true or false"));
            false
        }
    };
    // The page's key, when the launch is its own to redeem: the same member as `ticket_redeem`'s.
    let jwk = match fields.remove("jwk") {
        None => None,
        Some(value) => {
            let jwk = Jwk::from_value(&value);
            if jwk.is_none() {
                errors.push(body_error(
                    "/jwk",
                    "must be a P-256 public key: exactly kty EC, crv P-256, and x and y of 32 \
                     bytes each, base64url",
                ));
            }
            jwk
        }
    };
    let attachment = crate::tickets::attachment(&fields);
    if errors.is_empty() && attachment.is_none() {
        errors.push(body_error(
            "",
            "must be exactly {\"target\"}, {\"join\"} or {\"resume\", \"viewer\"}",
        ));
    }
    let Some(attachment) = attachment.filter(|_| errors.is_empty()) else {
        return Err(ApiError::fields(errors));
    };
    crate::tickets::may_attach(state, &principal, &attachment).await?;
    if unlisted {
        crate::tickets::may_watch_unlisted(state, &principal, &attachment).await?;
    }
    // Step-up for recordings and live monitoring: an admin's join of someone else's session,
    // which opens that session's recording with it.
    if let salsa_control::ticket::Attachment::Join { session } = &attachment
        && crate::watch::join_steps_up(state, &principal, session, unlisted).await
    {
        let recording = crate::watch::recording_of(state, session);
        let recording = recording.as_deref();
        crate::step_up::check_watch(state, session, recording, &principal, headers).await?;
    }
    crate::tickets::logged(&principal, &attachment);
    let (code, expires_at) = state
        .launches
        .issue(Launch {
            principal,
            attachment,
            login,
            unlisted,
        })
        .map_err(|_| {
            ApiError::new(
                Code::Busy,
                "too many launches are in progress: try again shortly",
            )
        })?;
    let mut answer =
        json!({"code": *code, "expires_at": rfc3339(expires_at), "ticket": Value::Null});
    // Redeemed at once for the page's key: the ticket `ticket_redeem` would answer.
    if let Some(jwk) = jwk
        && let Some(launch) = state.launches.redeem(&code)
    {
        let mut ticket = crate::tickets::mint(state, &launch, &jwk, true);
        let authority = crate::mcp::apps::authority(state, headers);
        let url = format!("{}://{authority}/swp", state.ws_scheme());
        crate::tickets::route(state, &launch.attachment, &mut ticket, true, Some(url)).await;
        // A launch another node carried here, for this node's session: its page goes back to the
        // instance's address, where WebTransport may reach any node, so it connects over WSS,
        // which the relay carries. This node's own URL is reached directly, and keeps it.
        if crate::relay::relayed(headers) && ticket["fallback_url"].is_null() {
            ticket["webtransport"] = Value::Null;
        }
        answer["ticket"] = ticket;
    }
    Ok(answer)
}

/// `POST /tickets`: `{code, jwk}` → the ticket, bound to `jwk`, for the code's own principal and
/// attachment. The whole body is validated before the code is spent.
async fn ticket_redeem(
    state: &AppState,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Value, ApiError> {
    no_query(uri, "ticket_redeem")?;
    let fields = json_object(headers, body, crate::tickets::MAX_BODY).await?;
    let mut errors = unknown_members(&fields, &["code", "jwk"], "TicketRedeemRequest");
    match fields.get("code") {
        None => errors.push(body_error("/code", "is required")),
        Some(_) => short_string(&fields, "code", &mut errors),
    }
    let jwk = fields.get("jwk").and_then(Jwk::from_value);
    if jwk.is_none() {
        errors.push(body_error(
            "/jwk",
            match fields.get("jwk") {
                None => "is required",
                Some(_) => {
                    "must be a P-256 public key: exactly kty EC, crv P-256, and x and y of \
                            32 bytes each, base64url"
                }
            },
        ));
    }
    let (Some(Value::String(code)), Some(jwk), true) = (fields.get("code"), jwk, errors.is_empty())
    else {
        return Err(ApiError::fields(errors));
    };
    let Some(launch) = state.launches.redeem(code) else {
        return Err(ApiError::new(
            Code::Unauthenticated,
            "the launch code is unknown, spent or expired: launch again",
        ));
    };
    let mut answer = crate::tickets::mint(state, &launch, &jwk, true);
    let authority = crate::mcp::apps::authority(state, headers);
    let url = format!("{}://{authority}/swp", state.ws_scheme());
    crate::tickets::route(state, &launch.attachment, &mut answer, true, Some(url)).await;
    Ok(answer)
}
