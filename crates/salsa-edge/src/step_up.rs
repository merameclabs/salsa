//! Step-up for an admin's risky changes (`design/security.md` §10): in login
//! mode, a person's change to the policy, the vault's secrets, or who holds which role needs a
//! passkey they used within [`STEP_UP_S`], unless `[admin] step_up = false`. And so does seeing
//! someone else's screen (step-up for recordings and live monitoring): playing their recording,
//! watching their session, the live sessions' thumbnails.
//!
//! - **What steps up** ([`steps_up`]): `admin_policy_put`, `admin_secret_put` and
//!   `admin_secret_delete`, `admin_field_template_put` and `admin_field_template_delete` (the
//!   fields an agent types a secret into without a person), `admin_user_put` (roles, turning off), `admin_user_delete` (removing
//!   a person), `admin_email_grant` and
//!   `admin_invitation_create` (roles for an email, or for a new account), and
//!   `admin_principal_put` and `admin_principal_delete` (service principals' roles). Reads never
//!   do, and neither does what stops or ends something (a kill, ending a live session): stopping an
//!   agent must never wait.
//! - **What is seen** ([`Seen`], [`check_seen`]): a recording that isn't the person's own, by
//!   each operation that sends its content (`recording_cast`, `_records`, `_lines`, `_video`,
//!   `_checkpoint`, `_trajectory`, `_image`; never the list or `recording_get`, which send
//!   none); a launch's join of a session they watch as an admin (a person's that isn't theirs,
//!   an agent's of someone else's; never a resume, which continues an attachment its viewer id
//!   and key prove, nor a listed join of a session shared with them, whose owner let them in:
//!   [`crate::watch::join_steps_up`]); and `live_session_thumbnail` of a session that isn't
//!   theirs. What a recent passkey opened stays open to that sign-in for [`SEEN_S`]: a recording
//!   plays on, a watch joins again after a reload, and Live's thumbnails (one grant for them
//!   all) keep coming, without a passkey every ten minutes; anything else asks again. A watch
//!   opens its session's recording too ([`check_watch`]): a person's has the session's id, and
//!   an agent's, whose join names its handle, is opened beside the watch, for as long. A tty
//!   job's watch session, which whoever watched it first opened, has its own recording, whose
//!   skipped lines its watchers read by their watch's step-up (`recording_lines`).
//! - **Whom:** a person signed in to a browser. A service principal (its own key, no person) and
//!   `--dev`'s principal never do.
//! - **A recent passkey** is a passkey sign-in within [`STEP_UP_S`] (the login session's `method`
//!   and `created_at`), or a step-up within it: `POST /auth/step-up/start` gives a sign-in's
//!   options with the person's own passkeys allowed, and `/auth/step-up/finish` verifies the
//!   assertion as a sign-in's, refuses another person's passkey, and marks the login session,
//!   by the SHA-256 of its token, in the store, where every node of a cluster finds it. An identity provider's
//!   sign-in never counts (its session may be days old at the provider).
//! - **The refusal** is 403 `step_up_required`, before the change is read; the app asks for the
//!   passkey and sends the change again. A person with no passkey adds one in Account first.
//! - **Audited**: a step-up that verifies as `step_up.confirmed`, the
//!   passkey its subject, and one that fails as `step_up.failed`, with why, bounded as every
//!   refused try is (`crate::audit`); both by the person, with the address.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Extension, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::shared::{Memory, Shared};
use salsa_control::store;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::AppState;
use crate::admin_api::AdminOp;
use crate::api::{ApiError, Code};
use crate::auth::{self, Authed, Cookie, Jar};
use crate::passkeys::{finish_body, started};

/// How long a passkey counts for an admin's risky changes, in seconds.
pub const STEP_UP_S: i64 = 600;

/// How long what a recent passkey opened (a recording, a watch, Live's thumbnails) stays open
/// to the sign-in session that opened it, in seconds.
pub const SEEN_S: i64 = 3600;

/// The refusal's detail.
pub(crate) const REQUIRED: &str =
    "confirm it's you: this change needs your passkey, used in the last 10 minutes";

/// Someone else's screen, which a person sees after a recent passkey.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Seen<'a> {
    /// A recording, by its id.
    Recording(&'a str),
    /// A live session a launch joins, by what the join names.
    Session(&'a str),
    /// The live sessions' thumbnails, all of them.
    Thumbnails,
}

impl Seen<'_> {
    /// The refusal's detail.
    fn required(self) -> &'static str {
        match self {
            Self::Recording(_) => {
                "confirm it's you: playing someone else's recording needs your passkey, used in \
                 the last 10 minutes"
            }
            Self::Session(_) => {
                "confirm it's you: watching someone else's session needs your passkey, used in \
                 the last 10 minutes"
            }
            Self::Thumbnails => {
                "confirm it's you: seeing other people's screens needs your passkey, used in \
                 the last 10 minutes"
            }
        }
    }

    /// What opens it too: a recording has its session's id, and whoever watches a session reads
    /// the lines their terminal skipped from its recording (`recording_lines`), unasked.
    fn opened_with(self) -> Option<Self> {
        match self {
            Self::Recording(id) => Some(Self::Session(id)),
            Self::Session(_) | Self::Thumbnails => None,
        }
    }

    /// What the store holds it as, for the session `token` names.
    fn key(self, token: &str) -> [u8; 32] {
        let (kind, id) = match self {
            Self::Recording(id) => ("recording", id),
            Self::Session(id) => ("session", id),
            Self::Thumbnails => ("thumbnails", ""),
        };
        let mut hash = Sha256::new();
        // The token has no NUL, and neither has a kind's name.
        for part in [token, kind, id] {
            hash.update(part.as_bytes());
            hash.update([0]);
        }
        hash.finalize().into()
    }
}
/// A step-up's start for a person with no passkey.
pub(crate) const NO_PASSKEY: &str =
    "this change needs a passkey, and you have none: add one in Account first";

/// The login sessions that stepped up, by the SHA-256 of their token: when, in Unix seconds,
/// held where every node finds it.
pub(crate) struct StepUps(Arc<dyn Shared>);

impl Default for StepUps {
    /// In this process alone: for tests.
    fn default() -> Self {
        Self(Arc::new(Memory::default()))
    }
}

/// The kind the store holds them as.
const KIND: &str = "step-up";
/// The kind the store holds what a session opened as ([`Seen`]).
const SEEN_KIND: &str = "step-up-seen";

impl StepUps {
    /// Held in `shared`.
    pub(crate) fn on(shared: Arc<dyn Shared>) -> Self {
        Self(shared)
    }

    /// Marks the session `token` names stepped up at `now`.
    fn mark(&self, token: &str, now: i64) {
        let key: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        let at = now.to_be_bytes();
        if let Err(e) = self
            .0
            .hold(KIND, &key, &at, now, now + STEP_UP_S + 1, usize::MAX)
        {
            tracing::error!(error = %format!("{e:#}"), "a step-up wasn't recorded");
        }
    }

    /// Whether the session `token` names stepped up within [`STEP_UP_S`] of `now`.
    fn fresh(&self, token: &str, now: i64) -> bool {
        let key: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        match self.0.peek(KIND, &key) {
            Ok(Some((at, _))) => <[u8; 8]>::try_from(at.as_slice())
                .is_ok_and(|at| now - i64::from_be_bytes(at) <= STEP_UP_S),
            Ok(None) => false,
            Err(e) => {
                tracing::error!(error = %format!("{e:#}"), "a step-up wasn't read");
                false
            }
        }
    }
}

impl StepUps {
    /// Opens `seen` to the session `token` names, from `now` for [`SEEN_S`].
    fn open(&self, token: &str, seen: Seen<'_>, now: i64) {
        let (key, at) = (seen.key(token), now.to_be_bytes());
        if let Err(e) = self
            .0
            .hold(SEEN_KIND, &key, &at, now, now + SEEN_S + 1, usize::MAX)
        {
            tracing::error!(error = %format!("{e:#}"), "what a step-up opened wasn't recorded");
        }
    }

    /// When the session `token` names opened `seen`, if within [`SEEN_S`] of `now`.
    fn opened_at(&self, token: &str, seen: Seen<'_>, now: i64) -> Option<i64> {
        match self.0.peek(SEEN_KIND, &seen.key(token)) {
            Ok(Some((at, _))) => <[u8; 8]>::try_from(at.as_slice())
                .ok()
                .map(i64::from_be_bytes)
                .filter(|at| now - at <= SEEN_S),
            Ok(None) => None,
            Err(e) => {
                tracing::error!(error = %format!("{e:#}"), "what a step-up opened wasn't read");
                None
            }
        }
    }

    /// Whether the session `token` names opened `seen` within [`SEEN_S`] of `now`.
    #[cfg(test)]
    fn opened(&self, token: &str, seen: Seen<'_>, now: i64) -> bool {
        self.opened_at(token, seen, now).is_some()
    }
}

/// Whether `op` is one of the risky changes.
pub(crate) fn steps_up(op: &AdminOp) -> bool {
    matches!(
        op,
        AdminOp::PolicyPut
            | AdminOp::SecretPut(_)
            | AdminOp::SecretDelete(_)
            | AdminOp::FieldTemplatePut(..)
            | AdminOp::FieldTemplateDelete(..)
            | AdminOp::UserPut(_)
            | AdminOp::UserDelete(_)
            | AdminOp::EmailGrant
            | AdminOp::InvitationCreate
            | AdminOp::PrincipalPut(_)
            | AdminOp::PrincipalDelete(_)
    )
}

/// The login state and the session token of a request that steps up: `None` when `principal`'s
/// requests never do (not login mode, `[admin] step_up = false`, not a person). A person's
/// request without its cookie is refused by its caller: the token is `None`.
fn asked<'a>(
    state: &'a AppState,
    principal: &Principal,
    headers: &HeaderMap,
) -> Option<(&'a auth::Login, Option<Zeroizing<String>>)> {
    let login = state.login.as_ref()?;
    if !state.config.targets.step_up || !matches!(principal, Principal::User(_)) {
        return None;
    }
    let token = Jar::of(state).get(headers, Cookie::Session);
    Some((login, token.map(|t| Zeroizing::new(t.to_owned()))))
}

/// Whether the session `token` names holds a recent passkey at `now`: a step-up, or a passkey
/// sign-in, within [`STEP_UP_S`].
async fn recent(
    state: &AppState,
    login: &auth::Login,
    token: Zeroizing<String>,
    now: i64,
) -> Result<bool, ApiError> {
    if login.step_ups.fresh(&token, now) {
        return Ok(true);
    }
    let session = state
        .db
        .run(move |s| s.session(&token, now))
        .await
        .map_err(ApiError::store_failed)?;
    Ok(session.is_some_and(|s| s.method == "passkey" && now - s.created_at <= STEP_UP_S))
}

/// The step-up check of `op` for `principal`, whose request carries `headers`: 403
/// `step_up_required` when it needs a recent passkey and hasn't one.
pub(crate) async fn check(
    state: &AppState,
    op: &AdminOp,
    principal: &Principal,
    headers: &HeaderMap,
) -> Result<(), ApiError> {
    if !steps_up(op) {
        return Ok(());
    }
    let Some((login, token)) = asked(state, principal, headers) else {
        return Ok(());
    };
    let refused = || ApiError::new(Code::StepUpRequired, REQUIRED);
    let token = token.ok_or_else(refused)?;
    if recent(state, login, token, store::now()).await? {
        Ok(())
    } else {
        Err(refused())
    }
}

/// The step-up check of `principal`'s seeing `seen`, which isn't theirs, by a request that
/// carries `headers`: 403 `step_up_required` unless their sign-in session holds a recent passkey,
/// which opens it for [`SEEN_S`], or opened it within that.
pub(crate) async fn check_seen(
    state: &AppState,
    seen: Seen<'_>,
    principal: &Principal,
    headers: &HeaderMap,
) -> Result<(), ApiError> {
    seen_since(state, seen, principal, headers).await.map(drop)
}

/// The step-up check of `principal`'s join of the session `name` names, which they watch as an
/// admin: [`check_seen`]'s. A join that passes opens `recording` beside the watch, until the
/// watch closes: the session's recording when its id isn't `name` (an agent's session, joined
/// by its handle; a person's has the session's id, which the watch opens by itself).
pub(crate) async fn check_watch(
    state: &AppState,
    name: &str,
    recording: Option<&str>,
    principal: &Principal,
    headers: &HeaderMap,
) -> Result<(), ApiError> {
    let since = seen_since(state, Seen::Session(name), principal, headers).await?;
    if let (Some((login, token, at)), Some(id)) = (since, recording) {
        let recording = Seen::Recording(id);
        // One a later passkey opened by itself stays open as long as that left it.
        let had = login.step_ups.opened_at(&token, recording, at);
        if had.is_none_or(|had| had < at) {
            login.step_ups.open(&token, recording, at);
        }
    }
    Ok(())
}

/// [`check_seen`], and for a principal who is asked, their sign-in and when it opened `seen`:
/// now, by a recent passkey, or when what still holds it open was opened.
async fn seen_since<'a>(
    state: &'a AppState,
    seen: Seen<'_>,
    principal: &Principal,
    headers: &HeaderMap,
) -> Result<Option<(&'a auth::Login, Zeroizing<String>, i64)>, ApiError> {
    let Some((login, token)) = asked(state, principal, headers) else {
        return Ok(None);
    };
    let refused = || ApiError::new(Code::StepUpRequired, seen.required());
    let Some(token) = token else {
        return Err(refused());
    };
    let now = store::now();
    let opened = |seen| login.step_ups.opened_at(&token, seen, now);
    if let Some(at) = opened(seen).or_else(|| seen.opened_with().and_then(opened)) {
        return Ok(Some((login, token, at)));
    }
    if !recent(state, login, token.clone(), now).await? {
        return Err(refused());
    }
    login.step_ups.open(&token, seen, now);
    Ok(Some((login, token, now)))
}

/// `POST /auth/step-up/start`: a sign-in's options for the signed-in person's own passkeys. The
/// body is ignored; 403 for a person with no passkey.
pub(crate) async fn start(
    State(state): State<AppState>,
    Extension(authed): Extension<Authed>,
) -> Response {
    let passkeys = auth::login(&state).passkeys.clone();
    let user = authed.user_id.clone();
    match state
        .db
        .run(move |s| passkeys.start_step_up(s, &user))
        .await
    {
        Ok(Some(s)) => started(s),
        Ok(None) => ApiError::new(Code::Forbidden, NO_PASSKEY).into_response(),
        Err(e) => auth::internal(e),
    }
}

/// `POST /auth/step-up/finish`: `{"ceremony","credential"}`. 204 when the assertion is one of the
/// person's own passkeys and verifies; then their login session is stepped up. Any failure after
/// the body parses is 403.
pub(crate) async fn finish(
    State(state): State<AppState>,
    Extension(authed): Extension<Authed>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let login = auth::login(&state);
    let (ceremony, credential) = match finish_body(&headers, body).await {
        Ok(parsed) => parsed,
        Err(e) => return e.into_response(),
    };
    let failed = |reason: &str| {
        tracing::warn!(user = %authed.user_id, reason = %reason, "step-up failed");
        state.audit.refused(crate::audit::Attempt {
            kind: crate::audit::Refused::StepUp,
            actor: authed.user_id.clone(),
            address: crate::Peer::address(),
            reason: reason.to_owned(),
        });
        ApiError::new(Code::Forbidden, "the passkey didn't confirm it's you").into_response()
    };
    let Some(ceremony) = login
        .passkeys
        .ceremonies
        .take_step_up(&ceremony, &authed.user_id)
    else {
        return failed("no such step-up in progress");
    };
    let Some(token) = Jar::of(&state).get(&headers, Cookie::Session) else {
        return auth::unauthenticated();
    };
    let token = Zeroizing::new(token.to_owned());
    let passkeys = login.passkeys.clone();
    let user = authed.user_id.clone();
    let finished = state
        .db
        .run(move |s| passkeys.finish_step_up(s, &user, ceremony, credential, store::now()))
        .await;
    match finished {
        Ok(Ok(done)) => {
            login.step_ups.mark(&token, store::now());
            tracing::info!(user = %authed.user_id, passkey = %done.passkey_id, "stepped up");
            let address = crate::Peer::address();
            let event = salsa_control::audit::Event::StepUpConfirmed { address };
            state.audit.append(&authed.user_id, &done.passkey_id, event);
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(Err(reason)) => failed(&reason),
        Err(e) => auth::internal(e),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn what_a_step_up_opened_closes_after_its_window() {
        let ups = StepUps::default();
        let seen = Seen::Recording("s-1");
        assert!(!ups.opened("t", seen, 1000));
        ups.open("t", seen, 1000);
        assert!(ups.opened("t", seen, 1000 + SEEN_S));
        assert!(!ups.opened("t", seen, 1001 + SEEN_S));
        // It is that sign-in's, and that thing's: a session of the same id isn't a recording.
        assert!(!ups.opened("other", seen, 1000));
        assert!(!ups.opened("t", Seen::Recording("s-2"), 1000));
        assert!(!ups.opened("t", Seen::Session("s-1"), 1000));
        assert!(!ups.opened("t", Seen::Thumbnails, 1000));
        // It isn't a step-up: a risky change still needs a recent passkey.
        assert!(!ups.fresh("t", 1000));
    }

    #[test]
    fn step_ups_lapse_after_the_window() {
        let ups = StepUps::default();
        assert!(!ups.fresh("t", 1000));
        ups.mark("t", 1000);
        assert!(ups.fresh("t", 1000 + STEP_UP_S));
        assert!(!ups.fresh("t", 1001 + STEP_UP_S));
        assert!(!ups.fresh("other", 1000));
        // The store's tidy forgets the lapsed.
        ups.mark("u", 2000 + STEP_UP_S);
        ups.0.tidy(2000 + STEP_UP_S).unwrap();
        assert_eq!(ups.0.count(KIND, 0).unwrap(), 1);
    }

    /// A step-up through one node counts at every node of the store.
    #[tokio::test]
    async fn a_step_up_at_one_node_counts_at_another() {
        let dir = tempfile::tempdir().unwrap();
        let node = || {
            let db = crate::db::Db::open_in(dir.path().into()).unwrap();
            // The instance's sealing key, the same on every node.
            assert!(db.sealer().set_key(&[7; 32]));
            StepUps::on(Arc::new(db))
        };
        let (one, two) = (node(), node());
        one.mark("t", 1000);
        assert!(two.fresh("t", 1000 + STEP_UP_S));
        assert!(!two.fresh("t", 1001 + STEP_UP_S));
        // And so does what it opened: a recording played through one node plays on at another.
        let seen = Seen::Recording("s-1");
        one.open("t", seen, 1000);
        assert!(two.opened("t", seen, 1000 + SEEN_S));
        assert!(!two.opened("t", seen, 1001 + SEEN_S));
        assert!(!two.opened("t", Seen::Thumbnails, 1000));
    }
}
