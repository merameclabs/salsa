//! The audit log (Live sessions and the audit log): `audit_list` and `audit_export` under `/api/v1/audit`, read by an
//! admin and by a user holding `[recording] auditor_role` ([`crate::live_api::must_read_all`]).
//!
//! - **The filters** (both operations): `action` (one, or a family by its name, alone,
//!   with a dot or with `.*`: `session`, `session.`, `session.*`), `actor` (a principal's id, or a user's email, which finds that user's entries
//!   and their hosted clients' and connector tokens'), `subject`, and `since` and `until` (RFC
//!   3339: at or after `since`, before `until`).
//! - **The list** is newest first, paged by `limit` and `cursor` (the conventions'), and each item
//!   is the entry with `who`, its actor's name now, and `names`, who its detail's `owner` is now.
//! - **The export** is every entry the filters find as JSON Lines (`application/jsonl`), oldest
//!   first, each line the entry as stored but `prev`, up to the head when the export began. It is
//!   audited as `audit.exported` with how many entries and the filters.

use axum::body::Body;
use axum::http::Uri;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::audit::{AuditFilter, Entry, Event};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::AppState;
use crate::api::{ApiError, FieldError};
use crate::app_api::{self, query_error, query_params};
use crate::recordings_api::parse_instant;

/// The export's media type.
pub(crate) const JSONL: &str = "application/jsonl";
/// The entries an export reads from the store at a time.
const EXPORT_PAGE: u64 = 1000;

/// How long the fill of the audit log's keys waits between batches, so that the store's other
/// writers have their turn, and after a store that failed.
const FILL_PAUSE: std::time::Duration = std::time::Duration::from_millis(20);
const FILL_RETRY: std::time::Duration = std::time::Duration::from_secs(5);

/// Gives the audit log's entries that have no keys their keys, a batch at a time, until the keys
/// hold the whole log or `stop`: a log from before them, or one an older build
/// appended to. The filters read the log's text until then. Every node does it at its start; their
/// batches take turns in the store, each carrying on where the last stopped.
pub(crate) async fn fill_keys(db: crate::db::Db, stop: tokio_util::sync::CancellationToken) {
    let started = std::time::Instant::now();
    let mut entries = 0u64;
    loop {
        let filled = tokio::select! {
            _ = stop.cancelled() => return,
            filled = db.run(|s| s.audit_keys_fill(salsa_control::audit::FILL_BATCH)) => filled,
        };
        match filled {
            Ok(f) => {
                if entries == 0 && f.entries > 0 {
                    tracing::info!(
                        from = f.through + 1 - f.entries,
                        head = f.head,
                        "making the audit log ready for its filters"
                    );
                }
                entries += f.entries;
                if f.done() {
                    if entries > 0 {
                        tracing::info!(
                            entries,
                            head = f.head,
                            ms = started.elapsed().as_millis() as u64,
                            "the audit log is ready for its filters"
                        );
                    }
                    return;
                }
                tokio::time::sleep(FILL_PAUSE).await;
            }
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "filling the audit log's keys failed");
                tokio::time::sleep(FILL_RETRY).await;
            }
        }
    }
}

/// One of the two, by the path after `/api/v1/audit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AuditOp {
    List,
    Export,
}

impl AuditOp {
    pub(crate) fn find(method: &axum::http::Method, rest: &str) -> Option<Self> {
        if method != axum::http::Method::GET {
            return None;
        }
        match rest {
            "" => Some(Self::List),
            "/export" => Some(Self::Export),
            _ => None,
        }
    }

    pub(crate) fn id(&self) -> &'static str {
        match self {
            Self::List => "audit_list",
            Self::Export => "audit_export",
        }
    }
}

/// One of the two, for its caller, after `app_api`'s steps.
pub(crate) async fn serve(
    state: &AppState,
    op: &AuditOp,
    principal: Principal,
    uri: &Uri,
) -> Result<Response, ApiError> {
    crate::live_api::must_read_all(state, &principal).await?;
    match op {
        AuditOp::List => list(state, uri).await,
        AuditOp::Export => export(state, &principal, uri).await,
    }
}

/// The filters as given, for the cursor and the export's entry.
#[derive(Debug, Default)]
struct Given {
    action: Option<String>,
    actor: Option<String>,
    subject: Option<String>,
    since: Option<String>,
    until: Option<String>,
}

impl Given {
    fn digest_input(&self) -> Value {
        json!([
            self.action,
            self.actor,
            self.subject,
            self.since,
            self.until
        ])
    }
}

/// The query's filters, checked, with `limit` and `cursor` for the list: the filters as given,
/// the store's filter (its actors still to be found), and the page.
fn query(
    uri: &Uri,
    op: &str,
    paged: bool,
) -> Result<(Given, AuditFilter, usize, Option<u64>), ApiError> {
    let mut errors = Vec::new();
    let mut allowed = vec!["action", "actor", "subject", "since", "until"];
    if paged {
        allowed.extend(["limit", "cursor"]);
    }
    let params = query_params(uri, op, &allowed, &mut errors);
    let get = |name: &str| {
        params
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    };
    let mut given = Given::default();
    for (name, slot) in [
        ("action", &mut given.action),
        ("actor", &mut given.actor),
        ("subject", &mut given.subject),
    ] {
        if let Some(text) = get(name) {
            if text.is_empty() || text.len() > app_api::MAX_NAME {
                errors.push(query_error(name, "must be 1–128 bytes"));
            } else {
                *slot = Some(text.to_owned());
            }
        }
    }
    let instant = |name: &str, errors: &mut Vec<FieldError>| -> Option<i128> {
        let text = get(name)?;
        let at = parse_instant(text);
        if at.is_none() {
            errors.push(query_error(
                name,
                "must be an RFC 3339 date-time (2026-11-23T00:00:00Z)",
            ));
        }
        at
    };
    let since = instant("since", &mut errors);
    let until = instant("until", &mut errors);
    if let (Some(s), Some(u)) = (since, until)
        && u <= s
    {
        errors.push(query_error("until", "must be after since"));
    }
    given.since = since.and(get("since").map(str::to_owned));
    given.until = until.and(get("until").map(str::to_owned));
    let (limit, after) = if paged {
        app_api::paging_for(
            get,
            &given.digest_input(),
            "belongs to another query: use it with the same filters it came with",
            &mut errors,
        )
    } else {
        (0, None)
    };
    let after = match after {
        Some(key) => match key.parse::<u64>() {
            Ok(seq) => Some(seq),
            Err(_) => {
                errors.push(query_error("cursor", "isn't a cursor this server gave"));
                None
            }
        },
        None => None,
    };
    if !errors.is_empty() {
        return Err(ApiError::fields(errors));
    }
    // Entries are in whole seconds: at or after `since` is at or after its second, rounded up;
    // before `until` is before its second, rounded up.
    let seconds = |ns: i128| -> i64 {
        let s = ns.div_euclid(1_000_000_000) + i128::from(ns.rem_euclid(1_000_000_000) != 0);
        s.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
    };
    let filter = AuditFilter {
        action: given.action.clone(),
        actors: Vec::new(),
        subject: given.subject.clone(),
        formerly: Vec::new(),
        since: since.map(seconds),
        until: until.map(seconds),
        max_seq: None,
    };
    Ok((given, filter, limit, after))
}

/// The actors `actor` names: itself, and the users whose email it is.
async fn actors(state: &AppState, actor: &str) -> Result<Vec<String>, ApiError> {
    let mut actors = vec![actor.to_owned()];
    if actor.contains('@') {
        let email = actor.to_owned();
        let ids = state
            .db
            .run(move |s| s.users_with_email(&email))
            .await
            .map_err(ApiError::store_failed)?;
        actors.extend(ids);
    }
    Ok(actors)
}

/// The principal an entry's detail names: its `owner` (a session's in `session.ended`,
/// `session.watched` and `session.watched_unlisted`, a skill's, a sandbox target's), which is a principal's id.
fn owner(e: &Entry) -> Option<&str> {
    e.detail.get("owner").and_then(Value::as_str)
}

/// `AuditEntry`: the entry, who its actor is now, and in `names` who its detail's owner is now,
/// when that is someone known (an id that names no one has no member).
fn item(e: &Entry, names: &std::collections::HashMap<String, String>) -> Value {
    let mut v = e.to_value();
    v["who"] = json!(names.get(&e.actor).unwrap_or(&e.actor));
    let mut named = serde_json::Map::new();
    if let Some(id) = owner(e)
        && let Some(name) = names.get(id)
        && name != id
    {
        named.insert(id.to_owned(), json!(name));
    }
    v["names"] = Value::Object(named);
    v
}

/// `GET /audit`: the entries the filters find, newest first, paged.
async fn list(state: &AppState, uri: &Uri) -> Result<Response, ApiError> {
    let (given, mut filter, limit, after) = query(uri, "audit_list", true)?;
    if let Some(actor) = &given.actor {
        filter.actors = actors(state, actor).await?;
    }
    let mut entries = state
        .db
        .run(move |s| s.audit_find(&filter, after, false, limit as u64 + 1))
        .await
        .map_err(ApiError::store_failed)?;
    let more = entries.len() > limit;
    entries.truncate(limit);
    let mut principals: Vec<String> = entries
        .iter()
        .flat_map(|e| std::iter::once(e.actor.as_str()).chain(owner(e)))
        .map(str::to_owned)
        .collect();
    principals.sort();
    principals.dedup();
    let names = crate::recording::names(state, principals).await?;
    let next_cursor = match (more, entries.last()) {
        (true, Some(last)) => Value::String(app_api::cursor_for(
            &last.seq.to_string(),
            &given.digest_input(),
        )),
        _ => Value::Null,
    };
    let items: Vec<Value> = entries.iter().map(|e| item(e, &names)).collect();
    Ok(axum::Json(json!({"items": items, "next_cursor": next_cursor})).into_response())
}

/// `GET /audit/export`: every entry the filters find, oldest first, as JSON Lines.
async fn export(state: &AppState, principal: &Principal, uri: &Uri) -> Result<Response, ApiError> {
    let (given, mut filter, _, _) = query(uri, "audit_export", false)?;
    if let Some(actor) = &given.actor {
        filter.actors = actors(state, actor).await?;
    }
    // What the export holds is fixed when it begins: the entries up to the head now.
    let counted = filter.clone();
    let (filter, entries) = state
        .db
        .run(move |s| {
            let mut filter = counted;
            filter.max_seq = Some(s.audit_head()?.0);
            let n = s.audit_count(&filter)?;
            Ok((filter, n))
        })
        .await
        .map_err(ApiError::store_failed)?;
    tracing::info!(principal = principal.id(), entries, "audit log exported");
    state.audit.append(
        principal.id(),
        "audit",
        Event::AuditExported {
            entries,
            action: given.action,
            actor: given.actor,
            subject: given.subject,
            since: given.since,
            until: given.until,
        },
    );
    let (tx, rx) = mpsc::channel::<Result<Vec<u8>, std::io::Error>>(4);
    let db = state.db.clone();
    tokio::spawn(async move {
        let mut from = None;
        loop {
            let f = filter.clone();
            let page = db
                .run(move |s| s.audit_find(&f, from, true, EXPORT_PAGE))
                .await;
            let page = match page {
                Ok(page) => page,
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), "audit export failed");
                    let _ = tx
                        .send(Err(std::io::Error::other("the store failed")))
                        .await;
                    return;
                }
            };
            let Some(last) = page.last() else {
                return;
            };
            from = Some(last.seq);
            let mut chunk = Vec::new();
            for e in &page {
                chunk.extend_from_slice(e.to_value().to_string().as_bytes());
                chunk.push(b'\n');
            }
            if tx.send(Ok(chunk)).await.is_err() {
                return;
            }
        }
    });
    let body = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|piece| (piece, rx))
    });
    Ok((
        [
            (CONTENT_TYPE, JSONL),
            (CONTENT_DISPOSITION, "attachment; filename=\"audit.jsonl\""),
        ],
        Body::from_stream(body),
    )
        .into_response())
}
