//! A person's agent runs (Agents in the app), under `/api/v1/runs`, with the `session` scheme a browser's
//! sign-in calls them by (and `--dev`'s browser): `run_list`, `run_create`, `run_events`,
//! `run_stop`, `run_confirmation`, `run_decide`, `run_ask_again`, `run_message`, `run_wake` and `run_done`; and `provider_list` under
//! `/api/v1/providers`.
//!
//! - **An embedder's backend** (the embed kit) calls the same operations with DPoP, as its service
//!   principal: its runs have its roles' targets and providers, and it decides their
//!   confirmations. `--dev`'s dev principal, with DPoP, is the dev user.
//! - **A run is its owner's:** another's is 404, as if it didn't exist.
//! - **Its events** are followed by `after` (the last sequence number read): `run_events` answers
//!   at once with the newer ones, or waits up to `wait_ms` for one, so a client follows a run as a
//!   stream of long polls. An embedder's backend does the same with no part of Salsa's UI.
//! - **A held action** is decided in place (`run_decide`): the run's person is its approver.
//!   One that nobody confirmed in time keeps its run put (`Run.lapsed`): its approval is expired
//!   for good, and its person asks again (`run_ask_again`), under a new approval, or declines it.
//! - **A message** (`run_message`) joins the model's conversation at its
//!   next turn, as the person's words; a run that asked something goes on with it, and a run
//!   that waits for a change (`sleeping`) wakes for it.
//! - **A wake** (`run_wake`) ends a sleeping run's wait now: the edge checks once more, and the
//!   model looks.
//! - **An end, done** (`run_done`): a run whose model answered
//!   in words and waits for the person's reply (`asking`) ends `done`, its answer its summary, as
//!   if the model had called `task_done` with it: a model that answers a plain task in words
//!   doesn't leave it waiting.

use axum::body::Body;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::inventory::TargetKind;
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, Code, FieldError};
use crate::app_api::{
    body_error, no_query, percent_decode, query_error, query_params, unknown_members,
};
use crate::runs::{self, Spec};
use salsa_control::runs::{Keyed, Listed, StartKey, Which};
use sha2::{Digest, Sha256};

/// The most bytes of `run_create`'s, `run_decide`'s and `run_message`'s bodies.
pub const MAX_BODY: usize = 16 * 1024;
/// `run_events`' longest wait, in milliseconds.
pub const MAX_WAIT_MS: u64 = 25_000;

/// One of the operations, by its method and the path after `/api/v1/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RunOp {
    ProviderList,
    List,
    Create,
    /// The run's id, as sent.
    Events(String),
    Stop(String),
    /// The run's id and the approval's, as sent.
    Decide(String, String),
    /// The same two: what the held call does, whole, for who decides it.
    Confirmation(String, String),
    AskAgain(String),
    Message(String),
    Wake(String),
    Done(String),
}

impl RunOp {
    pub(crate) fn find(method: &Method, rest: &str) -> Option<Self> {
        match (method, rest) {
            (&Method::GET, "providers") => return Some(Self::ProviderList),
            (&Method::GET, "runs") => return Some(Self::List),
            (&Method::POST, "runs") => return Some(Self::Create),
            _ => {}
        }
        let rest = rest.strip_prefix("runs/")?;
        let segments: Vec<&str> = rest.split('/').collect();
        if segments.iter().any(|s| s.is_empty()) {
            return None;
        }
        match (method, segments.as_slice()) {
            (&Method::GET, [id, "events"]) => Some(Self::Events((*id).to_owned())),
            (&Method::POST, [id, "stop"]) => Some(Self::Stop((*id).to_owned())),
            (&Method::POST, [id, "ask-again"]) => Some(Self::AskAgain((*id).to_owned())),
            (&Method::POST, [id, "messages"]) => Some(Self::Message((*id).to_owned())),
            (&Method::POST, [id, "wake"]) => Some(Self::Wake((*id).to_owned())),
            (&Method::POST, [id, "done"]) => Some(Self::Done((*id).to_owned())),
            (&Method::GET, [id, "confirmations", approval]) => {
                Some(Self::Confirmation((*id).to_owned(), (*approval).to_owned()))
            }
            (&Method::POST, [id, "confirmations", approval]) => {
                Some(Self::Decide((*id).to_owned(), (*approval).to_owned()))
            }
            _ => None,
        }
    }

    pub(crate) fn id(&self) -> &'static str {
        match self {
            Self::ProviderList => "provider_list",
            Self::List => "run_list",
            Self::Create => "run_create",
            Self::Events(_) => "run_events",
            Self::Stop(_) => "run_stop",
            Self::Decide(..) => "run_decide",
            Self::Confirmation(..) => "run_confirmation",
            Self::AskAgain(_) => "run_ask_again",
            Self::Message(_) => "run_message",
            Self::Wake(_) => "run_wake",
            Self::Done(_) => "run_done",
        }
    }
}

/// The caller's id as a run's owner: a signed-in user's, a service principal's (an embedder's
/// backend), or `dev`. An agent acting for someone else (a hosted client, a connector token, a
/// run) runs nothing.
fn owner(principal: &Principal) -> Result<String, ApiError> {
    match principal {
        Principal::Dev | Principal::User(_) | Principal::Service(_) => {
            Ok(principal.id().to_owned())
        }
        _ => Err(ApiError::new(
            Code::Forbidden,
            "runs are a person's or a service principal's: sign in to start one",
        )),
    }
}

pub(crate) async fn serve(
    state: &AppState,
    op: &RunOp,
    principal: Principal,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let owner = owner(&principal)?;
    let answer = match op {
        RunOp::ProviderList => crate::providers_api::mine(state, &principal, uri).await?,
        RunOp::List => list_op(state, &owner, uri).await?,
        RunOp::Create => {
            no_query(uri, "run_create")?;
            let (run, new) = create(state, &principal, &owner, headers, body).await?;
            let status = if new {
                StatusCode::CREATED
            } else {
                StatusCode::OK
            };
            return Ok((status, axum::Json(run)).into_response());
        }
        RunOp::Events(raw) => {
            let mut read = events(state, &owner, raw, uri).await?;
            if let Some(events) = read["events"].as_array_mut() {
                name_deciders(state, &owner, events).await?;
            }
            read
        }
        RunOp::Stop(raw) => {
            no_query(uri, "run_stop")?;
            let run = match find(state, &owner, raw).await? {
                Found::Here(run) => run,
                // An ended run's stop is its end, as on the node that drove it.
                Found::Kept(kept) if kept.ended() => {
                    return Ok(axum::Json(card_of(state, &kept).await?).into_response());
                }
                Found::Kept(kept) => return Err(unreached(&kept)),
            };
            // The run ends once its command on the target is stopped: at once on a target that
            // answers, and at the kill's deadline for one that doesn't. A stop asked for again
            // waits for the same end.
            run.stop(&owner);
            if run
                .ended(std::time::Duration::from_secs(
                    crate::kills::KILL_TARGET_TIMEOUT_S + 2,
                ))
                .await
            {
                run.kept_now(&state.db)
                    .await
                    .map_err(ApiError::store_failed)?;
            }
            run.json()
        }
        RunOp::Decide(raw, approval) => {
            no_query(uri, "run_decide")?;
            decide(state, &principal, &owner, raw, approval, headers, body).await?
        }
        RunOp::Confirmation(raw, approval) => {
            no_query(uri, "run_confirmation")?;
            let held = theirs_to_decide(state, &principal, &owner, raw, approval).await?;
            json!({"approval": held.id, "status": held.status.as_str(), "text": crate::visible::visible(&held.whole()),
                   "expires_at": held.expires_at()})
        }
        RunOp::Message(raw) => {
            no_query(uri, "run_message")?;
            message(state, &owner, raw, headers, body).await?
        }
        RunOp::AskAgain(raw) => {
            no_query(uri, "run_ask_again")?;
            let none = |id: &str| format!("run {id} has no action that nobody confirmed in time");
            let run = here(state, &owner, raw, none).await?;
            if !run.answer_lapse(state, &owner, runs::LapseAnswer::AskAgain) {
                return Err(ApiError::new(Code::Stale, none(&run.id)));
            }
            run.json()
        }
        RunOp::Wake(raw) => {
            no_query(uri, "run_wake")?;
            let run = here(state, &owner, raw, |id| {
                format!("run {id} isn't waiting for a change")
            })
            .await?;
            if !run.wake() {
                return Err(ApiError::new(
                    Code::Stale,
                    format!("run {} isn't waiting for a change", run.id),
                ));
            }
            tracing::info!(run = %run.id, "run woken");
            run.json()
        }
        RunOp::Done(raw) => {
            no_query(uri, "run_done")?;
            let run = here(state, &owner, raw, |id| {
                format!("run {id} isn't waiting for your reply")
            })
            .await?;
            if !run.finish() {
                return Err(ApiError::new(
                    Code::Stale,
                    format!("run {} isn't waiting for your reply", run.id),
                ));
            }
            // It ends as a stop does: once its sessions are closed, and its end is in the store.
            if run
                .ended(std::time::Duration::from_secs(
                    crate::kills::KILL_TARGET_TIMEOUT_S + 2,
                ))
                .await
            {
                run.kept_now(&state.db)
                    .await
                    .map_err(ApiError::store_failed)?;
            }
            tracing::info!(run = %run.id, "run ended done by its person");
            run.json()
        }
    };
    Ok(axum::Json(answer).into_response())
}

fn not_found(id: &str) -> ApiError {
    ApiError::new(Code::NotFound, format!("no run {id} of yours"))
}

/// A run of the caller's, as this node finds it: one it holds, or one the store
/// keeps, which another node drives or which has ended.
enum Found {
    Here(std::sync::Arc<runs::Run>),
    Kept(Listed),
}

/// The run `raw` names (still percent-encoded) of `owner`'s: 404 when it is no run of theirs.
async fn find(state: &AppState, owner: &str, raw: &str) -> Result<Found, ApiError> {
    let id = percent_decode(raw).unwrap_or_default();
    if let Some(run) = state.runs.get(owner, &id) {
        return Ok(Found::Here(run));
    }
    let kept = state
        .db
        .run(move |s| s.run_listed(&id))
        .await
        .map_err(ApiError::store_failed)?;
    match kept {
        Some(kept) if kept.owner == owner => Ok(Found::Kept(kept)),
        _ => Err(not_found(raw.get(..64).unwrap_or(raw))),
    }
}

/// Every event kept of the run `id` of `principal`'s, oldest first; `None` when it is no run of
/// theirs.
pub(crate) async fn all_events(
    state: &AppState,
    principal: &Principal,
    id: &str,
) -> Result<Option<Vec<Value>>, ApiError> {
    let owner = owner(principal)?;
    let kept = match find(state, &owner, id).await {
        Ok(Found::Here(run)) => {
            return Ok(Some(
                run.events_after(None, std::time::Duration::ZERO).await.0,
            ));
        }
        Ok(Found::Kept(kept)) => kept.id,
        Err(e) if e.code == Code::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let read = state
        .db
        .run(move |s| s.run_events_after(&kept, None, runs::KEEP_EVENTS))
        .await
        .map_err(ApiError::store_failed)?;
    Ok(read.map(|(_, events, _)| {
        events
            .iter()
            .filter_map(|(_, e)| serde_json::from_str(e).ok())
            .collect()
    }))
}

/// The run `raw` names, held here, for a command that only a run going takes: `ended`'s refusal
/// for one that has ended, and [`unreached`] for one another node drives.
async fn here(
    state: &AppState,
    owner: &str,
    raw: &str,
    ended: impl FnOnce(&str) -> String,
) -> Result<std::sync::Arc<runs::Run>, ApiError> {
    match find(state, owner, raw).await? {
        Found::Here(run) => Ok(run),
        Found::Kept(kept) if kept.ended() => Err(ApiError::new(Code::Stale, ended(&kept.id))),
        Found::Kept(kept) => Err(unreached(&kept)),
    }
}

/// A command to a run going that another node drives, which the relay didn't carry there: the
/// node didn't answer, or is gone (what becomes of its runs then is the cluster's).
fn unreached(kept: &Listed) -> ApiError {
    ApiError::new(
        Code::Busy,
        format!(
            "the server that drives run {} ({}) didn't answer: try again shortly",
            kept.id,
            kept.node.as_deref().unwrap_or("none")
        ),
    )
}

/// A kept run's RUN: its card; or, for a row written before cards were, made from its events.
async fn card_of(state: &AppState, kept: &Listed) -> Result<Value, ApiError> {
    if let Some(mut card) = kept
        .card
        .as_deref()
        .and_then(|c| serde_json::from_str::<serde_json::Map<String, Value>>(c).ok())
    {
        // A card kept before Salsa said which step failed, or how often the last was the same.
        card.entry("failed_step").or_insert(Value::Null);
        // Or that a run stays put on an action nobody confirmed.
        card.entry("lapsed").or_insert(Value::Null);
        // Or whether nobody had confirmed it: one kept then ran, and failed.
        if let Some(Value::Object(step)) = card.get_mut("failed_step") {
            step.entry("unanswered").or_insert(Value::Bool(false));
        }
        if let Some(Value::Object(step)) = card.get_mut("step") {
            step.entry("again").or_insert(Value::Null);
        }
        // Or whether its person put it right.
        if let Some(Value::Object(skill)) = card.get_mut("skill") {
            skill.entry("corrected").or_insert(Value::Bool(false));
        }
        return Ok(Value::Object(card));
    }
    let id = kept.id.clone();
    let whole = state
        .db
        .run(move |s| s.kept_run(&id))
        .await
        .map_err(ApiError::store_failed)?;
    whole
        .and_then(runs::json_of_kept)
        .ok_or_else(|| not_found(&kept.id))
}

/// A person's runs, newest first (the ended ones alone the last to end first), a page at a time:
/// those `which` names, after the run `after` (a cursor's key), at most `limit`; and the key after the page's last, when more
/// come after it. Read from the store, each as the node that holds it says it now when that is
/// this one, else as its card.
pub(crate) async fn page_of(
    state: &AppState,
    owner: &str,
    which: Which,
    after: Option<(i64, i64)>,
    limit: usize,
) -> Result<(Vec<Value>, Option<String>), ApiError> {
    let who = owner.to_owned();
    let mut page = state
        .db
        .run(move |s| s.run_page(&who, which, after, limit + 1))
        .await
        .map_err(ApiError::store_failed)?;
    let more = page.len() > limit;
    page.truncate(limit);
    let next = page
        .last()
        .filter(|_| more)
        .map(|l| l.key(which))
        .map(|(at, order)| format!("{at}.{order}"));
    let mut items = Vec::with_capacity(page.len());
    for kept in &page {
        items.push(match state.runs.get(owner, &kept.id) {
            Some(run) => run.json(),
            None => card_of(state, kept).await?,
        });
    }
    Ok((items, next))
}

/// A cursor's key, as [`page_of`] made it: a run's `Listed::key`.
pub(crate) fn key_of(key: &str) -> Option<(i64, i64)> {
    let (at, order) = key.split_once('.')?;
    Some((at.parse().ok()?, order.parse().ok()?))
}

/// What a `run_list` cursor belongs to: its `ended`, and for the ended ones the order they are in
/// (a cursor of a server that had them by when each began is refused, not read as another place).
fn filters(ended: Option<bool>) -> Value {
    match ended {
        Some(true) => json!(["runs", ended, "by end"]),
        _ => json!(["runs", ended]),
    }
}

/// A `run_list` cursor after `key`, for the runs `ended` names (`waiting_get`'s too).
pub(crate) fn cursor(key: &str, ended: Option<bool>) -> String {
    crate::app_api::cursor_for(key, &filters(ended))
}

/// `GET /runs?ended=B&limit=N&cursor=C`: `RunList`, a page of the caller's runs.
async fn list_op(state: &AppState, owner: &str, uri: &Uri) -> Result<Value, ApiError> {
    let mut errors = Vec::new();
    let params = query_params(uri, "run_list", &["ended", "limit", "cursor"], &mut errors);
    let get = |name: &str| {
        params
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    };
    let ended = match get("ended") {
        None => None,
        Some("true") => Some(true),
        Some("false") => Some(false),
        Some(_) => {
            errors.push(query_error("ended", "must be true or false"));
            None
        }
    };
    let (limit, after) = crate::app_api::paging_for(
        get,
        &filters(ended),
        "belongs to another query: use it with the same ended it came with",
        &mut errors,
    );
    let after = match after.as_deref().map(key_of) {
        None => None,
        Some(Some(key)) => Some(key),
        Some(None) => {
            errors.push(query_error("cursor", "isn't a cursor of run_list's"));
            None
        }
    };
    if !errors.is_empty() {
        return Err(ApiError::fields(errors));
    }
    let which = match ended {
        None => Which::All,
        Some(true) => Which::Ended,
        Some(false) => Which::Going,
    };
    let (items, next) = page_of(state, owner, which, after, limit).await?;
    Ok(json!({
        "items": items,
        "next_cursor": next.map(|key| cursor(&key, ended)),
    }))
}

/// `POST /runs`: `RunRequest` `{task, target, provider?}` or `{task, targets, provider?}`
/// (one or more targets, each once), checked; the run, and whether this started it: a
/// `start_key` that an earlier one came with is answered with that one's run.
async fn create(
    state: &AppState,
    principal: &Principal,
    owner: &str,
    headers: &HeaderMap,
    body: Body,
) -> Result<(Value, bool), ApiError> {
    let doc = crate::admin_api::json_body_within(headers, body, MAX_BODY).await?;
    let Some(fields) = doc.as_object() else {
        return Err(ApiError::fields(vec![body_error(
            "",
            "the body must be a JSON object",
        )]));
    };
    let mut errors = unknown_members(
        fields,
        &[
            "task",
            "target",
            "targets",
            "provider",
            "skill",
            "inputs",
            "start_key",
        ],
        "RunRequest",
    );
    let key = start_key(fields, &mut errors);
    // Before anything is checked that may have changed since (a target, the skill, the runs
    // going): what was asked for then is answered.
    if errors.is_empty()
        && let Some(key) = &key
    {
        let (who, asked) = (owner.to_owned(), key.key.clone());
        let before = state
            .db
            .run(move |s| s.run_keyed(&who, &asked))
            .await
            .map_err(ApiError::store_failed)?;
        if let Some(before) = before {
            return Ok((started_before(state, owner, key, &before).await?, false));
        }
    }
    let text = |name: &str, errors: &mut Vec<FieldError>, required: bool| -> Option<String> {
        match fields.get(name) {
            Some(Value::String(s)) => Some(s.clone()),
            None | Some(Value::Null) if !required => None,
            None => {
                errors.push(body_error(&format!("/{name}"), "is required"));
                None
            }
            Some(_) => {
                errors.push(body_error(&format!("/{name}"), "must be a string"));
                None
            }
        }
    };
    // A run from a skill needs no task of the person's.
    let skill_name = text("skill", &mut errors, false);
    let task = text("task", &mut errors, skill_name.is_none()).map(|t| t.trim().to_owned());
    if let Some(t) = &task
        && !(t.is_empty() && skill_name.is_some())
        && let Err(why) = salsa_control::skills::check_text(t, runs::MAX_TASK)
    {
        errors.push(body_error("/task", why));
    }
    let names = targets_of(fields, &mut errors, |e| text("target", e, true));
    let wanted = text("provider", &mut errors, false);
    if !errors.is_empty() {
        return Err(ApiError::fields(errors));
    }
    let task = task.unwrap_or_default();
    let skill = match skill_name {
        Some(name) => Some(crate::skills_api::for_run(state, principal, &name, fields).await?),
        None => {
            if fields.get("inputs").is_some_and(|v| !v.is_null()) {
                return Err(ApiError::fields(vec![body_error(
                    "/inputs",
                    "fills in a skill's inputs: name the skill",
                )]));
            }
            None
        }
    };
    if let Some((skill, _)) = &skill
        && !skill.settings.targets.is_empty()
    {
        for (pointer, name) in &names {
            if !skill.settings.targets.contains(name) {
                errors.push(body_error(
                    pointer,
                    format!(
                        "isn't one of the targets of skill {}: {}",
                        skill.name,
                        skill.settings.targets.join(", ")
                    ),
                ));
            }
        }
        if !errors.is_empty() {
            return Err(ApiError::fields(errors));
        }
    }
    let mut found = Vec::new();
    let asked: Vec<String> = names.iter().map(|(_, name)| name.clone()).collect();
    for (pointer, name) in names {
        let (who, wanted) = (principal.clone(), name.clone());
        let usable = state
            .db
            .run(move |s| s.usable_target(&who, &wanted))
            .await
            .map_err(ApiError::store_failed)?;
        match usable {
            Some(target) => found.push(target),
            None => errors.push(body_error(
                &pointer,
                format!("no target {name} that you may use"),
            )),
        }
    }
    // Beside the targets' errors, so that a caller hears all that is missing at once.
    let provider = crate::providers_api::choice(state, principal, wanted.as_deref())
        .await?
        .map_err(|why| errors.push(body_error("/provider", why)));
    let (true, Ok(provider)) = (errors.is_empty(), provider) else {
        if let (Some(last), Some(first)) = (errors.last_mut(), asked.first())
            && let Some(hint) = crate::api::what_to_ask(state, principal, first).await?
        {
            last.detail.push_str(&hint);
        }
        return Err(ApiError::fields(errors));
    };
    let mut found = found.into_iter().map(|t| salsa_ipc::runner::Target {
        about: runs::about(t.kind, &t.tags),
        desktop: t.kind != TargetKind::Ssh,
        name: t.name,
    });
    let Some(first) = found.next() else {
        return Err(ApiError::fields(vec![body_error(
            "/targets",
            "names no target",
        )]));
    };
    // With no words of the person's, the run's task is the skill's description.
    let (task, skill) = match skill {
        None => (task, None),
        Some((k, inputs)) => {
            let used = runs::SkillUse {
                name: k.name,
                version: k.version,
                instructions: k.settings.instructions,
                inputs,
                asked: !task.is_empty(),
            };
            let task = if task.is_empty() {
                k.settings.description
            } else {
                task
            };
            (task, Some(used))
        }
    };
    let spec = Spec {
        task,
        target: first.name,
        desktop: first.desktop,
        about: first.about,
        also: found.collect(),
        provider: provider.name.clone(),
        kind: provider.settings.kind.clone(),
        model: provider.settings.model.clone(),
        budget: provider.settings.run_tokens,
        skill,
        guide: None,
    };
    match (state.runs.start(state, owner, spec, key.clone()).await, key) {
        (Ok(run), _) => Ok((run.json(), true)),
        // Another with the key was first, since the look above.
        (Err(runs::NotStarted::Before(before)), Some(key)) => {
            Ok((started_before(state, owner, &key, &before).await?, false))
        }
        (Err(why), _) => Err(not_started(why)),
    }
}

/// A `RunRequest`'s `start_key`, with the hash of its other members: those given (a null is none),
/// in no order.
fn start_key(
    fields: &serde_json::Map<String, Value>,
    errors: &mut Vec<FieldError>,
) -> Option<StartKey> {
    let key = match fields.get("start_key") {
        None | Some(Value::Null) => return None,
        Some(Value::String(key)) if crate::api::token(key, 128) => key.clone(),
        Some(_) => {
            errors.push(body_error(
                "/start_key",
                "must be 1 to 128 characters of A-Z, a-z, 0-9, '.', '_', ':' and '-'",
            ));
            return None;
        }
    };
    let mut asked = Value::Object(fields.clone());
    if let Value::Object(asked) = &mut asked {
        asked.retain(|name, v| name != "start_key" && !v.is_null());
    }
    asked.sort_all_objects();
    Some(StartKey {
        key,
        body: salsa_ipc::hex(&Sha256::digest(asked.to_string().as_bytes())),
    })
}

/// The run that `owner`'s earlier start with `key` began, as it is now; refused when that one asked
/// for something else.
async fn started_before(
    state: &AppState,
    owner: &str,
    key: &StartKey,
    before: &Keyed,
) -> Result<Value, ApiError> {
    if before.body != key.body {
        // The app reads the run's id out of these words (web/app/src/runs/once.ts, `startedInstead`).
        return Err(ApiError::new(
            Code::PreconditionFailed,
            format!(
                "start_key {:?} belongs to run {}, which was asked for something else: send a \
                 new key to start another run",
                key.key, before.run
            ),
        ));
    }
    match find(state, owner, &before.run).await? {
        Found::Here(run) => Ok(run.json()),
        Found::Kept(kept) => card_of(state, &kept).await,
    }
}

/// The most targets of one run.
pub(crate) const MAX_TARGETS: usize = 8;

/// A `RunRequest`'s targets, each with its member's JSON pointer: its `targets` (1 to
/// [`MAX_TARGETS`] names, each once), or else its `target` (`one`), never both.
fn targets_of(
    fields: &serde_json::Map<String, Value>,
    errors: &mut Vec<FieldError>,
    one: impl FnOnce(&mut Vec<FieldError>) -> Option<String>,
) -> Vec<(String, String)> {
    let Some(list) = fields.get("targets").filter(|v| !v.is_null()) else {
        return one(errors)
            .map(|t| ("/target".to_owned(), t))
            .into_iter()
            .collect();
    };
    if fields.get("target").is_some_and(|v| !v.is_null()) {
        errors.push(body_error("/targets", "give target or targets, not both"));
        return Vec::new();
    }
    let names: Option<Vec<&str>> = list
        .as_array()
        .and_then(|items| items.iter().map(Value::as_str).collect());
    let Some(names) = names.filter(|n| (1..=MAX_TARGETS).contains(&n.len())) else {
        errors.push(body_error(
            "/targets",
            format!("must be a list of 1 to {MAX_TARGETS} target names"),
        ));
        return Vec::new();
    };
    let mut out: Vec<(String, String)> = Vec::new();
    for (i, name) in names.into_iter().enumerate() {
        if out.iter().any(|(_, n)| n == name) {
            errors.push(body_error(
                &format!("/targets/{i}"),
                format!("names {name} again"),
            ));
        } else {
            out.push((format!("/targets/{i}"), name.to_owned()));
        }
    }
    out
}

/// `GET /runs/{id}/events?after=N&wait_ms=M`: `{run, events, after}`.
async fn events(state: &AppState, owner: &str, raw: &str, uri: &Uri) -> Result<Value, ApiError> {
    let mut errors = Vec::new();
    let params = query_params(uri, "run_events", &["after", "wait_ms"], &mut errors);
    let mut after = None;
    let mut wait_ms = 0;
    for (name, value) in params {
        match (name, value.parse::<u64>()) {
            ("after", Ok(n)) => after = Some(n),
            ("wait_ms", Ok(n)) if n <= MAX_WAIT_MS => wait_ms = n,
            ("after", Err(_)) => errors.push(query_error("after", "must be an event's seq")),
            _ => errors.push(query_error(
                "wait_ms",
                format!("must be 0 to {MAX_WAIT_MS}"),
            )),
        }
    }
    if !errors.is_empty() {
        return Err(ApiError::fields(errors));
    }
    let wait = std::time::Duration::from_millis(wait_ms);
    let kept = match find(state, owner, raw).await? {
        Found::Here(run) => {
            // A wait ends with the edge's connections (a shutdown, a hand-over), answered with
            // what there is.
            let (events, next) = tokio::select! {
                read = run.events_after(after, wait) => read,
                () = state.finishing.cancelled() => {
                    run.events_after(after, std::time::Duration::ZERO).await
                }
            };
            return Ok(json!({"run": run.json(), "events": events, "after": next}));
        }
        Found::Kept(kept) => kept,
    };
    // A run another node drives, or that has ended, is followed in the store, which
    // its node writes at each change: looked at every FOLLOW_LOOK until an event comes.
    let deadline = tokio::time::Instant::now() + wait;
    let mut kept = kept;
    loop {
        let id = kept.id.clone();
        let read = state
            .db
            .run(move |s| s.run_events_after(&id, after, runs::KEEP_EVENTS))
            .await
            .map_err(ApiError::store_failed)?;
        let Some((now, events, newest)) = read else {
            return Err(not_found(&kept.id));
        };
        kept = now;
        let now_at = tokio::time::Instant::now();
        if !events.is_empty() || kept.ended() || now_at >= deadline {
            let last = events.last().map(|(seq, _)| *seq);
            let next = match last {
                Some(seq) => seq,
                None if kept.ended() => newest.unwrap_or(0).max(after.unwrap_or(0)),
                None => after.unwrap_or(newest.unwrap_or(0)),
            };
            let events: Vec<Value> = events
                .iter()
                .filter_map(|(_, e)| serde_json::from_str(e).ok())
                .collect();
            let run = card_of(state, &kept).await?;
            return Ok(json!({"run": run, "events": events, "after": next}));
        }
        tokio::select! {
            () = tokio::time::sleep_until(deadline.min(now_at + FOLLOW_LOOK)) => {}
            () = state.finishing.cancelled() => {}
        }
        if state.finishing.is_cancelled() {
            let run = card_of(state, &kept).await?;
            let next = after.unwrap_or(newest.unwrap_or(0));
            return Ok(json!({"run": run, "events": [], "after": next}));
        }
    }
}

/// Says in each of `events`' `decided` who decided it, when that wasn't the run's own person:
/// `by_who`, the name an admin's list gives them, from the audit log, which alone keeps it. Only a
/// person who signs in here is told, as they are of who killed their agent (`agent_state`): a
/// service principal reads its runs for people of its own, whom it may show them to.
pub(crate) async fn name_deciders(
    state: &AppState,
    owner: &str,
    events: &mut [Value],
) -> Result<(), ApiError> {
    let decided = |e: &Value| {
        (e["kind"] == "decided")
            .then(|| e["detail"]["approval"].as_str().map(str::to_owned))
            .flatten()
    };
    let approvals: Vec<String> = events.iter().filter_map(decided).collect();
    if approvals.is_empty() || !owner.starts_with("u-") {
        return Ok(());
    }
    let by: std::collections::HashMap<String, String> = state
        .db
        .run(move |s| {
            let mut by = std::collections::HashMap::new();
            for id in approvals {
                let filter = salsa_control::audit::AuditFilter {
                    action: Some("approval.decided".into()),
                    subject: Some(id.clone()),
                    ..Default::default()
                };
                if let Some(entry) = s.audit_find(&filter, None, false, 1)?.pop() {
                    by.insert(id, entry.actor);
                }
            }
            Ok(by)
        })
        .await
        .map_err(ApiError::store_failed)?;
    // A decision made through the agent's own client is its person's (`…/for:u-…`).
    let others = |id: &String| id.starts_with("u-") && id != owner;
    let names = crate::recording::names(
        state,
        by.values().filter(|id| others(id)).cloned().collect(),
    )
    .await?;
    for event in events {
        if let Some(name) = decided(event)
            .and_then(|id| by.get(&id))
            .and_then(|who| names.get(who))
        {
            event["detail"]["by_who"] = name.as_str().into();
        }
    }
    Ok(())
}

/// How often a follower of a run that another node drives looks for its new events in the store.
const FOLLOW_LOOK: std::time::Duration = std::time::Duration::from_millis(250);

/// The most bytes of an Ask's body, and of a run message's with a picture:
/// the picture's base64, and the words.
pub const MAX_ASK_BODY: usize = runs::MAX_PICTURE.div_ceil(3) * 4 + MAX_BODY;

/// A message's words, `fields`' `name`: 1 to [`runs::MAX_MESSAGE`] characters, trimmed, with no
/// NUL. What is wrong goes to `errors`.
fn words_of(
    fields: &serde_json::Map<String, Value>,
    name: &str,
    errors: &mut Vec<FieldError>,
) -> String {
    let pointer = format!("/{name}");
    match fields.get(name) {
        Some(Value::String(t)) => {
            let t = t.trim();
            if t.is_empty() || t.chars().count() > runs::MAX_MESSAGE || t.contains('\0') {
                errors.push(body_error(
                    &pointer,
                    format!("must be 1 to {} characters, with no NUL", runs::MAX_MESSAGE),
                ));
            }
            t.to_owned()
        }
        None => {
            errors.push(body_error(&pointer, "is required"));
            String::new()
        }
        Some(_) => {
            errors.push(body_error(&pointer, "must be a string"));
            String::new()
        }
    }
}

/// An Ask's picture, `fields`' `picture`: none when it is absent or
/// null. What is wrong goes to `errors`.
fn picture_of(
    fields: &serde_json::Map<String, Value>,
    errors: &mut Vec<FieldError>,
) -> Option<runs::Picture> {
    match fields.get("picture") {
        None | Some(Value::Null) => None,
        Some(Value::String(b64)) => runs::Picture::of(b64)
            .map_err(|why| errors.push(body_error("/picture", why)))
            .ok(),
        Some(_) => {
            errors.push(body_error("/picture", "must be a string"));
            None
        }
    }
}

/// `POST /runs/{id}/messages`: `RunMessage` `{text, picture}`; the `message` event it made. A
/// picture of the person's screen goes only to an Ask's guide run.
async fn message(
    state: &AppState,
    owner: &str,
    raw: &str,
    headers: &HeaderMap,
    body: Body,
) -> Result<Value, ApiError> {
    // Only an Ask's message may bring a picture, and so be the larger: what else is wrong with
    // the request is said as before.
    let most = match find(state, owner, raw).await {
        Ok(Found::Here(run)) if run.spec.guide.is_some() => MAX_ASK_BODY,
        _ => MAX_BODY,
    };
    let doc = crate::admin_api::json_body_within(headers, body, most).await?;
    let Some(fields) = doc.as_object() else {
        return Err(ApiError::fields(vec![body_error(
            "",
            "the body must be a JSON object",
        )]));
    };
    let mut errors = unknown_members(fields, &["text", "picture"], "RunMessage");
    let text = words_of(fields, "text", &mut errors);
    let picture = picture_of(fields, &mut errors);
    if !errors.is_empty() {
        return Err(ApiError::fields(errors));
    }
    let run = here(state, owner, raw, |id| {
        format!("run {id} has ended: start another")
    })
    .await?;
    if let Some(guide) = &run.spec.guide {
        // Each question is decided again: an admin may have forbidden the Ask since.
        let asked =
            crate::policy::Asked::guide(&run.spec.target, &guide.session, &text, &run.lane());
        crate::policy::rest_gate(state, &run.principal, &asked).await?;
    } else if picture.is_some() {
        return Err(ApiError::fields(vec![body_error(
            "/picture",
            "goes only to an Ask about your screen: this run sees its own",
        )]));
    }
    runs::message(state, &run, &text, picture, None).map_err(|unsaid| match unsaid {
        // A message here is to the run, not to one question of its: never `Answered`.
        runs::Unsaid::Ended | runs::Unsaid::Answered => ApiError::new(
            Code::Stale,
            format!("run {} has ended: start another", run.id),
        ),
        runs::Unsaid::Full => ApiError::new(
            Code::InvalidRequest,
            format!(
                "the agent hasn't read your last {} messages yet: wait for its next turn",
                runs::MAX_UNREAD
            ),
        ),
    })
}

/// The person's own running desktop session `raw` names: 404 for none of
/// theirs (another's, an embed session's, a terminal, one that ended).
fn own_desktop(
    state: &AppState,
    principal: &Principal,
    raw: &str,
) -> Result<(String, crate::hub::Hub), ApiError> {
    let missing = || {
        ApiError::new(
            Code::NotFound,
            "no running desktop session of yours has that id",
        )
    };
    let id = percent_decode(raw).ok_or_else(missing)?;
    let hub = crate::hub::lookup_owned(&state.sessions, &id, principal)
        .filter(|h| !h.is_closed() && h.embed_user().is_none() && h.info.desktop)
        .ok_or_else(missing)?;
    Ok((id, hub))
}

/// The principal an Ask's decision is made for before its run is there: a run's of `owner`'s on
/// `target`, as the run's will be.
fn asking(owner: &str, target: &str) -> Principal {
    Principal::Run(Box::new(salsa_control::RunPrincipal::new(
        "ru-ask",
        owner,
        &[target.to_owned()],
    )))
}

/// `GET /live-sessions/{id}/ask` (`live_session_ask_get`): whether the
/// person may ask about their session's screen (the policy's `guide.ask` on its target, as it is
/// now), and their Ask going on it, if one is: `{allowed, run}`. The app shows its Ask control
/// only when it is allowed.
pub(crate) async fn ask_get(
    state: &AppState,
    principal: &Principal,
    raw: &str,
    uri: &Uri,
) -> Result<Response, ApiError> {
    no_query(uri, "live_session_ask_get")?;
    let owner = owner(principal)?;
    let (id, hub) = own_desktop(state, principal, raw)?;
    let asked = crate::policy::Asked::guide(&hub.info.target, &id, "", "");
    let allowed = crate::policy::allows(state, &asking(&owner, &hub.info.target), &asked).await?;
    let run = going_ask(state, &owner, &id).map(|r| r.json());
    Ok(axum::Json(json!({"allowed": allowed, "run": run})).into_response())
}

/// The person's Ask going on their session `id`, if one is.
fn going_ask(state: &AppState, owner: &str, id: &str) -> Option<std::sync::Arc<runs::Run>> {
    state
        .runs
        .of(owner)
        .into_iter()
        .find(|r| r.spec.guides(id) && !r.state().ended())
}

/// `POST /live-sessions/{id}/ask` (`live_session_ask`): `AskRequest`
/// `{question, picture, provider}` on the person's own running desktop session; the guide run
/// that answers it (`RUN`, 201). The picture is the one the person saw and sent: none goes
/// otherwise. Decided by the policy as `guide.ask` on the session's target (`policy_denied`, 403,
/// audited); one Ask at a time on a session (`exists`, 412, naming it).
pub(crate) async fn ask(
    state: &AppState,
    principal: &Principal,
    raw: &str,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    no_query(uri, "live_session_ask")?;
    let owner = owner(principal)?;
    let (id, hub) = own_desktop(state, principal, raw)?;
    let doc = crate::admin_api::json_body_within(headers, body, MAX_ASK_BODY).await?;
    let Some(fields) = doc.as_object() else {
        return Err(ApiError::fields(vec![body_error(
            "",
            "the body must be a JSON object",
        )]));
    };
    let mut errors = unknown_members(fields, &["question", "picture", "provider"], "AskRequest");
    let question = words_of(fields, "question", &mut errors);
    let picture = picture_of(fields, &mut errors);
    let wanted = match fields.get("provider") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => {
            errors.push(body_error("/provider", "must be a string"));
            None
        }
    };
    if !errors.is_empty() {
        return Err(ApiError::fields(errors));
    }
    if let Some(run) = going_ask(state, &owner, &id) {
        return Err(ApiError::new(
            Code::Exists,
            format!("your Ask {} is open on this session: ask there", run.id),
        ));
    }
    let target = hub.info.target.clone();
    let (who, name) = (principal.clone(), target.clone());
    let usable = state
        .db
        .run(move |s| s.usable_target(&who, &name))
        .await
        .map_err(ApiError::store_failed)?
        .ok_or_else(|| {
            ApiError::new(
                Code::Forbidden,
                format!("you may no longer use the target {target}"),
            )
        })?;
    let provider = crate::providers_api::chosen(state, principal, wanted.as_deref()).await?;
    let spec = Spec {
        task: question.clone(),
        target: usable.name,
        desktop: true,
        about: runs::about(usable.kind, &usable.tags),
        also: Vec::new(),
        provider: provider.name.clone(),
        kind: provider.settings.kind.clone(),
        model: provider.settings.model.clone(),
        budget: provider.settings.run_tokens,
        skill: None,
        guide: Some(runs::Guide {
            session: id.clone(),
        }),
    };
    let run = std::sync::Arc::new(runs::Run::new(&owner, spec));
    let asked = crate::policy::Asked::guide(&run.spec.target, &id, &question, &run.lane());
    crate::policy::rest_gate(state, &run.principal, &asked).await?;
    run.asked_first(&question, picture);
    let run = state
        .runs
        .begin(state, run, None)
        .await
        .map_err(not_started)?;
    tracing::info!(run = %run.id, session = %id, "an Ask began");
    Ok((StatusCode::CREATED, axum::Json(run.json())).into_response())
}

/// Why a run didn't start, as the API says it.
fn not_started(why: runs::NotStarted) -> ApiError {
    match why {
        runs::NotStarted::TooMany(most) => ApiError::new(
            Code::InvalidRequest,
            format!(
                "you have {most} runs going, the most at once: stop one, or wait for one to end"
            ),
        ),
        // Only a start with a key is refused by one: `create` answers it.
        runs::NotStarted::Before(before) => ApiError::new(
            Code::PreconditionFailed,
            format!("an earlier start with this key began run {}", before.run),
        ),
        runs::NotStarted::Store(e) => ApiError::store_failed(e),
    }
}

/// The confirmation `approval` of the run `raw` names (both percent-encoded), when the caller is
/// who decides it.
async fn theirs_to_decide(
    state: &AppState,
    principal: &Principal,
    owner: &str,
    raw: &str,
    approval: &str,
) -> Result<crate::approvals::Approval, ApiError> {
    let id = percent_decode(approval).unwrap_or_default();
    let none = || ApiError::new(Code::NotFound, format!("no confirmation {id} of this run"));
    // An ended run holds no confirmation, wherever it ran.
    let run = match find(state, owner, raw).await? {
        Found::Here(run) => run,
        Found::Kept(kept) if kept.ended() => return Err(none()),
        Found::Kept(kept) => return Err(unreached(&kept)),
    };
    let held = state
        .approvals
        .get(&id)
        .filter(|a| a.binding.principal == run.principal.id() && a.user() == principal.id())
        .ok_or_else(none)?;
    // Held for an approver (approver role): not the run's person's to decide, approver or not.
    if !held.decided_by(principal.id(), false) {
        return Err(crate::me_approvals_api::not_yours_to_decide(&held));
    }
    Ok(held)
}

/// `POST /runs/{id}/confirmations/{approval}`: `{decision: confirm | decline}`; the approval
/// decided, as `{approval, decision}`.
async fn decide(
    state: &AppState,
    principal: &Principal,
    owner: &str,
    raw: &str,
    approval: &str,
    headers: &HeaderMap,
    body: Body,
) -> Result<Value, ApiError> {
    let doc = crate::admin_api::json_body_within(headers, body, MAX_BODY).await?;
    let confirm = match doc.as_object().map(|f| (f.len(), f.get("decision"))) {
        Some((1, Some(Value::String(d)))) if d == "confirm" => true,
        Some((1, Some(Value::String(d)))) if d == "decline" => false,
        _ => {
            return Err(ApiError::fields(vec![body_error(
                "/decision",
                "the body must be {\"decision\": \"confirm\"} or {\"decision\": \"decline\"}",
            )]));
        }
    };
    // One that nobody confirmed in time stays expired: declining it answers the run, which stays
    // put on it, and only asking again can have it confirmed.
    if let Found::Here(run) = find(state, owner, raw).await?
        && let Some(lapse) = run.lapsed()
        && percent_decode(approval).as_deref() == Some(&lapse.approval)
    {
        if !confirm && run.answer_lapse(state, owner, runs::LapseAnswer::Decline) {
            return Ok(json!({"approval": lapse.approval, "decision": "declined"}));
        }
        return Err(ApiError::new(
            Code::Stale,
            format!(
                "nobody answered confirmation {} in time: ask again to confirm its action",
                lapse.approval
            ),
        ));
    }
    let held = theirs_to_decide(state, principal, owner, raw, approval).await?;
    let id = &held.id;
    match state.approvals.decide(&held.id, confirm) {
        Ok(decided) => {
            crate::approvals::decided(state, &decided, crate::approvals::Via::Page, owner, None);
            Ok(json!({"approval": decided.id, "decision": decided.status.as_str()}))
        }
        Err(Some(status)) => Err(ApiError::new(
            Code::Stale,
            format!(
                "confirmation {id} is {}: only a pending one can be decided",
                status.as_str()
            ),
        )),
        Err(None) => Err(ApiError::new(
            Code::NotFound,
            format!("no confirmation {id} of this run"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_operations_are_found_by_method_and_path() {
        let find = |m: Method, p: &str| RunOp::find(&m, p);
        assert_eq!(find(Method::GET, "runs"), Some(RunOp::List));
        assert_eq!(find(Method::POST, "runs"), Some(RunOp::Create));
        assert_eq!(find(Method::GET, "providers"), Some(RunOp::ProviderList));
        assert_eq!(
            find(Method::GET, "runs/ru-1/events"),
            Some(RunOp::Events("ru-1".into()))
        );
        assert_eq!(
            find(Method::POST, "runs/ru-1/stop"),
            Some(RunOp::Stop("ru-1".into()))
        );
        assert_eq!(
            find(Method::POST, "runs/ru-1/confirmations/ap-2"),
            Some(RunOp::Decide("ru-1".into(), "ap-2".into()))
        );
        assert_eq!(
            find(Method::GET, "runs/ru-1/confirmations/ap-2"),
            Some(RunOp::Confirmation("ru-1".into(), "ap-2".into()))
        );
        assert_eq!(
            find(Method::POST, "runs/ru-1/wake"),
            Some(RunOp::Wake("ru-1".into()))
        );
        assert_eq!(RunOp::Wake("ru-1".into()).id(), "run_wake");
        assert_eq!(
            find(Method::POST, "runs/ru-1/ask-again"),
            Some(RunOp::AskAgain("ru-1".into()))
        );
        assert_eq!(RunOp::AskAgain("ru-1".into()).id(), "run_ask_again");
        assert_eq!(
            find(Method::POST, "runs/ru-1/done"),
            Some(RunOp::Done("ru-1".into()))
        );
        assert_eq!(find(Method::GET, "runs/ru-1/done"), None);
        assert_eq!(RunOp::Done("ru-1".into()).id(), "run_done");
        assert_eq!(
            find(Method::POST, "runs/ru-1/messages"),
            Some(RunOp::Message("ru-1".into()))
        );
        assert_eq!(find(Method::GET, "runs/ru-1/messages"), None);
        assert_eq!(find(Method::GET, "runs/ru-1/stop"), None);
        assert_eq!(find(Method::POST, "runs//stop"), None);
        assert_eq!(find(Method::DELETE, "runs"), None);
    }

    /// The embed kit: an embedder's backend, a service principal calling with DPoP, starts runs
    /// of its own, with its roles' providers and targets, follows and stops them; a person's
    /// calls don't see them, nor it a person's; and a kill of the principal stops them.
    #[tokio::test]
    async fn a_service_principal_runs_agents_of_its_own() {
        use crate::app_api::tests::{
            LOGIN_HOST, SO, call, dpop, h, login_state, ok, problem, signed_in, with,
        };
        use crate::oauth::testing::TestAgent;
        use salsa_control::providers::Settings;
        use salsa_ipc::keys::Precondition;

        let (state, _root, sp) = login_state().await;
        let (cookie, alice) = signed_in(&state, "alice", &["ops"]).await;
        state
            .db
            .run(|s| {
                for (name, roles) in [
                    ("claude", vec!["ops".to_owned()]),
                    ("theirs", vec!["hr".to_owned()]),
                ] {
                    let settings = Settings {
                        kind: "anthropic".into(),
                        model: "claude-opus-5-5".into(),
                        base_url: "http://127.0.0.1:9".into(),
                        roles,
                        run_tokens: 1000,
                        ca_certificates: String::new(),
                    };
                    s.put_provider(name, &settings, true, &Precondition::Absent, "dev", 1)?
                        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
                }
                Ok(())
            })
            .await
            .unwrap();
        let agent = TestAgent::new(&state, &sp);
        let app = crate::http::router(state.clone());
        let by_dpop = |method: &str, uri: &str| dpop(&agent, method, LOGIN_HOST, uri);
        let browser = with(
            &h(&[("host", LOGIN_HOST), SO]),
            std::slice::from_ref(&cookie),
        );

        // Its providers are its roles': claude (ops), not theirs (hr).
        let providers = call(
            &app,
            "GET",
            "/api/v1/providers",
            &by_dpop("GET", "/api/v1/providers"),
            None,
        )
        .await;
        assert_eq!(
            ok(&providers)["items"],
            json!([{"name": "claude", "kind": "anthropic", "model": "claude-opus-5-5"}])
        );
        // A run on one of its targets, with the one provider it may use.
        let body = Some(r#"{"task": "say hello", "target": "dev-ssh"}"#.to_owned());
        let created = call(
            &app,
            "POST",
            "/api/v1/runs",
            &by_dpop("POST", "/api/v1/runs"),
            body,
        )
        .await;
        assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
        let run = created.json.clone();
        let id = run["id"].as_str().unwrap().to_owned();
        assert_eq!(run["provider"], "claude");
        let held = state.runs.get(&sp, &id).expect("the principal's run");
        assert_eq!(held.principal.id(), format!("{id}/for:{sp}"));
        // Its sessions' certificates name it: their key ID is one the keys process signs.
        let key_id = salsa_ipc::keys::key_id(
            salsa_ipc::keys::CertKind::Agent,
            held.principal.id(),
            "s-0123456789abcdef01234567",
        );
        assert!(salsa_ipc::keys::valid_key_id(&key_id), "{key_id}");
        // Its principal has the service principal's roles, on its one target.
        let principal = held.principal.clone();
        let (on, off) = state
            .db
            .run(move |s| {
                Ok((
                    s.usable_target(&principal, "dev-ssh")?.is_some(),
                    s.usable_target(&principal, "ops-vnc")?.is_some(),
                ))
            })
            .await
            .unwrap();
        assert!(on && !off, "the run's target, and no other");
        // It plays its runs' recordings, and no one else's.
        let plays = crate::recording::plays(&state, &Principal::Service(sp.clone()))
            .await
            .unwrap();
        assert!(plays.may(&format!("{id}/for:{sp}")) && plays.may(&sp));
        assert!(!plays.may(&format!("{id}/for:{alice}")) && !plays.may(&alice));
        // A provider of another role is refused, as a target it may not use.
        for (body, member) in [
            (
                r#"{"task": "t", "target": "dev-ssh", "provider": "theirs"}"#,
                "/provider",
            ),
            (
                r#"{"task": "t", "target": "nope", "provider": "claude"}"#,
                "/target",
            ),
        ] {
            let refused = call(
                &app,
                "POST",
                "/api/v1/runs",
                &by_dpop("POST", "/api/v1/runs"),
                Some(body.into()),
            )
            .await;
            problem(&refused, 400, "invalid_request", &[("body", member)]);
        }
        // It hears all that is missing at once, with its own roles and its admin's command: the
        // same words for a target that is there and one that isn't.
        state
            .db
            .run(|s| {
                let entry = crate::app_api::tests::target_input("hr-ssh", "ssh", &["hr"])
                    .check()
                    .map_err(|e| anyhow::anyhow!(e))?;
                Ok(s.add_target(&entry, false, 1).map(drop)?)
            })
            .await
            .unwrap();
        let mut said = Vec::new();
        for target in ["hr-ssh", "nope"] {
            let refused = call(
                &app,
                "POST",
                "/api/v1/runs",
                &by_dpop("POST", "/api/v1/runs"),
                Some(format!(
                    r#"{{"task": "t", "target": "{target}", "provider": "theirs"}}"#
                )),
            )
            .await;
            let both = [("body", "/target"), ("body", "/provider")];
            problem(&refused, 400, "invalid_request", &both);
            let text = refused.json.to_string();
            assert!(text.contains("(your roles: lab, ops)"), "{text}");
            assert!(
                text.contains(&format!("salsa principal check ci --target {target}")),
                "{text}"
            );
            said.push(text.replace(target, "T"));
        }
        assert_eq!(said[0], said[1], "whether the target is there");

        // A run over two of its targets has its roles on both, and on
        // no other; each target is one it may use, named once, and a request names target or
        // targets, not both.
        let body = r#"{"task": "copy it", "targets": ["dev-ssh", "ops-vnc"]}"#;
        let created = call(
            &app,
            "POST",
            "/api/v1/runs",
            &by_dpop("POST", "/api/v1/runs"),
            Some(body.into()),
        )
        .await;
        assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
        assert_eq!(
            (
                &created.json["target"],
                &created.json["targets"],
                &created.json["kind"]
            ),
            (
                &json!("dev-ssh"),
                &json!(["dev-ssh", "ops-vnc"]),
                &json!("terminal")
            )
        );
        let both = state
            .runs
            .get(&sp, created.json["id"].as_str().unwrap())
            .expect("the run over two targets");
        assert_eq!(both.spec.also[0].name, "ops-vnc");
        assert!(both.spec.also[0].desktop);
        let principal = both.principal.clone();
        let usable = state
            .db
            .run(move |s| {
                Ok(["dev-ssh", "ops-vnc", "lab-ssh"]
                    .map(|t| s.usable_target(&principal, t).map(|u| u.is_some())))
            })
            .await
            .unwrap()
            .map(Result::unwrap);
        assert_eq!(
            usable,
            [true, true, false],
            "the run's targets, and no other"
        );
        both.stop(&sp);
        for (body, member) in [
            (
                r#"{"task": "t", "targets": ["dev-ssh", "nope"]}"#,
                "/targets/1",
            ),
            (
                r#"{"task": "t", "targets": ["dev-ssh", "dev-ssh"]}"#,
                "/targets/1",
            ),
            (r#"{"task": "t", "targets": []}"#, "/targets"),
            (r#"{"task": "t", "targets": "dev-ssh"}"#, "/targets"),
            (
                r#"{"task": "t", "target": "dev-ssh", "targets": ["ops-vnc"]}"#,
                "/targets",
            ),
        ] {
            let refused = call(
                &app,
                "POST",
                "/api/v1/runs",
                &by_dpop("POST", "/api/v1/runs"),
                Some(body.into()),
            )
            .await;
            problem(&refused, 400, "invalid_request", &[("body", member)]);
        }

        // It lists and follows its run; alice sees neither, and her list hasn't it.
        let list = call(
            &app,
            "GET",
            "/api/v1/runs",
            &by_dpop("GET", "/api/v1/runs"),
            None,
        )
        .await;
        // Newest first: the run over two targets, then this one.
        let ids: Vec<&Value> = ok(&list)["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| &r["id"])
            .collect();
        assert_eq!(ids[..2], [&created.json["id"], &json!(id)]);
        let events = format!("/api/v1/runs/{id}/events");
        let followed = call(&app, "GET", &events, &by_dpop("GET", &events), None).await;
        assert_eq!(ok(&followed)["run"]["id"], id.as_str());
        let hers = call(&app, "GET", &events, &browser, None).await;
        problem(&hers, 404, "not_found", &[]);
        let her_list = call(&app, "GET", "/api/v1/runs", &browser, None).await;
        assert_eq!(ok(&her_list)["items"], json!([]));
        // Nor does the principal see alice's.
        let alice_run = state.runs.keep_for_test(
            &alice,
            runs::Spec {
                task: "hers".into(),
                target: "dev-ssh".into(),
                desktop: false,
                about: String::new(),
                also: Vec::new(),
                provider: "claude".into(),
                kind: "anthropic".into(),
                model: "claude-opus-5-5".into(),
                budget: 1000,
                skill: None,
                guide: None,
            },
        );
        let theirs = format!("/api/v1/runs/{}/stop", alice_run.id);
        let refused = call(&app, "POST", &theirs, &by_dpop("POST", &theirs), None).await;
        problem(&refused, 404, "not_found", &[]);
        assert!(alice_run.stop(&alice), "alice's run went on");

        // It stops its run.
        let stop = format!("/api/v1/runs/{id}/stop");
        let stopped = call(&app, "POST", &stop, &by_dpop("POST", &stop), None).await;
        assert!(ok(&stopped)["ended_at"].is_string(), "{stopped:?}");

        // A kill of the principal stops the runs it has going.
        let going = state.runs.keep_for_test(
            &sp,
            runs::Spec {
                task: "more".into(),
                target: "dev-ssh".into(),
                desktop: false,
                about: String::new(),
                also: Vec::new(),
                provider: "claude".into(),
                kind: "anthropic".into(),
                model: "claude-opus-5-5".into(),
                budget: 1000,
                skill: None,
                guide: None,
            },
        );
        crate::kills::kill_as(&state, &sp, "u-admin", "a test")
            .await
            .unwrap();
        assert!(!going.stop("again"), "the kill stopped it");
    }

    /// An embedder's backend, a service principal calling with DPoP, pauses and
    /// hands back the sessions of the runs it has going (`agent_session_lease`, the agent
    /// element's `source.lease`), audited as it; a person's run's session is 404 to it, its own
    /// 404 to her, and one of a run that ended 404; a live view's slot never takes it over.
    #[tokio::test]
    async fn an_embedder_pauses_and_hands_back_its_runs_sessions() {
        use crate::app_api::tests::{
            LOGIN_HOST, SO, call, dpop, h, login_state, ok, problem, signed_in, with,
        };
        use crate::oauth::testing::TestAgent;
        use salsa_proto::control::LeaseState;

        let (state, _root, sp) = login_state().await;
        let (cookie, alice) = signed_in(&state, "alice", &["ops"]).await;
        let agent = TestAgent::new(&state, &sp);
        let app = crate::http::router(state.clone());
        let browser = with(
            &h(&[("host", LOGIN_HOST), SO]),
            std::slice::from_ref(&cookie),
        );
        let spec = || runs::Spec {
            task: "t".into(),
            target: "ops-vnc".into(),
            desktop: true,
            about: String::new(),
            also: Vec::new(),
            provider: "claude".into(),
            kind: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            budget: 1000,
            skill: None,
            guide: None,
        };
        let ours = state.runs.keep_for_test(&sp, spec());
        let hers = state.runs.keep_for_test(&alice, spec());
        let (desk, _) = state
            .agents
            .insert_desk(ours.principal.id(), &ours.id, "ops-vnc", false);
        let (her_desk, _) =
            state
                .agents
                .insert_desk(hers.principal.id(), &hers.id, "ops-vnc", false);
        let uri = |handle: &str| format!("/api/v1/me/agent-sessions/{handle}/lease");
        let lease = |handle: &str, body: &str| {
            let uri = uri(handle);
            let headers = dpop(&agent, "POST", LOGIN_HOST, &uri);
            let app = app.clone();
            let body = body.to_owned();
            async move { call(&app, "POST", &uri, &headers, Some(body)).await }
        };

        // A pause and a hand-back of its run's session, each answering the lease.
        let paused = lease(&desk.handle, r#"{"op": "pause"}"#).await;
        assert_eq!(ok(&paused)["lease"], json!({"state": "paused", "epoch": 1}));
        assert_eq!(paused.json["handle"], desk.handle.as_str());
        // A slot that doesn't watch is refused; so is its user's view, a live view's slot,
        // which never takes control.
        let take = lease(&desk.handle, r#"{"op": "take_over", "viewer": "vw-x"}"#).await;
        problem(&take, 409, "precondition_failed", &[]);
        let (watched, played) = state
            .agents
            .insert_watched_desk(ours.principal.id(), "ops-vnc");
        let (_view, link) = crate::hub::testing::Conn::live("a user (live view)");
        let view = played
            .hub
            .join("jkt".into(), link, salsa_proto::control::Egress::Stills)
            .await
            .expect("joined");
        let body = json!({"op": "take_over", "viewer": view.viewer_id}).to_string();
        let take = lease(&watched.handle, &body).await;
        problem(&take, 409, "precondition_failed", &[]);
        assert_eq!(
            take.json["detail"],
            format!(
                "viewer {} is a live view: take over from Salsa's page, or, for a view in an \
                 embedder's own page, ask for its ticket with \"control\": true (embed_ticket)",
                view.viewer_id
            )
        );
        assert_eq!(watched.lease.view().state, LeaseState::Agent);
        let back = lease(&desk.handle, r#"{"op": "hand_back"}"#).await;
        assert_eq!(ok(&back)["lease"], json!({"state": "agent", "epoch": 2}));
        let entries = crate::lease::tests::entries(&state, "session.lease").await;
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert!(
            entries.iter().all(|(actor, _, _)| *actor == sp),
            "{entries:?}"
        );

        // A person's run's session is 404 to it, and its run's to her.
        let refused = lease(&her_desk.handle, r#"{"op": "pause"}"#).await;
        problem(&refused, 404, "not_found", &[]);
        assert_eq!(her_desk.lease.view().state, LeaseState::Agent);
        let refused = call(
            &app,
            "POST",
            &uri(&desk.handle),
            &browser,
            Some(r#"{"op": "pause"}"#.into()),
        )
        .await;
        problem(&refused, 404, "not_found", &[]);
        assert_eq!(desk.lease.view().state, LeaseState::Agent);

        // Its run's session, once the run ended, is no agent's of its.
        ours.end_for_test();
        let refused = lease(&desk.handle, r#"{"op": "pause"}"#).await;
        problem(&refused, 404, "not_found", &[]);
        hers.end_for_test();
    }

    /// A person's runs are read from the store a page at a time, as far back as
    /// there are runs. With 2,000 ended runs seeded, `run_list`'s first page is the newest 50 and
    /// a cursor, and its pages go back to the oldest; a cursor of another query is refused;
    /// `waiting_get` gives the runs going and the newest 50 ended, with the cursor of the rest.
    #[tokio::test]
    async fn a_person_s_runs_are_listed_a_page_at_a_time_to_the_oldest() {
        use tower::ServiceExt;
        const MANY: usize = 2000;
        let dir = tempfile::tempdir().unwrap();
        let state = crate::lease::tests::dev_state(dir.path()).await;
        state
            .db
            .run(|s| {
                for n in 0..MANY {
                    let id = format!("ru-{n:04}");
                    let card = json!({"id": id, "task": format!("task {n}"), "state": "done"});
                    let row = salsa_control::runs::RunRow {
                        id,
                        owner: "dev".into(),
                        spec: "{}".into(),
                        state: "done".into(),
                        tokens: 0,
                        created_at: 1_000 + (n / 7) as i64,
                        ended_at: Some(5_000),
                        stopped_by: None,
                        unread: "[]".into(),
                        wait: None,
                        card: Some(card.to_string()),
                    };
                    s.put_run(&row, &[], 0)?;
                }
                Ok(())
            })
            .await
            .unwrap();
        let going = state
            .runs
            .started_for_test(&state, "dev", spec_for_test(), runs::State::Asking)
            .await;
        let get = |uri: String| {
            let state = state.clone();
            async move {
                let request = axum::http::Request::get(&uri)
                    .header("host", crate::lease::tests::DEV_HOST)
                    .body(Body::empty())
                    .unwrap();
                let answer = crate::http::router(state).oneshot(request).await.unwrap();
                let status = answer.status();
                let bytes = http_body_util::BodyExt::collect(answer.into_body())
                    .await
                    .unwrap()
                    .to_bytes();
                (status, serde_json::from_slice::<Value>(&bytes).unwrap())
            }
        };
        let ids = |page: &Value| -> Vec<String> {
            page["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["id"].as_str().unwrap().to_owned())
                .collect()
        };

        // The first page: the newest 50 (the run going, then the newest ended), and a cursor.
        let (status, first) = get("/api/v1/runs".into()).await;
        assert_eq!(status, StatusCode::OK, "{first}");
        let first_ids = ids(&first);
        assert_eq!(first_ids.len(), crate::app_api::DEFAULT_LIMIT);
        assert_eq!(first_ids[0], going.id);
        assert_eq!(first_ids[1], "ru-1999");
        assert!(first["next_cursor"].is_string());

        // The ended ones, 200 a page, back to the oldest: every one once, newest first.
        let mut seen = Vec::new();
        let mut uri = "/api/v1/runs?ended=true&limit=200".to_owned();
        let mut pages = 0;
        loop {
            let (status, page) = get(uri.clone()).await;
            assert_eq!(status, StatusCode::OK, "{page}");
            pages += 1;
            let page_ids = ids(&page);
            assert!(page_ids.len() <= 200);
            seen.extend(page_ids);
            match page["next_cursor"].as_str() {
                Some(next) => uri = format!("/api/v1/runs?ended=true&limit=200&cursor={next}"),
                None => break,
            }
        }
        assert_eq!(pages, MANY / 200);
        let want: Vec<String> = (0..MANY).rev().map(|n| format!("ru-{n:04}")).collect();
        assert_eq!(seen, want);
        // The runs going alone; and a cursor of another query's refused.
        let (_, only) = get("/api/v1/runs?ended=false".into()).await;
        assert_eq!(ids(&only), std::slice::from_ref(&going.id));
        let cursor = first["next_cursor"].as_str().unwrap();
        let (status, refused) = get(format!("/api/v1/runs?ended=true&cursor={cursor}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        let (status, _) = get("/api/v1/runs?ended=maybe".into()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // What waits: the run going and the newest 50 ended, and the cursor of the rest, which
        // run_list follows from the 51st.
        let (status, waiting) = get("/api/v1/me/waiting".into()).await;
        assert_eq!(status, StatusCode::OK, "{waiting}");
        let runs: Vec<String> = waiting["runs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(runs.len(), 1 + crate::app_api::DEFAULT_LIMIT);
        assert_eq!(runs[0], going.id);
        assert_eq!(runs[1..], want[..crate::app_api::DEFAULT_LIMIT]);
        let older = waiting["ended_cursor"].as_str().unwrap();
        let (_, next) = get(format!("/api/v1/runs?ended=true&cursor={older}")).await;
        assert_eq!(ids(&next)[0], want[crate::app_api::DEFAULT_LIMIT]);
    }

    /// What waits, asked with the version a page has,
    /// carries what changed from it. With 50 ended runs and one going, of about 700 bytes each, a
    /// change of one ended run answers that run and every run's id, a few kB where the whole lists
    /// are over 35 kB; the approvals and the sessions, unchanged, are null. A newer ended run
    /// pushes the oldest out of the ids, and a version this server didn't make answers every run.
    #[tokio::test]
    async fn what_waits_after_a_version_carries_the_runs_that_changed() {
        use tower::ServiceExt;
        const ENDED: usize = crate::app_api::DEFAULT_LIMIT;
        let dir = tempfile::tempdir().unwrap();
        let state = crate::lease::tests::dev_state(dir.path()).await;
        let row = |n: usize, summary: &str| {
            let id = format!("ru-{n:024}");
            let card = json!({"id": id, "task": format!("Check the disk of the build host {n}"),
                              "state": "done", "summary": summary});
            salsa_control::runs::RunRow {
                id,
                owner: "dev".into(),
                spec: "{}".into(),
                state: "done".into(),
                tokens: 0,
                created_at: 1_000 + n as i64,
                ended_at: Some(5_000),
                stopped_by: None,
                unread: "[]".into(),
                wait: None,
                card: Some(card.to_string()),
            }
        };
        let said = "The disk is 41% full; the largest directories are the build caches. ".repeat(9);
        state
            .db
            .run({
                let said = said.clone();
                move |s| {
                    for n in 0..=ENDED {
                        s.put_run(&row(n, &said), &[], 0)?;
                    }
                    Ok(())
                }
            })
            .await
            .unwrap();
        let going = state
            .runs
            .started_for_test(&state, "dev", spec_for_test(), runs::State::Asking)
            .await;
        let get = |uri: String| {
            let state = state.clone();
            async move {
                let request = axum::http::Request::get(&uri)
                    .header("host", crate::lease::tests::DEV_HOST)
                    .body(Body::empty())
                    .unwrap();
                let answer = crate::http::router(state).oneshot(request).await.unwrap();
                assert_eq!(answer.status(), StatusCode::OK);
                let bytes = http_body_util::BodyExt::collect(answer.into_body())
                    .await
                    .unwrap()
                    .to_bytes();
                (
                    bytes.len(),
                    serde_json::from_slice::<Value>(&bytes).unwrap(),
                )
            }
        };
        let ids = |list: &Value| -> Vec<String> {
            list.as_array()
                .unwrap()
                .iter()
                .map(|r| {
                    r.as_str()
                        .map_or_else(|| r["id"].as_str().unwrap(), |s| s)
                        .to_owned()
                })
                .collect()
        };

        // Every list, at first: the run going and the newest 50 ended, 51 runs.
        let (whole, first) = get("/api/v1/me/waiting".into()).await;
        assert!(whole > 35_000, "{whole} bytes");
        assert_eq!(first["runs"].as_array().unwrap().len(), 1 + ENDED);
        assert_eq!(first["run_ids"], json!(null));
        let version = first["version"].as_str().unwrap().to_owned();
        let order = ids(&first["runs"]);
        assert_eq!(order[0], going.id);

        // One ended run's card changes: that run alone, with every id in order.
        let changed = format!("ru-{:024}", ENDED - 3);
        state
            .db
            .run(move |s| s.put_run(&row(ENDED - 3, "Freed 12 GB."), &[], 0))
            .await
            .unwrap();
        let (size, answer) = get(format!("/api/v1/me/waiting?after={version}&wait_ms=0")).await;
        assert!(size < 4_000, "{size} bytes: {answer}");
        assert_eq!(ids(&answer["runs"]), std::slice::from_ref(&changed));
        assert_eq!(answer["runs"][0]["summary"], "Freed 12 GB.");
        assert_eq!(ids(&answer["run_ids"]), order);
        assert_eq!(
            (&answer["approvals"], &answer["sessions"]),
            (&json!(null), &json!(null))
        );
        assert_eq!(answer["ended_cursor"], first["ended_cursor"]);
        let next = answer["version"].as_str().unwrap().to_owned();
        assert_ne!(next, version);

        // Asked with the new version, nothing changed: the version alone.
        let (_, same) = get(format!("/api/v1/me/waiting?after={next}&wait_ms=0")).await;
        assert_eq!(
            same,
            json!({"version": next, "approvals": null, "sessions": null, "runs": null,
                   "ended_cursor": null, "run_ids": null})
        );

        // A newer ended run pushes the oldest out of the 50: no run to send, one id fewer at the
        // end, one more first, and the older ones' cursor moves on.
        state
            .db
            .run(move |s| s.put_run(&row(ENDED + 1, "Done."), &[], 0))
            .await
            .unwrap();
        let (_, pushed) = get(format!("/api/v1/me/waiting?after={next}&wait_ms=0")).await;
        assert_eq!(ids(&pushed["runs"]), [format!("ru-{:024}", ENDED + 1)]);
        let now_ids = ids(&pushed["run_ids"]);
        assert_eq!(now_ids.len(), 1 + ENDED);
        assert_eq!(now_ids[1], format!("ru-{:024}", ENDED + 1));
        assert_eq!(now_ids[2..], order[1..ENDED]);
        assert_ne!(pushed["ended_cursor"], first["ended_cursor"]);

        // A version this server doesn't make (an older server's 16 hex digits): every run.
        let (_, every) = get("/api/v1/me/waiting?after=0123456789abcdef&wait_ms=0".into()).await;
        assert_eq!(every["runs"].as_array().unwrap().len(), 1 + ENDED);
        assert_eq!(every["run_ids"], json!(null));
        assert!(every["approvals"].is_array() && every["sessions"].is_array());
    }

    /// An Ask is a person's, on a running desktop session of their own,
    /// decided by the policy as `guide.ask` (its state says whether the app offers it); its
    /// picture, if any, is a PNG; one at a time on a session; a picture goes to no other run.
    #[tokio::test]
    async fn an_ask_is_a_person_s_on_their_own_desktop_as_the_policy_allows() {
        use crate::app_api::tests::{
            LOGIN_HOST, SO, call, h, login_state, ok, problem, signed_in, with,
        };
        use crate::hub::Hub;
        use crate::runs::guide_tests::png_of;
        use salsa_control::providers::Settings;
        use salsa_ipc::keys::Precondition;

        const DESK: &str = "s-00000000000000000000000a";
        const SHELL: &str = "s-00000000000000000000000b";
        let (state, _root, _) = login_state().await;
        let (alice, alice_id) = signed_in(&state, "alice", &["ops"]).await;
        let (bob, _) = signed_in(&state, "bob", &["ops"]).await;
        state
            .db
            .run(|s| {
                let settings = Settings {
                    kind: "anthropic".into(),
                    model: "claude-opus-5-5".into(),
                    base_url: "http://127.0.0.1:9".into(),
                    roles: vec!["ops".to_owned()],
                    run_tokens: 1000,
                    ca_certificates: String::new(),
                };
                s.put_provider("claude", &settings, true, &Precondition::Absent, "dev", 1)?
                    .map_err(|e| anyhow::anyhow!("{e:?}"))
            })
            .await
            .unwrap();
        let _desk = Hub::register_live_desktop(&state.sessions, DESK, &alice_id, "ops-vnc", 1_000);
        let _shell =
            Hub::register_live(&state.sessions, SHELL, &alice_id, "dev-ssh", 1_000, vec![]);
        let app = crate::http::router(state.clone());
        let send = |who: &(&'static str, String),
                    method: &'static str,
                    uri: String,
                    body: Option<Value>| {
            let app = app.clone();
            let headers = with(&h(&[("host", LOGIN_HOST), SO]), std::slice::from_ref(who));
            async move { call(&app, method, &uri, &headers, body.map(|b| b.to_string())).await }
        };
        let ask = format!("/api/v1/live-sessions/{DESK}/ask");
        let question =
            |picture: Value| json!({"question": "Where do I change the font?", "picture": picture});

        // Its state: allowed, none going.
        let got = send(&alice, "GET", ask.clone(), None).await;
        assert_eq!(ok(&got), &json!({"allowed": true, "run": null}));
        // Another's session, a terminal, none: 404, whether asked or read.
        for (who, uri) in [
            (&bob, ask.clone()),
            (&alice, format!("/api/v1/live-sessions/{SHELL}/ask")),
            (
                &alice,
                "/api/v1/live-sessions/s-000000000000000000000fff/ask".to_owned(),
            ),
        ] {
            problem(
                &send(who, "GET", uri.clone(), None).await,
                404,
                "not_found",
                &[],
            );
            problem(
                &send(who, "POST", uri, Some(question(Value::Null))).await,
                404,
                "not_found",
                &[],
            );
        }
        // A picture that isn't a PNG, a question too long, a member it doesn't take.
        let bad = json!({"question": "a".repeat(4001), "picture": "R0lGODlh", "x": 1});
        problem(
            &send(&alice, "POST", ask.clone(), Some(bad)).await,
            400,
            "invalid_request",
            &[("body", "/question"), ("body", "/picture"), ("body", "/x")],
        );

        // Forbidden by the policy: no Ask offered, and none asked (audited).
        let hash = crate::policy_tests::set_policy(
            &state,
            "@id(\"no-ask\") forbid (principal, action == Salsa::Action::\"guide.ask\", resource);",
        );
        assert_eq!(hash.len(), 64);
        let got = send(&alice, "GET", ask.clone(), None).await;
        assert_eq!(ok(&got)["allowed"], false);
        let denied = send(
            &alice,
            "POST",
            ask.clone(),
            Some(question(json!(png_of(1366, 768)))),
        )
        .await;
        problem(&denied, 403, "policy_denied", &[]);
        assert!(state.runs.of(&alice_id).is_empty());
        state.audit.written().await;
        let decided: Vec<_> = state
            .db
            .run(|s| s.audit_entries(0))
            .await
            .unwrap()
            .into_iter()
            .filter(|e| e.action == "policy.decided")
            .map(|e| e.detail.to_string())
            .collect();
        assert!(
            decided
                .iter()
                .any(|d| d.contains("guide.ask") && d.contains("denied")),
            "{decided:?}"
        );

        // Allowed again: asked, with its picture; its run is a guide on the session.
        crate::policy_tests::set_policy(&state, "");
        let asked = send(
            &alice,
            "POST",
            ask.clone(),
            Some(question(json!(png_of(1366, 768)))),
        )
        .await;
        assert_eq!(asked.status, StatusCode::CREATED, "{asked:?}");
        let id = asked.json["id"].as_str().unwrap().to_owned();
        let run = state.runs.get(&alice_id, &id).expect("alice's Ask");
        assert!(run.spec.guides(DESK));
        assert_eq!(run.spec.target, "ops-vnc");
        assert_eq!(run.spec.task, "Where do I change the font?");
        let (events, _) = run.events_after(None, std::time::Duration::ZERO).await;
        let started = events.iter().find(|e| e["kind"] == "started").unwrap();
        assert_eq!(started["detail"]["guide"]["session"], DESK);
        assert_eq!(started["detail"]["guide"]["picture"]["width"], 1366);

        // One at a time on a session, while it goes.
        let kept = state.runs.keep_for_test(&alice_id, run.spec.clone());
        let again = send(&alice, "POST", ask.clone(), Some(question(Value::Null))).await;
        problem(&again, 412, "exists", &[]);
        let got = send(&alice, "GET", ask.clone(), None).await;
        assert!(ok(&got)["run"]["id"].is_string(), "{got:?}");
        kept.end_for_test();

        // A picture goes only to an Ask.
        let other = state.runs.keep_for_test(&alice_id, spec_for_test());
        let message = send(
            &alice,
            "POST",
            format!("/api/v1/runs/{}/messages", other.id),
            Some(json!({"text": "Look", "picture": png_of(10, 10)})),
        )
        .await;
        problem(&message, 400, "invalid_request", &[("body", "/picture")]);
    }

    fn spec_for_test() -> Spec {
        Spec {
            task: "Print salsa".into(),
            target: "dev-ssh".into(),
            desktop: false,
            about: String::new(),
            also: Vec::new(),
            provider: "claude".into(),
            kind: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            budget: 1000,
            skill: None,
            guide: None,
        }
    }
}
