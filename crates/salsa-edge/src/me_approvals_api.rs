//! A person's agents' confirmations and live sessions through the API,
//! under `/api/v1/me/`, with the `session` scheme alone, as their other `/me/` operations:
//! `approval_list`, `approval_get`, `approval_decide` and `approval_screen` (the approvals,
//! with their screens), and `agent_session_list` (the live sessions): what the old page's
//! `/api/approvals…` and `/api/agents/sessions` were.
//!
//! - **Whose:** the caller's alone. An approval is the approver's (a user's `u-…` id, or `dev` for
//!   `--dev`'s browser): another's is 404, as one that doesn't exist. One held for an approver
//!   (approver role) is its agent's user's to see, and an approver's to see and decide but theirs:
//!   its user's decision is 403. `may_decide` says which the caller's is. A session is listed when one
//!   of the caller's agents has it open (`agents_api::mine`: their apps, connector tokens and
//!   runs; `--dev`'s `dev`).
//! - **The order:** the API's steps run in `app_api`; then the query, the body, and the state, each
//!   answering its first failure.
//! - **A decision** is the old page's (`Via::Page`): `approval.decided`, audited as the caller, and
//!   recorded in the held call's session. One that isn't pending any more is 412 `stale`, as
//!   `run_decide`'s.

use axum::body::Body;
use axum::http::{HeaderMap, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Duration;

use crate::AppState;
use crate::api::{ApiError, Code};
use crate::app_api::{self, body_error, no_query, percent_decode, query_error, query_params};
use crate::approvals::{Approval, Via};
use crate::me_agents_api::{MAX_BODY, keyed, list_paging};
use crate::runs_api::MAX_WAIT_MS;

/// `Approval`: the old page's item, each of a model's safety checks with every member (`code`
/// null when the model gave none), as a response object of the contract's has them; then who
/// decides it (approver role): `hold`, `confirm` for the user the agent acts for or `approver` for
/// an approver but them, `user`, that user as Salsa names them, and whether the caller `decides`.
pub(crate) fn item(a: &Approval, decides: bool) -> Value {
    let mut item = a.item();
    item["hold"] = if a.for_approver() {
        "approver"
    } else {
        "confirm"
    }
    .into();
    item["user"] = a.user_label.clone().into();
    item["may_decide"] = decides.into();
    if let Some(checks) = item["safety_checks"].as_array_mut() {
        for check in checks {
            if let Some(check) = check.as_object_mut() {
                check.entry("code").or_insert(Value::Null);
            }
        }
    }
    item
}

/// `GET /me/approvals`: the caller's pending approvals, newest first, paged.
pub(crate) async fn list(
    state: &AppState,
    principal: &Principal,
    uri: &Uri,
) -> Result<Response, ApiError> {
    let (limit, after) = list_paging(uri, "approval_list")?;
    let approves = crate::admin_api::approves(state, principal).await?;
    // Newest first, by the order they were made (two in the same millisecond keep theirs).
    let pending = state
        .approvals
        .pending_made(principal.id(), approves)
        .into_iter()
        .map(|(made, a)| (format!("{:020}", u64::MAX - made), a))
        .collect();
    let answer = app_api::page(
        pending,
        after.as_deref(),
        limit,
        |last| app_api::cursor(last, None, None),
        |_, a| item(&a, a.decided_by(principal.id(), approves)),
    );
    Ok(axum::Json(answer).into_response())
}

/// The caller's approval the path names (percent-encoded), whatever its status, and whether
/// they decide it; else 404.
async fn theirs(
    state: &AppState,
    principal: &Principal,
    raw: &str,
) -> Result<(Approval, bool), ApiError> {
    let id = percent_decode(raw).unwrap_or_default();
    let approves = crate::admin_api::approves(state, principal).await?;
    crate::approvals::seen_by(state, principal, approves, &id)
        .map(|a| {
            let decides = a.decided_by(principal.id(), approves);
            (a, decides)
        })
        .ok_or_else(|| {
            ApiError::new(
                Code::NotFound,
                format!(
                    "no confirmation {} of yours",
                    if id.len() <= app_api::MAX_NAME {
                        id.as_str()
                    } else {
                        "of that id"
                    }
                ),
            )
        })
}

/// `GET /me/approvals/{id}`: one of the caller's, whatever its status.
pub(crate) async fn get(
    state: &AppState,
    principal: &Principal,
    raw: &str,
    uri: &Uri,
) -> Result<Response, ApiError> {
    no_query(uri, "approval_get")?;
    let (a, decides) = theirs(state, principal, raw).await?;
    Ok(axum::Json(item(&a, decides)).into_response())
}

/// `GET /me/approvals/{id}/screen`: the image an act was held on (a PNG, or a JPEG when the PNG was
/// over `max_bytes`), byte for byte, while the approval keeps it (pending or confirmed).
pub(crate) async fn screen(
    state: &AppState,
    principal: &Principal,
    raw: &str,
    uri: &Uri,
) -> Result<Response, ApiError> {
    no_query(uri, "approval_screen")?;
    let (approval, _) = theirs(state, principal, raw).await?;
    let Some(png) = approval.png() else {
        return Err(ApiError::new(
            Code::NotFound,
            format!("confirmation {} has no screen to show", approval.id),
        ));
    };
    Ok((
        [
            (
                axum::http::header::CONTENT_TYPE,
                approval
                    .screen
                    .as_ref()
                    .and_then(|s| s.image.as_ref())
                    .map_or("image/png", |i| i.mime_type),
            ),
            (axum::http::header::CACHE_CONTROL, "no-store"),
        ],
        png.0.clone(),
    )
        .into_response())
}

/// `POST /me/approvals/{id}`: `{"decision": "confirm" | "decline"}`; the approval, decided.
pub(crate) async fn decide(
    state: &AppState,
    principal: &Principal,
    raw: &str,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    no_query(uri, "approval_decide")?;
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
    let (held, decides) = theirs(state, principal, raw).await?;
    if !decides {
        return Err(not_yours_to_decide(&held));
    }
    match state.approvals.decide(&held.id, confirm) {
        Ok(decided) => {
            crate::approvals::decided(state, &decided, Via::Page, principal.id(), None);
            Ok(axum::Json(item(&decided, true)).into_response())
        }
        Err(Some(status)) => Err(ApiError::new(
            Code::Stale,
            format!(
                "confirmation {} is {}: only a pending one can be decided",
                held.id,
                status.as_str()
            ),
        )),
        Err(None) => Err(ApiError::new(
            Code::NotFound,
            format!("no confirmation {} of yours", held.id),
        )),
    }
}

/// 403 for the user whose agent's call is held for an approver (approver role): no
/// self-approval.
pub(crate) fn not_yours_to_decide(a: &Approval) -> ApiError {
    ApiError::new(
        Code::Forbidden,
        format!(
            "confirmation {} waits for an approver other than you, whose agent asks: you can't \
             decide it",
            a.id
        ),
    )
}

/// `GET /me/agent-sessions`: the caller's agents' open sessions, newest first, paged, each as the
/// old page's list has it (`AgentSession`).
pub(crate) async fn sessions(
    state: &AppState,
    principal: &Principal,
    uri: &Uri,
) -> Result<Response, ApiError> {
    let (limit, after) = list_paging(uri, "agent_session_list")?;
    let (open, _) = open_sessions(state, principal, None).await?;
    let answer = app_api::page(
        open,
        after.as_deref(),
        limit,
        |last| app_api::cursor(last, None, None),
        |_, item| item,
    );
    Ok(axum::Json(answer).into_response())
}

/// The caller's agents' open sessions on every node, newest first, each keyed for a list's
/// cursor and as the old page's list has it (`AgentSession`); and how many rows that read.
/// One read of their rows, the cards of their agents' sessions
/// (`agent_cards`, by the person), whatever the number of other sessions; only when there are
/// some, their agents, for their names: their apps' grants and connector tokens, and their runs
/// going, `going` when the caller read them already (`Run`s), else read here. A session this node
/// holds is as it is now, another node's as that node last wrote it.
async fn open_sessions(
    state: &AppState,
    principal: &Principal,
    going: Option<&[Value]>,
) -> Result<(Vec<(String, Value)>, usize), ApiError> {
    let person = principal.id().to_owned();
    let cards = state
        .db
        .run(move |s| s.agent_cards(&person))
        .await
        .map_err(ApiError::store_failed)?;
    let mut read = cards.len();
    if cards.is_empty() {
        return Ok((Vec::new(), read));
    }
    let runs = match going {
        Some(going) => going.to_vec(),
        None => {
            let (going, _) = crate::runs_api::page_of(
                state,
                principal.id(),
                salsa_control::runs::Which::Going,
                None,
                crate::app_api::MAX_LIMIT,
            )
            .await?;
            read += going.len();
            going
        }
    };
    let runs = runs
        .iter()
        .filter_map(|r| r["id"].as_str())
        .map(|run| crate::agents_api::run_agent(run, principal.id()))
        .collect();
    let agents = crate::agents_api::mine_with(state, principal, runs).await?;
    let me = state.identity.name.as_str();
    let open: Vec<(i64, String, Value)> = cards
        .into_iter()
        .filter_map(|card| {
            let mine = agents.iter().find(|m| m.id == card.principal)?;
            let item = if card.node == me {
                // Ended here since: no longer open.
                crate::agents_api::session(&*state.agents.by_handle(&card.handle)?, mine)
            } else {
                crate::agents_api::named(serde_json::from_str(&card.card).ok()?, mine)
            };
            Some((card.created, card.handle, item))
        })
        .collect();
    let open = keyed(open, |(at, handle, _)| (*at, handle.clone()))
        .into_iter()
        .map(|(key, (_, _, item))| (key, item))
        .collect();
    Ok((open, read))
}

/// How often at most a `waiting_get` that waits reads what waits again when nothing of the
/// caller's changed on this node: another node's changes show within it. Where the store's
/// commits are seen as they land ([`crate::db::Db::looks`]) it reads at a commit, sooner than
/// this, and at the earliest pending approval's expiry, and makes no read in between.
const WAITING_LOOK: Duration = Duration::from_secs(1);

/// How many of a person's ended runs `waiting_get` gives, the newest: older ones are `run_list`'s,
/// from its `ended_cursor`.
const WAITING_ENDED: usize = crate::app_api::DEFAULT_LIMIT;

/// How many hex digits each list's hash has in a version.
const LIST_HASH: usize = 8;

/// How many bytes of each run's digest a version holds.
const RUN_DIGEST: usize = 6;

/// The longest `after` a `waiting_get` takes: the longest version it makes, three lists' hashes,
/// a dot and the digests of every run it gives (as many going as `run_list` pages, and
/// [`WAITING_ENDED`] ended) in base64url.
const MAX_VERSION: usize =
    3 * LIST_HASH + 1 + (crate::app_api::MAX_LIMIT + WAITING_ENDED) * RUN_DIGEST * 4 / 3;

/// What waits for the caller, read once: their pending approvals and their agents' open sessions
/// (each list as its own operation has it, unpaged), their runs (every one going and the newest
/// [`WAITING_ENDED`] that ended, newest first, read from the store) and the cursor
/// of their older ended runs; with what its version is made of.
struct Read {
    approvals: Value,
    sessions: Value,
    runs: Vec<Value>,
    ended_cursor: Value,
    /// The approvals', the sessions' and the runs' (with the cursor) hashes: [`LIST_HASH`] hex
    /// digits each, of SHA-256 over the list's JSON (the runs': over their digests).
    hashes: [String; 3],
    /// Each run's digest, in the runs' order: the first [`RUN_DIGEST`] bytes of SHA-256 over its
    /// JSON (its id with the rest).
    digests: Vec<[u8; RUN_DIGEST]>,
    /// Its [`version`].
    version: String,
    /// When the earliest of the pending approvals it read expires (Unix ms): the one time its
    /// answer changes with nothing written, since an approval is pending only until then.
    expires_ms: Option<u64>,
}

/// The version of what has `hashes` and `digests`: the
/// three lists' hashes, a dot, and the runs' digests in base64url. Given back as `after`, it says
/// what the page has, so that the answer carries only what changed from it, on any node: a list
/// unchanged null, and of the runs those the page hasn't, as they are now.
fn version(hashes: &[String; 3], digests: &[[u8; RUN_DIGEST]]) -> String {
    use base64::Engine as _;
    format!(
        "{}.{}",
        hashes.concat(),
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digests.concat())
    )
}

impl Read {
    /// The answer to a page that has `had` (none: nothing, or nothing this server can read):
    /// each list it hasn't as it is, null when it has it; and of the runs, when they changed,
    /// those whose digest it hasn't, with `run_ids`, every run's id in order. A page with
    /// nothing has every run, and `run_ids` null.
    fn answer(&self, had: Option<&Had>) -> Value {
        let Some(had) = had else {
            return json!({
                "version": self.version,
                "approvals": self.approvals,
                "sessions": self.sessions,
                "runs": self.runs,
                "ended_cursor": self.ended_cursor,
                "run_ids": null,
            });
        };
        let list = |n: usize, list: &Value| {
            if had.hashes[n] == self.hashes[n] {
                Value::Null
            } else {
                list.clone()
            }
        };
        let (runs, run_ids, ended_cursor) = if had.hashes[2] == self.hashes[2] {
            (Value::Null, Value::Null, Value::Null)
        } else {
            let changed: Vec<&Value> = self
                .runs
                .iter()
                .zip(&self.digests)
                .filter(|(_, d)| !had.digests.contains(*d))
                .map(|(run, _)| run)
                .collect();
            let ids: Vec<&Value> = self.runs.iter().map(|r| &r["id"]).collect();
            (json!(changed), json!(ids), self.ended_cursor.clone())
        };
        json!({
            "version": self.version,
            "approvals": list(0, &self.approvals),
            "sessions": list(1, &self.sessions),
            "runs": runs,
            "ended_cursor": ended_cursor,
            "run_ids": run_ids,
        })
    }
}

/// What a page has, as the version it gave back says: each list's hash and the runs' digests.
struct Had {
    hashes: [String; 3],
    digests: std::collections::HashSet<[u8; RUN_DIGEST]>,
}

/// What `after` says the page has; none when it is no version this server makes (an older
/// server's, say): such a page is answered every list.
fn had(after: &str) -> Option<Had> {
    use base64::Engine as _;
    let (hashes, digests) = after.split_once('.')?;
    if hashes.len() != 3 * LIST_HASH || !hashes.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(digests)
        .ok()?;
    if bytes.len() % RUN_DIGEST != 0 {
        return None;
    }
    let hash = |n: usize| hashes[n * LIST_HASH..(n + 1) * LIST_HASH].to_owned();
    Some(Had {
        hashes: [hash(0), hash(1), hash(2)],
        digests: bytes.as_chunks::<RUN_DIGEST>().0.iter().copied().collect(),
    })
}

/// What waits for the caller now ([`Read`]). Each list from the store, by the caller's rows
/// alone, on every node: told to [`crate::changes::Changes::looked`], with
/// how many rows it read.
async fn waiting_now(state: &AppState, principal: &Principal) -> Result<Read, ApiError> {
    let approves = crate::admin_api::approves(state, principal).await?;
    let pending = state.approvals.pending_made(principal.id(), approves);
    let expires_ms = pending.iter().map(|(_, a)| a.expires_ms).min();
    let approvals: Vec<Value> = pending
        .iter()
        .map(|(_, a)| item(a, a.decided_by(principal.id(), approves)))
        .collect();
    let (runs, going, ended_cursor, runs_read) = waiting_runs(state, principal.id()).await?;
    let (sessions, sessions_read) = open_sessions(state, principal, Some(&going)).await?;
    let sessions: Vec<Value> = sessions.into_iter().map(|(_, item)| item).collect();
    state
        .changes
        .looked(approvals.len() + runs_read + sessions_read);
    let (approvals, sessions) = (Value::from(approvals), Value::from(sessions));
    let ended_cursor = Value::from(ended_cursor);
    let digests: Vec<[u8; RUN_DIGEST]> = runs
        .iter()
        .map(|run| {
            let mut digest = [0; RUN_DIGEST];
            digest.copy_from_slice(&Sha256::digest(run.to_string())[..RUN_DIGEST]);
            digest
        })
        .collect();
    let hash = |hash: Sha256| salsa_ipc::hex(&hash.finalize())[..LIST_HASH].to_owned();
    let hashes = [
        hash(Sha256::new_with_prefix(approvals.to_string())),
        hash(Sha256::new_with_prefix(sessions.to_string())),
        // The runs by their digests, each of its whole JSON: read once.
        hash(Sha256::new_with_prefix(digests.concat()).chain_update(ended_cursor.to_string())),
    ];
    Ok(Read {
        version: version(&hashes, &digests),
        hashes,
        approvals,
        sessions,
        runs,
        ended_cursor,
        digests,
        expires_ms,
    })
}

/// `owner`'s runs as `waiting_get` gives them: every one going and the newest [`WAITING_ENDED`]
/// that ended, newest first; those going alone; the `run_list` cursor (`ended=true`) of the older
/// ended ones, when there are some; and how many runs it read.
async fn waiting_runs(
    state: &AppState,
    owner: &str,
) -> Result<(Vec<Value>, Vec<Value>, Option<String>, usize), ApiError> {
    use salsa_control::runs::Which;
    let (going, _) =
        crate::runs_api::page_of(state, owner, Which::Going, None, crate::app_api::MAX_LIMIT)
            .await?;
    let (ended, next) =
        crate::runs_api::page_of(state, owner, Which::Ended, None, WAITING_ENDED).await?;
    let read = going.len() + ended.len();
    // Newest first, both lists' runs together: by when each was created, as the store's order
    // is (a run that ended since the first read is in both, once).
    let mut runs: Vec<Value> = going.clone();
    for run in ended {
        if !runs.iter().any(|r| r["id"] == run["id"]) {
            runs.push(run);
        }
    }
    runs.sort_by(|a, b| {
        let at = |r: &Value| {
            r["created_at"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_default()
        };
        at(b).cmp(&at(a))
    });
    Ok((
        runs,
        going,
        next.map(|key| crate::runs_api::cursor(&key, Some(true))),
        read,
    ))
}

/// `GET /me/waiting?after=VERSION&wait_ms=N`: `Waiting`, what waits for the caller in one read:
/// the app's one poller asked three operations every
/// 2 s, about 7 kbit/s each way from an open page. Without `after` it answers at once with every
/// list. With a version that isn't the current one, it answers at once what changed from it
/// ([`Read::answer`]): on a slow link, every run at each change of one took the link from the
/// person's desktop. With the current one it waits up to `wait_ms` for a
/// change and answers what changed when one comes; else, at the end of the wait (or the server's
/// shutdown), the version alone, the lists null. While it waits it reads the lists again when
/// something of the caller's changes on this node, and else once every [`WAITING_LOOK`], for
/// another node's changes: never at its end, as the next poll reads at once.
pub(crate) async fn waiting(
    state: &AppState,
    principal: &Principal,
    uri: &Uri,
) -> Result<Response, ApiError> {
    let mut errors = Vec::new();
    let params = query_params(uri, "waiting_get", &["after", "wait_ms"], &mut errors);
    let mut after = None;
    let mut wait_ms = 0;
    for (name, value) in params {
        match name {
            "after" if !value.is_empty() && value.len() <= MAX_VERSION => after = Some(value),
            "after" => errors.push(query_error("after", "must be a version waiting_get gave")),
            _ => match value.parse::<u64>() {
                Ok(n) if n <= MAX_WAIT_MS => wait_ms = n,
                _ => errors.push(query_error(
                    "wait_ms",
                    format!("must be 0 to {MAX_WAIT_MS}"),
                )),
            },
        }
    }
    if !errors.is_empty() {
        return Err(ApiError::fields(errors));
    }
    let had = after.as_deref().and_then(had);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
    let mut changes = state.changes.follow(principal.id());
    // What another node changed comes by a commit: where commits are seen as they land the next
    // read is at one, and every ten [`WAITING_LOOK`]s besides; anywhere else, every
    // [`WAITING_LOOK`], as it always was ([`crate::db::Db::looks`]).
    let mut looks = state.db.looks(WAITING_LOOK);
    looks.next().await;
    loop {
        // A change from here on wakes the wait after this read.
        changes.borrow_and_update();
        let now_read = waiting_now(state, principal).await?;
        let answer = || Ok(axum::Json(now_read.answer(had.as_ref())).into_response());
        if after.as_deref() != Some(now_read.version.as_str()) {
            return answer();
        }
        // Nothing changed: the answer, if it comes now, is the version alone.
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return answer();
        }
        // The clock alone changes the answer once: when the earliest pending approval expires,
        // which no commit tells of. The read after that instant no longer has it.
        let expiry = now_read
            .expires_ms
            .map(|at| now + Duration::from_millis(at.saturating_sub(state.approvals.now()) + 1));
        tokio::select! {
            () = tokio::time::sleep_until(deadline) => return answer(),
            () = looks.next() => {}
            () = tokio::time::sleep_until(expiry.unwrap_or(deadline)), if expiry.is_some() => {}
            changed = changes.changed() => {
                if changed.is_err() {
                    return answer();
                }
            }
            () = state.finishing.cancelled() => return answer(),
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::http::Method;

    use crate::me_agents_api::MeOp;

    #[test]
    fn the_operations_are_found_by_method_and_path() {
        let find = |m: Method, p: &str| MeOp::find(&m, p);
        assert_eq!(find(Method::GET, "approvals"), Some(MeOp::ApprovalList));
        assert_eq!(
            find(Method::GET, "approvals/ap-1"),
            Some(MeOp::ApprovalGet("ap-1".into()))
        );
        assert_eq!(
            find(Method::POST, "approvals/ap-1"),
            Some(MeOp::ApprovalDecide("ap-1".into()))
        );
        assert_eq!(
            find(Method::GET, "approvals/ap-1/screen"),
            Some(MeOp::ApprovalScreen("ap-1".into()))
        );
        assert_eq!(find(Method::GET, "agent-sessions"), Some(MeOp::SessionList));
        assert_eq!(find(Method::GET, "waiting"), Some(MeOp::Waiting));
        assert_eq!(find(Method::POST, "waiting"), None);
        assert_eq!(find(Method::POST, "approvals"), None);
        assert_eq!(find(Method::POST, "approvals/ap-1/screen"), None);
        assert_eq!(find(Method::DELETE, "approvals/ap-1"), None);
        assert_eq!(find(Method::GET, "approvals//screen"), None);
        assert_eq!(find(Method::GET, "approvals/a/b"), None);
        assert_eq!(find(Method::POST, "agent-sessions"), None);
    }
}
