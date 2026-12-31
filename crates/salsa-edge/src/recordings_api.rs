//! The recordings under the API's conventions:
//! `recording_list`, `recording_get`, `recording_cast`, `recording_records`, `recording_lines`,
//! `recording_video`, `recording_checkpoint`, `recording_trajectory` and `recording_image` under
//! `/api/v1/recordings`, after the API's steps.
//!
//! - **The order**: the query (400 naming each parameter), then access by
//!   [`crate::recording::access`] (one rule, `plays`: 403 for anything a caller may not read, 404
//!   only to one who reads every recording), then, for the content of a recording that isn't the
//!   caller's own, the step-up (403 `step_up_required`: a person's recent passkey,
//!   [`crate::step_up`]), then the kind, then what the content needs. Each step answers the first
//!   failure.
//! - **The store is the index**: the list asks the
//!   store for its page and one row ([`salsa_control::recordings`]), filtered, searched and
//!   ordered in SQL, and opens no recording: whether a recording of this node's has lost its file
//!   (`missing`) is a look at the spool's directory, not a read. Every node lists every node's.
//! - **Verification**: `recording_get` verifies the whole recording and checks it
//!   against every anchor that holds it, and answers the result; it sends no content. Cast,
//!   records and lines verify before a byte is sent (`recording.rs`, `records.rs`).
//! - **Every playback is audited**: each 200 of cast, records and lines appends one
//!   `recording.played` with its format, and a video, a checkpoint and a trajectory by their own
//!   rules (`video.rs`, `records.rs`, `trajectory.rs`); the list, a recording's verification and
//!   a refusal aren't.

use axum::http::{Method, Uri};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_control::recordings::{RecordingQuery, RecordingRow};
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, Code, FieldError};
use crate::app_api::{self, no_query, query_error, query_params};
use crate::recording::{self, Access, MAX_FIRST, MAX_HISTORY_LINES};

/// One of the operations, found by its method and the path after `/api/v1/recordings`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RecordingOp {
    List,
    /// The path's `{id}` segment, as sent.
    Get(String),
    Cast(String),
    Records(String),
    Lines(String),
    /// A desktop recording's video.
    Video(String),
    /// A desktop recording's display checkpoint at a time.
    Checkpoint(String),
    /// A recording's trajectory: its agent's calls and approvals.
    Trajectory(String),
    /// An image its trajectory names, by its SHA-256.
    Image(String),
}

impl RecordingOp {
    /// The operation `method` and `rest` (the path after `/api/v1/recordings`) name: every one is
    /// a `GET`.
    pub(crate) fn find(method: &Method, rest: &str) -> Option<Self> {
        if method != Method::GET {
            return None;
        }
        if rest.is_empty() {
            return Some(Self::List);
        }
        let rest = rest.strip_prefix('/')?;
        let (id, tail) = rest.split_once('/').unwrap_or((rest, ""));
        let id = id.to_owned();
        match tail {
            "" if !rest.ends_with('/') => Some(Self::Get(id)),
            "cast" => Some(Self::Cast(id)),
            "records" => Some(Self::Records(id)),
            "lines" => Some(Self::Lines(id)),
            "video" => Some(Self::Video(id)),
            "checkpoint" => Some(Self::Checkpoint(id)),
            "trajectory" => Some(Self::Trajectory(id)),
            "image" => Some(Self::Image(id)),
            _ => None,
        }
    }

    pub(crate) fn id(&self) -> &'static str {
        match self {
            Self::List => "recording_list",
            Self::Get(_) => "recording_get",
            Self::Cast(_) => "recording_cast",
            Self::Records(_) => "recording_records",
            Self::Lines(_) => "recording_lines",
            Self::Video(_) => "recording_video",
            Self::Checkpoint(_) => "recording_checkpoint",
            Self::Trajectory(_) => "recording_trajectory",
            Self::Image(_) => "recording_image",
        }
    }
}

/// The caller's access to recording `id` for an operation that sends its content: [`Access`],
/// then, for a recording that isn't the caller's own, the step-up
/// ([`crate::step_up::check_seen`]: a person's recent passkey).
async fn playing(
    state: &AppState,
    principal: &Principal,
    headers: &axum::http::HeaderMap,
    id: &str,
) -> Result<Access, ApiError> {
    let access = recording::access(state, principal, id).await?;
    if !access.own(principal) {
        let seen = crate::step_up::Seen::Recording(id);
        crate::step_up::check_seen(state, seen, principal, headers).await?;
    }
    Ok(access)
}

/// [`playing`] for `recording_lines`, which a watcher's skipped lines dialog reads mid-watch:
/// a running session shared with the caller ([`crate::live_api::shared_watch`]), whose join
/// never steps up, sends its lines without one too. So does a running tty job's watch session
/// to whoever watches the job ([`crate::watch::watcher_of`]), whoever opened it: to the agent's
/// owner unasked, and to an admin by the step-up their watch's join passed (`HANDLE/JOB`'s).
/// Its other operations play it, and ask.
async fn reading_lines(
    state: &AppState,
    principal: &Principal,
    headers: &axum::http::HeaderMap,
    id: &str,
) -> Result<Access, ApiError> {
    if crate::live_api::shared_watch(state, principal, id)
        .await
        .is_some()
    {
        return recording::access(state, principal, id).await;
    }
    if let Some((name, admin)) = crate::watch::watcher_of(state, principal, id).await {
        let access = recording::admitted_access(state, principal, id).await?;
        if admin && !access.own(principal) {
            let seen = crate::step_up::Seen::Session(&name);
            crate::step_up::check_seen(state, seen, principal, headers).await?;
        }
        return Ok(access);
    }
    playing(state, principal, headers, id).await
}

/// One of the operations, for its caller, after the API's steps.
pub(crate) async fn serve(
    state: &AppState,
    op: &RecordingOp,
    principal: Principal,
    uri: &Uri,
    headers: &axum::http::HeaderMap,
) -> Result<Response, ApiError> {
    match op {
        RecordingOp::List => list(state, &principal, uri).await,
        RecordingOp::Get(id) => {
            no_query(uri, op.id())?;
            let access = recording::access(state, &principal, id).await?;
            get(state, id, &access).await
        }
        RecordingOp::Cast(id) => {
            no_query(uri, op.id())?;
            let access = playing(state, &principal, headers, id).await?;
            if access.is(salsa_rec::DESKTOP_KIND) {
                return Err(ApiError::fields(vec![FieldError {
                    place: "path",
                    name: "id".into(),
                    detail: "a desktop recording has no asciicast: read its records".into(),
                }]));
            }
            let cast = recording::read_cast(state, &principal, id, &access).await?;
            Ok(recording::cast_response(id, cast))
        }
        RecordingOp::Records(id) => {
            let from_ms = records_query(uri)?;
            let access = playing(state, &principal, headers, id).await?;
            crate::records::stream(state, &principal, id, access, from_ms).await
        }
        RecordingOp::Lines(id) => {
            let (first, count) = lines_query(uri)?;
            let access = reading_lines(state, &principal, headers, id).await?;
            let lines = recording::read_lines(state, &principal, id, &access, first, count).await?;
            Ok(axum::Json(lines).into_response())
        }
        RecordingOp::Video(id) => {
            let playback = video_query(uri)?;
            let access = playing(state, &principal, headers, id).await?;
            crate::video::serve(state, &principal, id, access, playback.as_deref(), headers).await
        }
        RecordingOp::Checkpoint(id) => {
            let at_ms = checkpoint_query(uri)?;
            let access = playing(state, &principal, headers, id).await?;
            crate::records::checkpoint(state, &principal, id, access, at_ms).await
        }
        RecordingOp::Trajectory(id) => {
            no_query(uri, op.id())?;
            let access = playing(state, &principal, headers, id).await?;
            crate::trajectory::serve(state, &principal, id, access).await
        }
        RecordingOp::Image(id) => {
            let sha = image_query(uri)?;
            let access = playing(state, &principal, headers, id).await?;
            crate::trajectory::image(state, &principal, id, access, sha).await
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The content's queries

/// A non-negative integer of at most `max`, in decimal digits alone.
fn integer(text: &str, max: u64) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|n| *n <= max)
}

/// `recording_records`' query: `from_ms`, optional, 0 to 2^53 − 1.
fn records_query(uri: &Uri) -> Result<Option<u64>, ApiError> {
    let mut errors = Vec::new();
    let params = query_params(uri, "recording_records", &["from_ms"], &mut errors);
    let mut from_ms = None;
    if let Some((_, text)) = params.iter().find(|(n, _)| *n == "from_ms") {
        match integer(text, MAX_FIRST) {
            Some(ms) => from_ms = Some(ms),
            None => errors.push(query_error(
                "from_ms",
                format!("must be an integer from 0 to {MAX_FIRST}"),
            )),
        }
    }
    if errors.is_empty() {
        Ok(from_ms)
    } else {
        Err(ApiError::fields(errors))
    }
}

/// `recording_checkpoint`'s query: `at_ms`, required, 0 to 2^53 − 1.
fn checkpoint_query(uri: &Uri) -> Result<u64, ApiError> {
    let mut errors = Vec::new();
    let params = query_params(uri, "recording_checkpoint", &["at_ms"], &mut errors);
    let mut at_ms = None;
    match params.iter().find(|(n, _)| *n == "at_ms") {
        Some((_, text)) => match integer(text, MAX_FIRST) {
            Some(ms) => at_ms = Some(ms),
            None => errors.push(query_error(
                "at_ms",
                format!("must be an integer from 0 to {MAX_FIRST}"),
            )),
        },
        None => errors.push(query_error("at_ms", "is required")),
    }
    match at_ms {
        Some(ms) if errors.is_empty() => Ok(ms),
        _ => Err(ApiError::fields(errors)),
    }
}

/// `recording_image`'s query: `sha256`, required, 64 lowercase hex digits.
fn image_query(uri: &Uri) -> Result<[u8; 32], ApiError> {
    let mut errors = Vec::new();
    let params = query_params(uri, "recording_image", &["sha256"], &mut errors);
    let mut sha = None;
    match params.iter().find(|(n, _)| *n == "sha256") {
        Some((_, text)) => match crate::api::parse_sha256(text) {
            Some(s) => sha = Some(s),
            None => errors.push(query_error("sha256", "must be 64 lowercase hex digits")),
        },
        None => errors.push(query_error("sha256", "is required")),
    }
    match sha {
        Some(s) if errors.is_empty() => Ok(s),
        _ => Err(ApiError::fields(errors)),
    }
}

/// `recording_video`'s query: `playback`, optional, 1 to 64 ASCII letters, digits, `-` and `_`.
fn video_query(uri: &Uri) -> Result<Option<String>, ApiError> {
    let mut errors = Vec::new();
    let params = query_params(uri, "recording_video", &["playback"], &mut errors);
    let playback = params
        .into_iter()
        .find(|(n, _)| *n == "playback")
        .map(|(_, v)| v);
    if let Some(p) = &playback
        && !crate::video::playback_name(p)
    {
        errors.push(query_error(
            "playback",
            "must be 1 to 64 ASCII letters, digits, `-` and `_`",
        ));
    }
    if errors.is_empty() {
        Ok(playback)
    } else {
        Err(ApiError::fields(errors))
    }
}

/// `recording_lines`' query: `first` (0 to 2^53 − 1) and `count` (1 to 1,000), both required.
fn lines_query(uri: &Uri) -> Result<(u64, u32), ApiError> {
    let mut errors = Vec::new();
    let params = query_params(uri, "recording_lines", &["first", "count"], &mut errors);
    let get = |name: &str| {
        params
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    };
    let first = get("first").and_then(|t| integer(t, MAX_FIRST));
    if first.is_none() {
        errors.push(query_error(
            "first",
            format!("is required: an integer from 0 to {MAX_FIRST}"),
        ));
    }
    let count = get("count")
        .and_then(|t| integer(t, MAX_HISTORY_LINES))
        .filter(|c| *c >= 1);
    if count.is_none() {
        errors.push(query_error(
            "count",
            format!("is required: an integer from 1 to {MAX_HISTORY_LINES}"),
        ));
    }
    match (first, count, errors.is_empty()) {
        (Some(first), Some(count), true) => Ok((first, count as u32)),
        _ => Err(ApiError::fields(errors)),
    }
}

// ---------------------------------------------------------------------------------------------
// A recording

/// `Recording`: a list's item (`verification` null) or `recording_get`'s answer.
fn item(
    state: &AppState,
    id: &str,
    s: &salsa_rec::Summary,
    who: String,
    verification: Value,
) -> Value {
    let mut item = recording::listed(state, id, s, who);
    item["verification"] = verification;
    item
}

/// `GET /recordings/{id}`: the recording with its verification, whatever it finds.
async fn get(state: &AppState, id: &str, access: &Access) -> Result<Response, ApiError> {
    let Some(header) = &access.header else {
        tracing::warn!(recording = %id, "recording unreadable: its header");
        return Err(ApiError::new(
            Code::Internal,
            "the recording's header can't be read",
        ));
    };
    let key = recording::open_key(state, id, header).await?;
    let (path, rid, anchors) = (access.path.clone(), id.to_owned(), state.anchors.clone());
    let read = tokio::task::spawn_blocking(move || {
        use std::io::Seek;
        // Streamed, as `records.rs` reads: a desktop recording is never held whole.
        let mut file = recording::open_recording(&path)?;
        let summary = salsa_rec::scan(&mut file, &rid)?.map_err(std::io::Error::other)?;
        file.rewind()?;
        let reader = std::io::BufReader::with_capacity(256 * 1024, file);
        let verified =
            match salsa_rec::verify_reader(reader, &rid, recording::data_key(key), |_| {}) {
                Ok(v) => v,
                Err(salsa_rec::ReadError::Invalid(reason)) => return Ok((summary, Err(reason))),
                Err(e) => return Err(std::io::Error::other(e.to_string())),
            };
        let anchored = anchors.check_every(&rid, &verified.segment_hashes)?;
        Ok((summary, anchored.map(|a| (verified.segments, a))))
    })
    .await
    .map_err(|e| ApiError::new(Code::Internal, e.to_string()))?;
    let (summary, checked) = match read {
        Ok(read) => read,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(access.missing()),
        Err(e) => {
            tracing::warn!(recording = %id, reason = %e, "recording unreadable");
            return Err(ApiError::new(Code::Internal, "the recording can't be read"));
        }
    };
    let verification = match checked {
        Ok((segments, a)) => json!({
            "ok": true, "error": null, "segments": segments,
            "anchored_segments": a.anchored_segments, "anchor": a.anchor,
        }),
        Err(reason) => {
            tracing::warn!(recording = %id, %reason, "recording invalid");
            json!({"ok": false, "error": reason, "segments": null,
                   "anchored_segments": null, "anchor": null})
        }
    };
    let names = recording::names(state, vec![summary.header.principal.clone()]).await?;
    let who = recording::who_is(
        &names,
        &summary.header.principal,
        summary.header.user.as_deref(),
    );
    Ok(axum::Json(item(state, id, &summary, who, verification)).into_response())
}

// ---------------------------------------------------------------------------------------------
// The list

/// `recording_list`'s filters, as given.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Filter {
    pub(crate) q: Option<String>,
    pub(crate) principal: Option<String>,
    pub(crate) target: Option<String>,
    pub(crate) kind: Option<String>,
    pub(crate) since: Option<String>,
    pub(crate) until: Option<String>,
}

/// The list's query, checked.
#[derive(Debug)]
struct ListQuery {
    filter: Filter,
    /// `since` and `until` in nanoseconds since the epoch.
    since: Option<i128>,
    until: Option<i128>,
    limit: usize,
    /// The cursor's key: items come after it, in the list's order.
    after: Option<String>,
}

const KINDS: [&str; 3] = ["terminal", "agent", "desktop"];

impl Filter {
    /// What a cursor is made for: every filter as given.
    fn digest_input(&self) -> Value {
        json!([
            self.q,
            self.principal,
            self.target,
            self.kind,
            self.since,
            self.until
        ])
    }
}

fn list_query(uri: &Uri) -> Result<ListQuery, ApiError> {
    let mut errors = Vec::new();
    let params = query_params(
        uri,
        "recording_list",
        &[
            "q",
            "principal",
            "target",
            "kind",
            "since",
            "until",
            "limit",
            "cursor",
        ],
        &mut errors,
    );
    let get = |name: &str| {
        params
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    };
    let mut filter = Filter::default();
    for (name, slot) in [
        ("q", &mut filter.q),
        ("principal", &mut filter.principal),
        ("target", &mut filter.target),
    ] {
        if let Some(text) = get(name) {
            if text.is_empty() || text.len() > app_api::MAX_NAME {
                errors.push(query_error(name, "must be 1–128 bytes"));
            } else {
                *slot = Some(text.to_owned());
            }
        }
    }
    if let Some(kind) = get("kind") {
        if KINDS.contains(&kind) {
            filter.kind = Some(kind.to_owned());
        } else {
            errors.push(query_error("kind", "must be terminal, agent or desktop"));
        }
    }
    let instant = |name: &str, errors: &mut Vec<FieldError>| -> Option<i128> {
        let text = get(name)?;
        match parse_instant(text) {
            Some(at) => Some(at),
            None => {
                errors.push(query_error(
                    name,
                    "must be an RFC 3339 date-time (2026-11-23T00:00:00Z)",
                ));
                None
            }
        }
    };
    let since = instant("since", &mut errors);
    let until = instant("until", &mut errors);
    if since.is_some() {
        filter.since = get("since").map(str::to_owned);
    }
    if until.is_some() {
        filter.until = get("until").map(str::to_owned);
    }
    if let (Some(s), Some(u)) = (since, until)
        && u <= s
    {
        errors.push(query_error("until", "must be after since"));
    }
    let (limit, after) = app_api::paging_for(
        get,
        &filter.digest_input(),
        "belongs to another query: use it with the same filters it came with",
        &mut errors,
    );
    if !errors.is_empty() {
        return Err(ApiError::fields(errors));
    }
    Ok(ListQuery {
        filter,
        since,
        until,
        limit,
        after,
    })
}

/// The Unix time in nanoseconds of an RFC 3339 date-time: `YYYY-MM-DDTHH:MM:SS`, a fraction of a
/// second if any, then `Z` or an offset `±HH:MM` (`T` and `Z` in either case).
pub(crate) fn parse_instant(text: &str) -> Option<i128> {
    let b = text.as_bytes();
    if b.len() < 20 || !text.is_ascii() || !matches!(b[10], b'T' | b't') {
        return None;
    }
    let whole = salsa_ipc::time::parse_rfc3339(&format!("{}T{}Z", &text[..10], &text[11..19]))?;
    let mut rest = &text[19..];
    let mut nanos: i128 = 0;
    if let Some(frac) = rest.strip_prefix('.') {
        let digits = frac.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        for (i, d) in frac.bytes().take(digits).enumerate() {
            if i < 9 {
                nanos += i128::from(d - b'0') * 10i128.pow(8 - i as u32);
            }
        }
        rest = &frac[digits..];
    }
    let offset: i64 = match rest.as_bytes() {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2]
            if [h1, h2, m1, m2].iter().all(|d| d.is_ascii_digit()) =>
        {
            let hours = i64::from((h1 - b'0') * 10 + (h2 - b'0'));
            let minutes = i64::from((m1 - b'0') * 10 + (m2 - b'0'));
            if hours > 23 || minutes > 59 {
                return None;
            }
            let secs = hours * 3600 + minutes * 60;
            if *sign == b'+' { secs } else { -secs }
        }
        _ => return None,
    };
    Some(i128::from(whole - offset) * 1_000_000_000 + nanos)
}

/// A recording's place in the list: `started_at/id`, which orders as (`started_at`, id) does,
/// the headers' times being of one width.
fn key(r: &RecordingRow) -> String {
    format!("{}/{}", r.started_at, r.id)
}

/// The `started_at` that a time in nanoseconds since the epoch is at or before, as the headers
/// write it (whole seconds): a recording started at or after `ns` started at or after it.
fn bound(ns: i128) -> String {
    // 0000-01-01 to 9999-12-31, the times the headers' format holds.
    let secs = ns.div_euclid(1_000_000_000) + i128::from(ns.rem_euclid(1_000_000_000) != 0);
    salsa_ipc::time::rfc3339(secs.clamp(-62_167_219_200, 253_402_300_799) as i64)
}

/// The rows a list read from the store, for the tests that count them.
#[cfg(test)]
pub(crate) static ROWS_READ: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Where a row's file is, on this node: `None` for another node's; else its size, `None` when it
/// is gone from the spool.
type Local = Option<Option<u64>>;

/// A list's `Recording`, from its row: `live` while its session runs here, or (another node's)
/// while its row hasn't ended; `removed` when an admin removed its node since it started, its file
/// gone with it; `missing` when its file is gone from this node's spool.
fn row_item(state: &AppState, r: &RecordingRow, local: Local, removed: bool, who: String) -> Value {
    let running = recording::is_live(state, &r.id);
    let state_name = match r.end {
        _ if running => "live",
        _ if removed => "removed",
        _ if local == Some(None) => "missing",
        None => "live",
        Some(e) if e.complete => "complete",
        Some(_) => "incomplete",
    };
    let duration_ms = match r.end {
        Some(e) => e.duration_ms,
        // While it runs, its length so far.
        None => salsa_rec::parse_rfc3339(&r.started_at).map_or(0, |at| {
            (salsa_control::store::now_ms() as i64 - at * 1000).max(0) as u64
        }),
    };
    // A file still being written is as long as it is now.
    let bytes = match (local, r.end) {
        (Some(Some(size)), _) if running => size,
        (Some(Some(size)), None) => size,
        (_, Some(e)) => e.bytes,
        (_, None) => 0,
    };
    json!({
        "id": r.id,
        "kind": r.kind,
        "target": r.target,
        "principal": r.principal,
        "who": who,
        "started_at": r.started_at,
        "duration_ms": duration_ms,
        "state": state_name,
        "bytes": bytes,
        "verification": null,
    })
}

/// `GET /recordings`: what the caller reads, filtered, newest first, paged: a page
/// and one row from the store, and the nodes removed.
async fn list(state: &AppState, principal: &Principal, uri: &Uri) -> Result<Response, ApiError> {
    let query = list_query(uri)?;
    let plays = recording::plays(state, principal)
        .await
        .map_err(ApiError::store_failed)?;
    let ListQuery {
        filter,
        since,
        until,
        limit,
        after,
    } = query;
    let digest = filter.digest_input();
    let (since, until) = (since.map(bound), until.map(bound));
    let (mut rows, removals) = state
        .db
        .run(move |s| {
            let after = after.as_deref().and_then(|a| a.rsplit_once('/'));
            let page = s.recording_page(&RecordingQuery {
                whose: plays.whose(),
                principal: filter.principal.as_deref(),
                target: filter.target.as_deref(),
                formerly: &[],
                kind: filter.kind.as_deref(),
                since: since.as_deref(),
                until: until.as_deref(),
                q: filter.q.as_deref(),
                after,
                limit: limit.saturating_add(1),
            })?;
            Ok((page, s.node_removals()?))
        })
        .await
        .map_err(ApiError::store_failed)?;
    #[cfg(test)]
    ROWS_READ.fetch_add(rows.len(), std::sync::atomic::Ordering::Relaxed);
    let more = rows.len() > limit;
    rows.truncate(limit);
    // This node's files: whether each is still there, and its size; not opened.
    let (spool, node) = (
        recording::spool_dir(&state.config.state_dir),
        state.db.node().to_owned(),
    );
    let ours: Vec<Option<std::path::PathBuf>> = rows
        .iter()
        .map(|r| (r.node == node).then(|| salsa_rec::recording_path(&spool, &r.id)))
        .collect();
    let locals: Vec<Local> = tokio::task::spawn_blocking(move || {
        ours.into_iter()
            .map(|path| path.map(|p| std::fs::metadata(p).ok().map(|m| m.len())))
            .collect()
    })
    .await
    .map_err(|e| ApiError::new(Code::Internal, e.to_string()))?;
    let names = recording::names(state, rows.iter().map(|r| r.principal.clone()).collect()).await?;
    let next_cursor = match (more, rows.last()) {
        (true, Some(r)) => Value::String(app_api::cursor_for(&key(r), &digest)),
        _ => Value::Null,
    };
    let items: Vec<Value> = rows
        .iter()
        .zip(locals)
        .map(|(r, local)| {
            let who = recording::who_is(&names, &r.principal, r.user.as_deref());
            row_item(state, r, local, removals.took(r), who)
        })
        .collect();
    Ok(axum::Json(json!({"items": items, "next_cursor": next_cursor})).into_response())
}
