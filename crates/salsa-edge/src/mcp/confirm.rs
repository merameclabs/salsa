//! Holding an MCP call: the decision on an acting tool call, and, when
//! the policy holds it, the user's confirmation.
//!
//! - **The place:** after the execute-once memory (a replay decides nothing) and before the lane,
//!   so a waiting call holds no lane. `requestState` is checked first, then the decision.
//! - **A hold** finds the live approval its binding names, or makes one, and answers by what the
//!   client declared: an `input_required` with a URL elicitation, or a form, or the tool error
//!   `approval_required`. An `input_required` is never remembered: its flight ends without
//!   `keep`, so the retry decides again.
//! - **A retry** with `requestState` reads its `inputResponses` by the state's mode: a form's
//!   `accept` with `confirm: true` confirms, a decline declines (both `via` `client`), and a URL's
//!   `accept` decides nothing, since only the page confirms it. A pending approval is then waited
//!   for, up to the call's wait cap; still pending, the answer is the same state alone.
//! - **A link declined at once** ([`Approvals::read`](approvals::Approvals::read)) is a cancel:
//!   nobody read it. A form's decline is taken as it comes: a person can give it by a key.
//! - **A confirmed approval is used** before the action starts, so the call runs once.
//! - **Held for an approver** (approver role): the agent's client isn't asked, as its user doesn't
//!   decide it; the call is answered `approval_required`, and a client's answer decides nothing.
//! - **An act's approval binds its screen**: a new one first takes a
//!   fresh observation of the whole screen (no events, in no lane), the lane's step, and the
//!   binding of the act's targets on its tiles. A confirmed act is checked against them at its
//!   turn ([`gate_act`] hands its approval back for that).
//! - **A grace hold** asks no one: its approval is made as a hold's, with
//!   its grace, and listed for the person as one is; the call waits out the grace in place, with
//!   the act's targets marked on the session's desktop, unless the person stops it (declines:
//!   the call is declined, as a confirmation's) or lets it go at once (confirms). With no one's
//!   decision the server confirms it (`grace_elapsed`), and it runs as a confirmed call does: an
//!   act still checked against the screen it was held on.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::time::Instant;

use super::state::{Mode, Plain, Reason};
use super::tools::Ctx;
use crate::api::{ApiError, Code};
use crate::approvals::{self, Approval, Binding, HeldScreen, ImageMeta, ScreenPng, Status, Via};
use crate::policy::{self, Asked, Decided, Outcome};

/// Which elicitation a client declared (`_meta`'s `clientCapabilities.elicitation`): URL when it
/// declares `url`; else form when it declares `form`, or `{}`; else none.
pub(crate) fn declared(capabilities: Option<&Value>) -> Option<Mode> {
    match capabilities.and_then(|c| c.get("elicitation")) {
        Some(Value::Object(modes)) if modes.contains_key("url") => Some(Mode::Url),
        Some(Value::Object(modes)) if modes.is_empty() || modes.contains_key("form") => {
            Some(Mode::Form)
        }
        _ => None,
    }
}

/// A retry's MRTR parameters.
#[derive(Debug, Clone, Default)]
pub(crate) struct Retry {
    /// `requestState`, as the client sent it.
    pub(crate) state: Option<Value>,
    pub(crate) responses: Option<Value>,
}

/// Why a call stopped short of its result.
#[derive(Debug)]
pub(crate) enum Stop {
    /// A tool error.
    Api(ApiError),
    /// The tool error `approval_required`, with its approval.
    ApprovalRequired { message: String, approval: Value },
    /// The tool error `stale_observation`: its `structuredContent`, with the fresh image.
    Stale(Map<String, Value>),
    /// An `input_required` result's members.
    Input(Map<String, Value>),
    /// The JSON-RPC error -32602, with its message.
    Rpc(String),
}

impl From<ApiError> for Stop {
    fn from(e: ApiError) -> Self {
        Self::Api(e)
    }
}

/// The user's answer to an elicitation.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Answer {
    /// `accept`, with a form's `confirm` when it is `true`.
    Accept {
        confirm: bool,
    },
    Decline,
    Cancel,
}

/// `inputResponses.confirm`, when there is one.
fn answer(responses: Option<&Value>) -> Result<Option<Answer>, Stop> {
    let Some(responses) = responses.filter(|r| !r.is_null()) else {
        return Ok(None);
    };
    let Value::Object(responses) = responses else {
        return Err(Stop::Rpc("inputResponses isn't an object".into()));
    };
    let Some(confirm) = responses.get("confirm") else {
        return Ok(None);
    };
    let bad = || Stop::Rpc("inputResponses.confirm isn't an elicitation result".into());
    let Value::Object(result) = confirm else {
        return Err(bad());
    };
    let content = match result.get("content") {
        None => None,
        Some(Value::Object(content)) => Some(content),
        Some(_) => return Err(bad()),
    };
    match result.get("action").and_then(Value::as_str) {
        Some("accept") => Ok(Some(Answer::Accept {
            confirm: content.and_then(|c| c.get("confirm")) == Some(&Value::Bool(true)),
        })),
        Some("decline") => Ok(Some(Answer::Decline)),
        Some("cancel") => Ok(Some(Answer::Cancel)),
        _ => Err(bad()),
    }
}

/// The call's binding: what its approval and its state bind.
fn binding(ctx: &Ctx, asked: &Asked) -> Binding {
    Binding {
        principal: ctx.principal.id().to_owned(),
        run: asked.run.clone(),
        handle: asked.handle.clone().unwrap_or_default(),
        tool: asked.tool,
        args: asked.bound(),
    }
}

/// Checks a retry's `requestState` (six checks, in order): its plaintext, or the
/// -32602 that refuses the call.
fn check_state(ctx: &Ctx, asked: &Asked, value: &Value) -> Result<Plain, Stop> {
    let state = &ctx.state;
    let opened = state
        .sealer
        .open(value, &binding(ctx, asked), salsa_control::store::now_ms())
        .and_then(|plain| match state.approvals.get(&plain.approval) {
            Some(a) if !matches!(a.status, Status::Used | Status::Stale) => Ok(plain),
            _ => Err(Reason::Used),
        });
    opened.map_err(|reason| {
        tracing::warn!(
            reason = reason.as_str(),
            principal = %ctx.principal.id(),
            tool = asked.tool,
            "request state refused"
        );
        refused(reason)
    })
}

fn refused(reason: Reason) -> Stop {
    Stop::Rpc(format!(
        "requestState isn't valid for this call ({})",
        reason.as_str()
    ))
}

/// What a new approval of an act takes first.
pub(crate) struct ActHold<'a> {
    pub(crate) desk: &'a Arc<crate::desktop::Desk>,
    /// The plan's targets, in screen pixels.
    pub(crate) targets: &'a [(u16, u16)],
    /// A `type_secret`'s field, in screen pixels: its tiles are bound too.
    pub(crate) field: Option<salsa_ipc::picture::Rect>,
    /// A `type_secret`'s secret, by name: no approval is made unless the vault would type it.
    pub(crate) secret: Option<&'a str>,
    /// The session's lanes, and the act's.
    pub(crate) memory: &'a super::once::Memory,
    pub(crate) run_id: Option<&'a str>,
}

/// Decides an acting call: `Ok` lets it go on (allowed, or confirmed and now used).
pub(crate) async fn gate(ctx: &Ctx, asked: &Asked) -> Result<(), Stop> {
    Box::pin(gate_act(ctx, asked, None)).await.map(drop)
}

/// [`gate`], for an MCP act with `act`: `Some` with the approval it runs under (confirmed, now
/// used) and its decision, whose binding the act checks at its turn. A new approval of the act
/// binds its screen.
pub(crate) async fn gate_act(
    ctx: &Ctx,
    asked: &Asked,
    act: Option<&ActHold<'_>>,
) -> Result<Option<(Approval, Decided)>, Stop> {
    let retry = match ctx.retry.state.as_ref().filter(|s| !s.is_null()) {
        None => None,
        Some(value) => {
            let plain = check_state(ctx, asked, value)?;
            Some((plain, answer(ctx.retry.responses.as_ref())?, value))
        }
    };
    let state = &ctx.state;
    let Some((decided, approver)) = policy::settle(state, &ctx.principal, asked).await? else {
        return Ok(None);
    };
    // A valid requestState decides nothing unless the call is still held.
    let a = match retry {
        Some((plain, answer, value)) => {
            retried(ctx, asked, &decided, &plain, answer, value).await?
        }
        // One made for another decider (the policy changed since: approver role) isn't this
        // hold's.
        // Nor is a pending grace hold, which the call that made it waits out: another lane's
        // call with the same arguments, or this lane's at another step, holds its own.
        None => match state
            .approvals
            .find(&binding(ctx, asked))
            .filter(|a| a.approver == approver)
            .filter(|a| {
                !(a.status == Status::Pending && a.grace_ms.is_some() && decided.grace_ms.is_some())
            }) {
            Some(a) if a.status == Status::Confirmed => run(ctx, asked, &decided, &a.id)?,
            Some(a) if a.status == Status::Declined => {
                return Err(declined(ctx, asked, &decided, &a.id));
            }
            Some(a) => return Err(hold(ctx, asked, &decided, &a)),
            None => {
                let a = make(ctx, asked, &decided, approver, act).await?;
                if decided.grace_ms.is_some() {
                    grace(ctx, asked, &decided, a, act).await?
                } else {
                    return Err(hold(ctx, asked, &decided, &a));
                }
            }
        },
    };
    // A call other than an act records its `used` now, as it passes its decision; an act when
    // its inputs may go.
    if act.is_none() {
        approvals::record(state, &a, ctx.call, None);
    }
    Ok(Some((a, decided)))
}

/// A call with no approval yet: a new pending one, with the decision's grace. An act's takes its
/// screen first.
async fn make(
    ctx: &Ctx,
    asked: &Asked,
    decided: &Decided,
    approver: String,
    act: Option<&ActHold<'_>>,
) -> Result<Approval, Stop> {
    let state = &ctx.state;
    // A secret the vault won't type here (none bound, not typeable, typed already) is refused
    // now: no person is asked to confirm a typing that would then type nothing.
    if let Some(name) = act.and_then(|a| a.secret)
        && let Err(e) = super::tools::may_type(state, &asked.target, name).await
    {
        policy::record(state, asked, decided, Outcome::Held, None);
        return Err(e.into());
    }
    // An agent at its cap gets no approval, and so no screen is taken for one.
    if act.is_some() && state.approvals.full(ctx.principal.id()) {
        policy::record(state, asked, decided, Outcome::Held, None);
        return Err(full(ctx).into());
    }
    // An act's screen, step and binding, before the approval is made: no approval if salsa frame
    // doesn't answer.
    let (screen, based_on) = match act {
        Some(hold) => match held_screen(hold).await {
            Ok((screen, based_on)) => (Some(screen), based_on),
            Err(e) => {
                policy::record(state, asked, decided, Outcome::Held, None);
                return Err(e.into());
            }
        },
        None => (None, None),
    };
    let new = Approval {
        id: String::new(),
        approver,
        binding: binding(ctx, asked),
        user_label: decided.who.user_label.clone(),
        agent_kind: decided.who.agent.kind,
        agent_name: decided.who.display.clone(),
        target: asked.target.clone(),
        tags: decided.tags.clone(),
        action: asked.action,
        call: asked.call.clone(),
        setup: asked.setup.clone(),
        justification: asked.justification.clone(),
        policies: decided.policies.clone(),
        policy: decided.sha256.clone(),
        screen,
        safety_checks: asked.safety.clone(),
        based_on,
        grace_ms: decided.grace_ms,
        status: Status::Pending,
        created_ms: 0,
        expires_ms: 0,
        decided_ms: None,
    };
    match state.approvals.create(new) {
        Ok(a) => {
            policy::record(state, asked, decided, Outcome::Held, Some(&a.id));
            approvals::requested(&a);
            approvals::published(state, &a);
            if a.for_approver() {
                crate::notify::approvers(state, &a);
            }
            approvals::record(state, &a, ctx.call, None);
            Ok(a)
        }
        Err(approvals::NotMade::Full) => {
            policy::record(state, asked, decided, Outcome::Held, None);
            Err(full(ctx).into())
        }
        Err(approvals::NotMade::Store) => {
            policy::record(state, asked, decided, Outcome::Held, None);
            Err(ApiError::new(Code::Internal, "the store failed").into())
        }
    }
}

/// The refusal of a hold whose agent already has [`approvals::MAX_PENDING_APPROVALS`] pending:
/// `rate_limited`, to be tried again when the first of them expires, if no one decides one sooner.
fn full(ctx: &Ctx) -> ApiError {
    let retry_after = ctx.state.approvals.frees_in_s(ctx.principal.id());
    ApiError::limited(
        format!(
            "{} actions of this agent already wait for confirmation: wait for one to be decided \
             (wait_event with its approval_id), or retry after {retry_after} s",
            approvals::MAX_PENDING_APPROVALS
        ),
        crate::api::Limited {
            retry_after,
            limit: "approvals",
        },
    )
}

/// An act's screen: the fresh observation, then the lane's step, then the
/// binding of its targets; and the lane's base when it was held.
async fn held_screen(hold: &ActHold<'_>) -> Result<(HeldScreen, Option<Value>), ApiError> {
    let (seen, bound) = hold
        .desk
        .approval_screen(hold.targets, hold.field, |now, blinks| {
            hold.memory.learn(hold.run_id, now, blinks);
            hold.memory.bound_step(hold.run_id, now)
        })
        .await?;
    let based_on = hold.memory.base(hold.run_id).map(|b| b.based_on());
    let image = seen.image.as_ref().map_or_else(
        || crate::desktop::image_of(seen.screen, hold.desk.profile),
        |png| (u32::from(png.width), u32::from(png.height)),
    );
    let mut targets: Vec<(u32, u32)> = Vec::new();
    for &p in hold.targets {
        let at = crate::desktop::screen_to_image(p, image, seen.screen);
        if !targets.contains(&at) {
            targets.push(at);
        }
    }
    targets.truncate(approvals::MAX_LISTED_TARGETS);
    let region = hold
        .field
        .map(|r| crate::desktop::rect_to_image(r, image, seen.screen));
    let meta = seen.image.as_ref().map(|i| ImageMeta {
        width: i.width,
        height: i.height,
        mime_type: i.format.media_type(),
        sha256: seen.sha256.clone().unwrap_or_default(),
        bytes: i.data.len(),
    });
    let png = seen.image.map(|i| ScreenPng(i.data.into()));
    Ok((
        HeldScreen {
            bound,
            frame: seen.frame,
            image: meta,
            targets,
            region,
            png,
        },
        based_on,
    ))
}

/// A grace hold's approval `a`, pending: waits until its grace ends, with
/// an act's targets marked on its session's desktop meanwhile, unless a person decides it first.
/// Stopped (declined), the call is declined; let go (confirmed), or with no one's decision at the
/// grace's end (confirmed now, `grace_elapsed`), it is used, and the call runs.
async fn grace(
    ctx: &Ctx,
    asked: &Asked,
    decided: &Decided,
    a: Approval,
    act: Option<&ActHold<'_>>,
) -> Result<Approval, Stop> {
    let state = &ctx.state;
    let left = a
        .grace_until()
        .unwrap_or(0)
        .saturating_sub(salsa_control::store::now_ms());
    let until = Instant::now() + Duration::from_millis(left);
    let agent = state.agents.by_handle(&a.binding.handle);
    // From here until its end is decided, a call that ends (its connection went) expires its hold:
    // the marks' await included, so no hold is left pending with no call to elapse it.
    let abandoned = Abandoned(state, &a.id);
    let marked = match (act, &agent) {
        (Some(hold), Some(agent)) if left > 0 => match hold.desk.screen() {
            Some(screen) => {
                let placed =
                    crate::marks::targets(screen, hold.targets, Duration::from_millis(left));
                let put = crate::marks::put(agent, placed, "salsa", ctx.call).await;
                serde_json::from_value::<Vec<u64>>(put["ids"].clone()).unwrap_or_default()
            }
            None => Vec::new(),
        },
        _ => Vec::new(),
    };
    tracing::info!(approval = %a.id, grace_ms = left, "grace hold waits");
    let waited = ctx.wait_for_approval(&a.id, until).await;
    let ended = ended(ctx, asked, decided, &a.id, waited);
    std::mem::forget(abandoned);
    if let Some(agent) = &agent
        && !marked.is_empty()
    {
        crate::marks::remove(agent, &marked).await;
    }
    ended
}

/// A grace hold's end, once its wait for `id` gave `waited`: still pending, the server confirms it
/// (`grace_elapsed`) and it is used; else what a person decided.
fn ended(
    ctx: &Ctx,
    asked: &Asked,
    decided: &Decided,
    id: &str,
    waited: Option<Approval>,
) -> Result<Approval, Stop> {
    let state = &ctx.state;
    let status = match waited {
        Some(w) if w.status == Status::Pending => match state.approvals.elapse(id) {
            // Used at once, and audited as the grace's end, not as a person's confirmation.
            Ok(_) => {
                tracing::info!(approval = %id, "grace elapsed");
                return match state.approvals.take(id) {
                    Ok(used) => {
                        policy::record(state, asked, decided, Outcome::GraceElapsed, Some(id));
                        Ok(used)
                    }
                    Err(_) => Err(refused(Reason::Used)),
                };
            }
            // A person's decision in its last moment.
            Err(Some(status)) => status,
            Err(None) => return Err(refused(Reason::Used)),
        },
        Some(w) => w.status,
        None => return Err(refused(Reason::Used)),
    };
    match status {
        Status::Confirmed => run(ctx, asked, decided, id),
        Status::Declined => Err(declined(ctx, asked, decided, id)),
        Status::Expired => Err(withdrawn()),
        _ => Err(refused(Reason::Used)),
    }
}

/// A grace hold's approval, expired if its call ends before its grace does (the agent's connection
/// went): no call will run it, so no person is shown it counting down.
struct Abandoned<'a>(&'a crate::AppState, &'a str);

impl Drop for Abandoned<'_> {
    fn drop(&mut self) {
        if self.0.approvals.expire(self.1).is_some() {
            tracing::info!(approval = %self.1, "a grace hold's call ended in its grace");
        }
    }
}

/// A grace hold's call whose approval was withdrawn while it waited (its agent killed, its run
/// stopped).
fn withdrawn() -> Stop {
    ApiError::new(
        Code::PolicyDenied,
        "this action was withdrawn while it waited: nothing was done",
    )
    .into()
}

/// A retry with its approval A: its answer, then A's status, waiting while it is pending.
async fn retried(
    ctx: &Ctx,
    asked: &Asked,
    decided: &Decided,
    plain: &Plain,
    mut answer: Option<Answer>,
    value: &Value,
) -> Result<Approval, Stop> {
    let state = &ctx.state;
    let id = plain.approval.as_str();
    // A program with nobody to ask declines a link at once: that is no one's answer, and the
    // approval stays its person's to decide.
    if plain.mode == Mode::Url
        && answer == Some(Answer::Decline)
        && let Some(a) = state.approvals.get(id)
        && a.status == Status::Pending
        && !state.approvals.read(&a)
    {
        tracing::info!(approval = %id, "a link was declined at once, as nobody read it: still held");
        answer = Some(Answer::Cancel);
    }
    let decision = match (plain.mode, &answer) {
        (Mode::Form, Some(Answer::Accept { confirm })) => Some(*confirm),
        (_, Some(Answer::Decline)) => Some(false),
        _ => None,
    };
    // One held for an approver isn't its user's to decide (approver role).
    if let Some(confirm) = decision
        && !decided.for_approvers()
        && let Ok(a) = state.approvals.decide(id, confirm)
    {
        approvals::decided(state, &a, Via::Client, ctx.principal.id(), ctx.call);
    }
    let mut approval = state
        .approvals
        .get(id)
        .ok_or_else(|| refused(Reason::Used))?;
    if approval.status == Status::Pending {
        if answer == Some(Answer::Cancel) {
            return Err(hold_required(ctx, asked, decided, &approval));
        }
        approval = ctx
            .wait_for_approval(id, Instant::now() + ctx.cap)
            .await
            .ok_or_else(|| refused(Reason::Used))?;
    }
    match approval.status {
        Status::Confirmed => run(ctx, asked, decided, id),
        Status::Declined => Err(declined(ctx, asked, decided, id)),
        Status::Pending => {
            let mut only = Map::new();
            only.insert("requestState".into(), value.clone());
            Err(Stop::Input(only))
        }
        Status::Expired => Err(refused(Reason::Expired)),
        Status::Used | Status::Stale => Err(refused(Reason::Used)),
    }
}

/// A confirmed approval, used now: the call runs, `confirmed`.
fn run(ctx: &Ctx, asked: &Asked, decided: &Decided, id: &str) -> Result<Approval, Stop> {
    match ctx.state.approvals.take(id) {
        Ok(a) => {
            policy::record(&ctx.state, asked, decided, Outcome::Confirmed, Some(id));
            Ok(a)
        }
        Err(Some(Status::Expired)) => Err(refused(Reason::Expired)),
        Err(_) => Err(refused(Reason::Used)),
    }
}

/// A declined approval: `policy_denied`, `declined`, until it expires.
fn declined(ctx: &Ctx, asked: &Asked, decided: &Decided, id: &str) -> Stop {
    policy::record(&ctx.state, asked, decided, Outcome::Declined, Some(id));
    let user = match decided.who.user_label.as_deref() {
        _ if decided.for_approvers() => "an approver",
        Some(user) => user,
        None => "the user",
    };
    ApiError::new(Code::PolicyDenied, format!("{user} declined this action")).into()
}

/// The most characters of what is held that a form's message has.
const MAX_FORM: usize = 8000;

/// Whether `message`, a held call's one line, says all that `approval` is of, as it is.
fn says(message: &str, approval: &Approval) -> bool {
    let (call, setup) = (&approval.call, &approval.setup);
    setup.writes.is_none()
        && [&call.command, &call.path, &call.window]
            .into_iter()
            .chain(&setup.shell)
            .chain(&setup.workdir)
            .chain(setup.env.iter().flat_map(|(name, value)| [name, value]))
            .chain(approval.safety_checks.iter().flatten().map(|c| &c.message))
            .all(|text| message.contains(text.as_str()) && crate::visible::visible(text) == *text)
}

/// A pending approval's answer, by what the client declared: a URL or a form elicitation, or
/// `approval_required`.
fn hold(ctx: &Ctx, asked: &Asked, decided: &Decided, approval: &Approval) -> Stop {
    let Some(mode) = ctx.elicit.filter(|_| !approval.for_approver()) else {
        return hold_required(ctx, asked, decided, approval);
    };
    let mut message = policy::hold_message(asked, decided);
    if mode == Mode::Form && !says(&message, approval) {
        // A form's Confirm is pressed under the message alone: it has all of what is held, or the
        // user confirms in Salsa, which shows it.
        let whole = crate::visible::visible(&approval.whole());
        if whole.chars().count() > MAX_FORM {
            return hold_required(ctx, asked, decided, approval);
        }
        message.push_str("\n\nAll of it:\n");
        message.push_str(&whole);
    }
    if mode == Mode::Url {
        ctx.state.approvals.asks(approval);
    }
    let params = match mode {
        Mode::Url => json!({"mode": "url", "message": message,
                            "url": approvals::url(&ctx.state, &approval.id)}),
        Mode::Form => json!({"mode": "form", "message": message, "requestedSchema": {
            "type": "object",
            "properties": {"confirm": {"type": "boolean", "title": "Confirm",
                "description": "Let the agent do this now", "default": false}},
            "required": ["confirm"],
        }}),
    };
    let sealed = ctx.state.sealer.seal(&Plain::new(
        &approval.id,
        &approval.binding,
        approval.expires_ms,
        mode,
    ));
    let mut fields = Map::new();
    fields.insert(
        "inputRequests".into(),
        json!({"confirm": {"method": "elicitation/create", "params": params}}),
    );
    fields.insert("requestState".into(), sealed.into());
    Stop::Input(fields)
}

/// The tool error `approval_required`, with its approval.
fn hold_required(ctx: &Ctx, asked: &Asked, decided: &Decided, approval: &Approval) -> Stop {
    let url = approvals::url(&ctx.state, &approval.id);
    let who = match (approval.for_approver(), &decided.who.user_label) {
        (false, _) => "Confirm it".to_owned(),
        (true, Some(user)) => format!("An approver other than {user} confirms it"),
        (true, None) => "An approver confirms it".to_owned(),
    };
    Stop::ApprovalRequired {
        message: format!(
            "{} {who} at {url}, wait with wait_event (approval_id {}), then make the same call \
             again.",
            policy::hold_message(asked, decided),
            approval.id
        ),
        approval: json!({"id": approval.id, "expires_at": approval.expires_at(), "url": url}),
    }
}
