//! Recordings at the edge: the spool directory, making each session's recording before
//! its adapter starts (agent sessions' too), and the recordings API.
//!
//! - **The spool** is `<state>/spool/` (0700). The edge makes it at start when it is missing, and
//!   refuses to start when it has a group or other permission bit.
//! - **Making a recording:** the keys process makes a data key for the session id; the edge writes
//!   the header to `.ID.rec.tmp` (new, 0600), syncs it, renames it to `ID.rec` and syncs the
//!   directory; then it opens `ID.rec` for appending and hands that fd to the supervisor, which
//!   gives it to the adapter as its fd 5. The adapter alone appends to it. The edge keeps no fd.
//! - The data key passes through the edge's memory on its way to the adapter (`Open.recording`),
//!   and is never logged.
//! - **The API** is the contract's `recording_*` operations (`recordings_api.rs`), which
//!   reach a recording only through [`access`] and read it with what is here: `recording_list`
//!   lists the recordings the caller may play, and `recording_cast` verifies one and sends its
//!   asciicast v2. `--dev` may play every recording; in login mode a user may play their own, and
//!   a holder of `[recording] auditor_role` every one. A user who isn't an auditor gets 403 for
//!   any id that isn't one of theirs, whether or not it exists, so ids can't be probed; their
//!   access is decided from the header alone, before the recording is read. Every playback is
//!   logged (`recording played`). A recording that verifies is then checked
//!   against its newest anchored leaf: one that contradicts it is invalid.
//! - **The history view**: `recording_lines` gives the lines a live
//!   terminal session's gap marker stands for. The edge verifies and decrypts the recording, and
//!   the session's own adapter rebuilds the lines by replaying its output: the edge parses no
//!   target bytes.

use std::path::{Path, PathBuf};

use anyhow::Result;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_ipc::keys::split_composite;
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, Code};

pub use salsa_ledger::spool::{prepare_private, prepare_spool, spool_dir, sweep_spool};
pub(crate) use salsa_session::recording::*;

/// The most lines one history request reads.
pub(crate) const MAX_HISTORY_LINES: u64 = 1000;
/// The most output in one `HistoryData` piece.
pub(crate) const HISTORY_CHUNK: usize = 256 * 1024;
/// How long the adapter may take to replay a history request.
pub(crate) const HISTORY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
/// The largest `first`: 2^53 − 1, an integer every JSON reader holds exactly.
pub(crate) const MAX_FIRST: u64 = (1 << 53) - 1;

/// The recordings' index, as this edge writes it.
pub(crate) fn index_of(state: &AppState) -> Index {
    Index {
        db: state.db.clone(),
        spool: spool_dir(&state.config.state_dir),
        tracker: state.tracker.clone(),
    }
}

/// How many rows a start writes in one transaction.
const CATCH_UP_BATCH: usize = 250;

/// How long the edge's start waits for [`catch_up_at_start`] before it serves: a spool of a few
/// thousand is indexed by then, and a bigger one (the first start after the upgrade) goes on
/// being indexed while the edge serves, well inside the supervisor's readiness limit (10 s).
pub(crate) const CATCH_UP_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// At the edge's start: lists the spool, then indexes it ([`index_spool`]) in a task of its own,
/// waiting for that up to `wait`. How many it wrote, when it finished by then; when it hasn't, it
/// goes on while the edge serves and logs `recordings indexed` at its end.
///
/// The spool is listed before the edge serves, so that a recording a session starts after that
/// (whose rows its start and its end write) is never among what this writes.
pub(crate) async fn catch_up_at_start(
    state: &AppState,
    wait: std::time::Duration,
) -> Option<usize> {
    let spool = spool_dir(&state.config.state_dir);
    let listed = tokio::task::spawn_blocking(move || salsa_rec::ids(&spool)).await;
    let in_spool = match listed.map_err(anyhow::Error::from).and_then(|r| Ok(r?)) {
        Ok(ids) => ids,
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "indexing the spool's recordings: listing the spool");
            return None;
        }
    };
    let state = state.clone();
    let mut task = tokio::spawn(async move { index_spool(&state, in_spool).await });
    match tokio::time::timeout(wait, &mut task).await {
        Ok(Ok(written)) => Some(written),
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "indexing the spool's recordings");
            None
        }
        Err(_) => {
            tracing::info!("indexing the spool's recordings goes on while the edge serves");
            None
        }
    }
}

/// The spool listed and indexed at once ([`index_spool`]), for the tests.
#[cfg(test)]
pub(crate) async fn catch_up(state: &AppState) -> anyhow::Result<usize> {
    let spool = spool_dir(&state.config.state_dir);
    let in_spool = tokio::task::spawn_blocking(move || salsa_rec::ids(&spool)).await??;
    Ok(index_spool(state, in_spool).await)
}

/// Indexes each recording of `in_spool` that has no row of this node's, or whose row hasn't ended
/// though its session isn't running here (a crash cut it short). The rest of the spool isn't read.
/// Each store call is tried again while the store is away or busy, as a recording's end is
/// ([`ENDED_RETRY`], [`ENDED_TRIES`]); what is still unwritten after that, the next start writes.
/// Returns how many it wrote, and logs `recordings indexed` when it wrote any.
async fn index_spool(state: &AppState, in_spool: Vec<String>) -> usize {
    let index = index_of(state);
    let node = index.db.node().to_owned();
    let Some(ids) = retried("reading the index", || index.db.run(|s| s.recording_ids())).await
    else {
        return 0;
    };
    let indexed: std::collections::HashMap<String, (String, bool)> = ids
        .into_iter()
        .map(|(id, node, ended)| (id, (node, ended)))
        .collect();
    let todo: Vec<String> = in_spool
        .into_iter()
        .filter(|id| match indexed.get(id) {
            Some((n, ended)) if *n == node => !ended && !is_live(state, id),
            _ => true,
        })
        .collect();
    drop(indexed);
    let mut written = 0;
    for batch in todo.chunks(CATCH_UP_BATCH) {
        let (spool, ids, node) = (index.spool.clone(), batch.to_vec(), node.clone());
        let rows = match tokio::task::spawn_blocking(move || {
            ids.iter()
                .filter_map(|id| {
                    let s = scan_file(&salsa_rec::recording_path(&spool, id), id)?;
                    Some(row_of(&node, &s.header, Some(end_of(&s))))
                })
                .collect::<Vec<_>>()
        })
        .await
        {
            Ok(rows) => std::sync::Arc::new(rows),
            Err(e) => {
                tracing::warn!(error = %e, "indexing the spool's recordings");
                break;
            }
        };
        let t0 = std::time::Instant::now();
        let put = retried("writing the index", || {
            let rows = rows.clone();
            index.db.run(move |s| s.put_recordings(&rows))
        })
        .await;
        // The store's write lock left to the node's other writers (its beat, a session's open) for
        // as long as this batch held it: SQLite's busy wait doesn't queue, and a writer that takes
        // the lock again at once can starve them past their busy timeout.
        let held = t0.elapsed().clamp(
            std::time::Duration::from_millis(5),
            std::time::Duration::from_secs(1),
        );
        tokio::time::sleep(held).await;
        if put.is_none() {
            tracing::warn!(
                count = written,
                left = todo.len() - written,
                "the spool's recordings partly indexed: the next start indexes the rest"
            );
            return written;
        }
        written += rows.len();
    }
    if written > 0 {
        tracing::info!(count = written, "recordings indexed");
    }
    written
}

/// `call`'s answer, tried again every [`ENDED_RETRY`] up to [`ENDED_TRIES`] times while it fails;
/// the first failure is logged as `recordings not indexed yet`, and `None` is the last.
async fn retried<T, F, Fut>(what: &str, mut call: F) -> Option<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<T>>,
{
    for try_ in 0..ENDED_TRIES {
        match call().await {
            Ok(v) => return Some(v),
            Err(e) if try_ == 0 => {
                tracing::warn!(error = %format!("{e:#}"), "recordings not indexed yet: {what}");
            }
            Err(_) => {}
        }
        tokio::time::sleep(ENDED_RETRY).await;
    }
    tracing::warn!("recordings not indexed: {what} failed for {ENDED_TRIES} tries");
    None
}

/// Which recordings a caller may play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Plays {
    Every,
    /// Those whose `principal` is this id.
    Own(String),
    /// A user's: those whose `principal` is their id, and those of the hosted clients, connector
    /// tokens and runs that act for them, whose `principal` ends with `/for:` and their id.
    /// A service principal's are the same: its own and its
    /// runs' (the embed kit).
    User(String),
}

impl Plays {
    /// The index's query for these ([`salsa_control::recordings::Whose`]).
    pub(crate) fn whose(&self) -> salsa_control::recordings::Whose<'_> {
        use salsa_control::recordings::Whose;
        match self {
            Self::Every => Whose::Every,
            Self::Own(id) => Whose::Own(id),
            Self::User(id) => Whose::User(id),
        }
    }

    /// Whether a recording whose header names `principal` is one of these.
    pub(crate) fn may(&self, principal: &str) -> bool {
        match self {
            Self::Every => true,
            Self::Own(id) => id == principal,
            Self::User(id) => {
                id == principal || split_composite(principal).is_some_and(|(_, user)| user == id)
            }
        }
    }
}

/// Who reads which recording, one rule for the recordings' operations:
/// `--dev`'s browser and dev principal, an admin (a user or a service principal holding a role of
/// `[admin] roles`) and a user holding `[recording] auditor_role` read every one; any
/// other user their own and their hosted clients', connector tokens' and runs'; any other service
/// principal its own and its runs'; any other principal its own. Roles are read from the store now.
pub(crate) async fn plays(state: &AppState, principal: &Principal) -> anyhow::Result<Plays> {
    match principal {
        Principal::Dev => Ok(Plays::Every),
        Principal::Client(_) | Principal::Connector(_) | Principal::Run(_) => {
            Ok(Plays::Own(principal.id().to_owned()))
        }
        Principal::Service(id) => {
            let sid = id.clone();
            let roles = state.db.run(move |s| s.principal_roles(&sid)).await?;
            // Its own and its runs' (an embedder's backend's agents, the embed kit).
            Ok(if crate::admin_api::names_an_admin(state, &roles) {
                Plays::Every
            } else {
                Plays::User(id.clone())
            })
        }
        Principal::User(id) => {
            let uid = id.clone();
            let roles = state.db.run(move |s| s.roles_of(&uid)).await?;
            Ok(if reads_every(state, &roles) {
                Plays::Every
            } else {
                Plays::User(id.clone())
            })
        }
    }
}

/// Whether what `owner` (a principal's id) made is `principal`'s own: what they would read
/// without reading every recording (theirs, or that of a client, a connector token or a run that
/// acts for them). Seeing anyone else's is what a person steps up for ([`crate::step_up`]).
pub(crate) fn own(principal: &Principal, owner: &str) -> bool {
    match principal {
        Principal::Dev => false,
        Principal::User(id) | Principal::Service(id) => Plays::User(id.clone()).may(owner),
        other => other.id() == owner,
    }
}

/// Whether a user holding `roles` reads every recording: an admin, or an auditor (`me.auditor`).
pub(crate) fn reads_every(state: &AppState, roles: &[String]) -> bool {
    roles.contains(&state.config.targets.recording.auditor_role)
        || crate::admin_api::names_an_admin(state, roles)
}

/// How many principals' names [`names`] has read from the store, in this test process: the live
/// sessions' list reads its page's alone.
#[cfg(test)]
pub(crate) static NAMES_READ: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Who each of `principals` is, read now, once each: a user's email, else name; a service
/// principal's name; a hosted client's or connector token's `NAME for EMAIL` while its row exists;
/// an agent run's `Agent run for EMAIL` (its `ru-…/for:u-…` named no one); else the
/// id itself.
pub(crate) async fn names(
    state: &AppState,
    principals: Vec<String>,
) -> Result<std::collections::HashMap<String, String>, ApiError> {
    state
        .db
        .run(move |s| {
            let mut names = std::collections::HashMap::new();
            for id in principals {
                if names.contains_key(&id) {
                    continue;
                }
                #[cfg(test)]
                NAMES_READ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let user_name = |id: &str| -> anyhow::Result<Option<String>> {
                    Ok(s.user(id)?.and_then(|u| u.email.or(u.name)))
                };
                let name = if let Some((actor, user)) = split_composite(&id) {
                    // A hosted client's or a connector token's: `NAME for EMAIL`, while its row
                    // exists.
                    let actor = if actor.starts_with("ct-") {
                        s.connector_token(actor)?.map(|t| t.name)
                    } else if actor.starts_with("ru-") {
                        Some("Agent run".to_owned())
                    } else {
                        s.client_by_id(actor)?.map(|c| c.name)
                    };
                    // `--dev`'s runs are for `dev`, who is no user.
                    let user = if user == "dev" {
                        Some(user.to_owned())
                    } else {
                        user_name(user)?
                    };
                    actor.zip(user).map(|(a, u)| format!("{a} for {u}"))
                } else if id.starts_with("u-") {
                    user_name(&id)?
                } else if id.starts_with("sp-") {
                    s.principal_name(&id)?
                } else if salsa_control::guacamole::json::is_sign_in(&id) {
                    // A sign-in by Guacamole's encrypted JSON: its username and its key.
                    s.guacamole_json_find(&id)?.map(|found| found.display())
                } else {
                    None
                };
                let name = name.unwrap_or_else(|| id.clone());
                names.insert(id, name);
            }
            Ok(names)
        })
        .await
        .map_err(ApiError::store_failed)
}

/// Who `principal` is, by [`names`]: an embed session's recording is the principal's, for its
/// user: `NAME for USER`.
pub(crate) fn who_is(
    names: &std::collections::HashMap<String, String>,
    principal: &str,
    user: Option<&str>,
) -> String {
    let name = names.get(principal).map_or(principal, String::as_str);
    match user {
        Some(user) => format!("{name} for {user}"),
        None => name.to_owned(),
    }
}

/// Whether a hub or an agent session has the id: its recording is `live`.
pub(crate) fn is_live(state: &AppState, id: &str) -> bool {
    crate::hub::lookup(&state.sessions, id).is_some() || state.agents.by_session_id(id).is_some()
}

/// The base of the operations' `Recording`, which adds its verification.
pub(crate) fn listed(state: &AppState, id: &str, s: &salsa_rec::Summary, who: String) -> Value {
    let h = &s.header;
    json!({
        "id": id,
        "kind": h.kind,
        "target": h.target,
        "principal": h.principal,
        "who": who,
        "started_at": h.started_at,
        "duration_ms": s.t_last_us / 1000,
        "state": if is_live(state, id) { "live" } else { s.state() },
        "bytes": s.bytes,
    })
}

/// The operations' refusal: "you may not read this recording".
fn forbidden() -> ApiError {
    ApiError::new(Code::Forbidden, "you may not read this recording")
}

/// A recording that isn't there: 404 only to those who may play every one.
pub(crate) fn missing(plays: &Plays) -> ApiError {
    match plays {
        Plays::Every => ApiError::new(Code::NotFound, "no such recording"),
        Plays::Own(_) | Plays::User(_) => forbidden(),
    }
}

/// A caller's access to one recording: who may play what, its path, and its header (`None`:
/// unreadable).
#[derive(Clone)]
pub(crate) struct Access {
    pub(crate) plays: Plays,
    pub(crate) path: PathBuf,
    pub(crate) header: Option<salsa_rec::Header>,
}

impl Access {
    /// The refusal of a recording that went away since its header was read.
    pub(crate) fn missing(&self) -> ApiError {
        missing(&self.plays)
    }

    /// Whether the recording is `principal`'s own ([`own`]). One whose header can't be read is
    /// no one's.
    pub(crate) fn own(&self, principal: &Principal) -> bool {
        self.header
            .as_ref()
            .is_some_and(|h| own(principal, &h.principal))
    }

    /// Whether its header names this kind.
    pub(crate) fn is(&self, kind: &str) -> bool {
        self.header.as_ref().is_some_and(|h| h.kind == kind)
    }
}

/// Whether `principal` may play recording `id`, decided from its header alone, before the
/// recording is read: its [`Access`]; or the refusal.
/// To a caller who doesn't read every recording, an id that is malformed, unknown or another's is
/// 403 alike, so ids can't be probed; to one who does, the first two are 404.
pub(crate) async fn access(
    state: &AppState,
    principal: &Principal,
    id: &str,
) -> Result<Access, ApiError> {
    access_as(state, principal, id, false).await
}

/// [`access`] for a caller another right admits to recording `id` whoever's it is (a watcher
/// of the tty job whose watch session it records: `recording_lines`).
pub(crate) async fn admitted_access(
    state: &AppState,
    principal: &Principal,
    id: &str,
) -> Result<Access, ApiError> {
    access_as(state, principal, id, true).await
}

/// [`access`]; `admitted`, whoever's the recording is.
async fn access_as(
    state: &AppState,
    principal: &Principal,
    id: &str,
    admitted: bool,
) -> Result<Access, ApiError> {
    let plays = plays(state, principal)
        .await
        .map_err(ApiError::store_failed)?;
    if !salsa_rec::valid_id(id) {
        return Err(missing(&plays));
    }
    let path = salsa_rec::recording_path(&spool_dir(&state.config.state_dir), id);
    let header = {
        let (path, rid) = (path.clone(), id.to_owned());
        tokio::task::spawn_blocking(move || {
            let mut file = match open_recording(&path) {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e),
            };
            Ok(Some(salsa_rec::read_header(&mut file, &rid)?.ok()))
        })
        .await
    };
    let header = match header {
        Ok(Ok(Some(header))) => header,
        Ok(Ok(None)) => return Err(elsewhere(state, &plays, id).await),
        // There, and no read of it succeeds: not one that isn't there. Whose it is can't be
        // told, so only one who may play every recording hears it.
        Ok(Err(e)) => {
            let unreadable = unreadable(&path, &e.to_string());
            return Err(match plays {
                Plays::Every => unreadable,
                Plays::Own(_) | Plays::User(_) => forbidden(),
            });
        }
        Err(e) => return Err(ApiError::new(Code::Internal, e.to_string())),
    };
    if plays != Plays::Every
        && header
            .as_ref()
            .is_none_or(|h| !admitted && !plays.may(&h.principal))
    {
        return Err(forbidden());
    }
    Ok(Access {
        plays,
        path,
        header,
    })
}

/// The node other than this one whose spool holds the recording `id`, as the index says:
/// `None` when the id is malformed, this node's spool has it, or the index
/// names this node, none, or a node removed since ([`indexed`]). A recording's operations are
/// carried there ([`crate::relay`]), and that node checks the caller.
pub(crate) async fn recording_elsewhere(state: &AppState, id: &str) -> Option<String> {
    if !salsa_rec::valid_id(id) {
        return None;
    }
    let path = salsa_rec::recording_path(&spool_dir(&state.config.state_dir), id);
    if tokio::fs::try_exists(&path).await.unwrap_or(true) {
        return None;
    }
    let (row, removed) = indexed(state, id)
        .await
        .inspect_err(|e| tracing::warn!("reading a recording's node: {e:#}"))
        .ok()
        .flatten()?;
    (row.node != state.db.node() && !removed).then_some(row.node)
}

/// The recording `id`'s row in the index, and whether an admin removed its node since it started
/// ([`salsa_control::recordings::Removals::took`]): its file went with that node's spool.
async fn indexed(
    state: &AppState,
    id: &str,
) -> anyhow::Result<Option<(salsa_control::recordings::RecordingRow, bool)>> {
    let rid = id.to_owned();
    state
        .db
        .run(move |s| {
            let Some(row) = s.recording(&rid)? else {
                return Ok(None);
            };
            let removed = s.node_removals()?.took(&row);
            Ok(Some((row, removed)))
        })
        .await
}

/// Whether `principal` may play the recording `id`, which may be another node's: as
/// [`access`] decides it from this node's file, or from the index's row of another node's
/// (a playback grant made at one node for a recording another node holds).
pub(crate) async fn may_play(
    state: &AppState,
    principal: &Principal,
    id: &str,
) -> Result<(), ApiError> {
    match access(state, principal, id).await {
        Ok(_) => Ok(()),
        // [`elsewhere`]'s: another node's, which the caller may play.
        Err(e) if e.code == Code::TargetUnavailable => Ok(()),
        Err(e) => Err(e),
    }
}

/// The refusal of a recording that isn't in this node's spool: the index says whether another
/// node's spool holds it. One the caller may play that is another node's is
/// `target_unavailable`, naming the node: its operations are carried there,
/// so one served here is one that node didn't answer. One whose node an admin removed is
/// `not_found`, naming the node, as its file went with it.
/// Anything else is [`missing`] (a file removed by
/// hand too), and one the caller may not play is refused alike, whichever node has it.
async fn elsewhere(state: &AppState, plays: &Plays, id: &str) -> ApiError {
    let row = match indexed(state, id).await {
        Ok(row) => row,
        Err(e) => return ApiError::store_failed(e),
    };
    match row {
        Some((r, _)) if !plays.may(&r.principal) => forbidden(),
        Some((r, true)) => ApiError::new(
            Code::NotFound,
            format!(
                "recording {id} was on node {}, which was removed (salsa node remove): its file \
                 went with that node's spool{}",
                r.node,
                if state.storage.is_some() {
                    ", and salsa recording fetch puts it back in a spool from [storage]'s bucket"
                } else {
                    ""
                }
            ),
        ),
        Some((r, false)) if r.node != state.db.node() => ApiError::new(
            Code::TargetUnavailable,
            format!(
                "recording {id} is on node {}, which is away: it plays again once that node \
                 is back",
                r.node
            ),
        ),
        _ => missing(plays),
    }
}

/// The data key `key` holds.
pub(crate) fn data_key_of(
    key: &salsa_ipc::Secret,
) -> Result<salsa_rec::DataKey, salsa_rec::ReadError> {
    salsa_rec::DataKey::from_bytes(key.expose())
        .ok_or_else(|| salsa_rec::ReadError::Key("a malformed data key".into()))
}

/// The data key `key` holds, for [`salsa_rec::verify`] and what is built on it.
pub(crate) fn data_key(
    key: salsa_ipc::Secret,
) -> impl FnOnce(&salsa_rec::Header) -> Result<salsa_rec::DataKey, salsa_rec::ReadError> {
    move |_| data_key_of(&key)
}

/// The answer for a recording whose file can't be read, `reason` in the log.
pub(crate) fn unreadable(path: &Path, reason: &str) -> ApiError {
    tracing::warn!(path = %path.display(), %reason, "recording unreadable");
    ApiError::new(Code::Internal, "the recording can't be read")
}

/// Reads the recording at `path`, opens its data key and runs `read` (which verifies it whole)
/// on it, then checks it against its anchors: what `read` gave, with the header; or the error to
/// answer (`missing` when the file is gone).
async fn read_verified<T: Send + 'static>(
    state: &AppState,
    id: &str,
    path: &Path,
    missing: impl FnOnce() -> ApiError,
    read: impl FnOnce(
        &[u8],
        &str,
        salsa_ipc::Secret,
    ) -> Result<(T, salsa_rec::Verified), salsa_rec::ReadError>
    + Send
    + 'static,
) -> Result<(T, salsa_rec::Header), ApiError> {
    let data = {
        let path = path.to_owned();
        tokio::task::spawn_blocking(move || std::fs::read(path)).await
    };
    let data = match data {
        Ok(Ok(data)) => data,
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => return Err(missing()),
        Ok(Err(e)) => return Err(unreadable(path, &e.to_string())),
        Err(e) => return Err(ApiError::new(Code::Internal, e.to_string())),
    };
    let invalid = |reason: String| {
        tracing::warn!(recording = %id, %reason, "recording invalid");
        ApiError::new(Code::RecordingInvalid, reason)
    };
    // The header names the key that wrapped the data key; the keys process opens it.
    let header = match salsa_rec::parse_header(&data, id) {
        Ok((header, _)) => header,
        Err(reason) => return Err(invalid(format!("the header: {reason}"))),
    };
    let key = open_key(state, id, &header).await?;
    let (rid, anchors) = (id.to_owned(), state.anchors.clone());
    let read = tokio::task::spawn_blocking(move || {
        let (out, v) = read(&data, &rid, key)?;
        anchors
            .check(&rid, &v.segment_hashes)
            .map_err(salsa_rec::ReadError::Invalid)?;
        Ok(out)
    })
    .await;
    match read {
        Ok(Ok(out)) => Ok((out, header)),
        Ok(Err(salsa_rec::ReadError::Invalid(reason))) => Err(invalid(reason)),
        Ok(Err(salsa_rec::ReadError::Key(reason) | salsa_rec::ReadError::Io(reason))) => {
            Err(ApiError::new(Code::Internal, reason))
        }
        Ok(Err(salsa_rec::ReadError::NoExport(reason))) => Err(ApiError::invalid(reason)),
        Err(e) => Err(ApiError::new(Code::Internal, e.to_string())),
    }
}

/// The data key `header` wraps, opened by the keys process; a refusal is logged, and 500.
pub(crate) async fn open_key(
    state: &AppState,
    id: &str,
    header: &salsa_rec::Header,
) -> Result<salsa_ipc::Secret, ApiError> {
    let wrapped = header.wrapped_key().unwrap_or_default();
    state
        .keys
        .open_recording_key(id, &header.key.kek, wrapped)
        .await
        .map_err(|reason| {
            tracing::warn!(recording = %id, %reason, "the keys process refused a recording's key");
            ApiError::new(Code::Internal, "the recording's key can't be opened")
        })
}

/// Logs and audits one playback: `recording played`, and
/// `recording.played` with its format.
pub(crate) fn played(state: &AppState, id: &str, principal: &Principal, format: &'static str) {
    tracing::info!(recording = %id, principal = %principal.id(), format, "recording played");
    state.audit.played(id, principal.id(), format);
}

/// A terminal's or an agent's recording, verified whole and against its anchors, as asciicast v2,
/// its playback audited. A live recording's cast ends at its last whole segment. The caller has
/// refused a desktop's.
pub(crate) async fn read_cast(
    state: &AppState,
    principal: &Principal,
    id: &str,
    access: &Access,
) -> Result<Vec<u8>, ApiError> {
    let (cast, _) = read_verified(
        state,
        id,
        &access.path,
        || access.missing(),
        |data, id, key| salsa_rec::export_cast(data, id, data_key(key)),
    )
    .await?;
    played(state, id, principal, "cast");
    Ok(cast)
}

/// The cast's response: `application/x-asciicast`, an attachment named `ID.cast`.
pub(crate) fn cast_response(id: &str, cast: Vec<u8>) -> Response {
    (
        [
            (CONTENT_TYPE, "application/x-asciicast".to_owned()),
            (
                CONTENT_DISPOSITION,
                format!("attachment; filename=\"{id}.cast\""),
            ),
        ],
        cast,
    )
        .into_response()
}

/// Request ids of history requests, unique in this edge.
static NEXT_HISTORY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A recording's output and resizes in recorded order, and whether it lost records after them
/// (the replay can't go past that).
type Replayed = (Vec<salsa_ipc::ReplayStep>, bool);

/// The lines `[first, first + count)` of a live terminal session's recording, rebuilt by its own
/// adapter, the playback audited: `{recording, first, count, lines, complete}`. After access,
/// in order: an agent's or a desktop's recording, or a
/// session that isn't live, is 409 `history_unavailable`; one that doesn't verify whole and
/// against its anchors 409 `recording_invalid`; lost records before the lines 409
/// `history_unavailable`; a replay that fails or passes 30 s 500.
pub(crate) async fn read_lines(
    state: &AppState,
    principal: &Principal,
    id: &str,
    access: &Access,
    first: u64,
    count: u32,
) -> Result<Value, ApiError> {
    let unavailable = |reason: &str, message: String| {
        tracing::info!(recording = %id, reason, "history unavailable");
        ApiError::new(Code::HistoryUnavailable, message)
    };
    if access.is(salsa_rec::AGENT_KIND) {
        return Err(unavailable(
            "agent",
            format!("recording {id} is an agent session's: it has no terminal lines"),
        ));
    }
    if access.is(salsa_rec::DESKTOP_KIND) {
        return Err(unavailable(
            "desktop",
            format!("recording {id} is a desktop session's: it has no terminal lines"),
        ));
    }
    let ended = || {
        unavailable(
            "ended",
            format!("session {id} has ended: play its recording to see every line"),
        )
    };
    let hub = match crate::hub::lookup(&state.sessions, id) {
        Some(hub) => Some(hub),
        None => crate::watch::by_recording(state, id).map(|watch| watch.hub),
    };
    let Some(hub) = hub else {
        return Err(ended());
    };
    let ((steps, lost), header) =
        read_verified(state, id, &access.path, || access.missing(), replay_steps).await?;
    let replayed = tokio::time::timeout(
        HISTORY_TIMEOUT,
        replay(&hub, first, count, (header.cols, header.rows), steps, lost),
    );
    let (lines, complete) = match replayed.await {
        Ok(Replay::Lines(lines, complete)) => (lines, complete),
        Ok(Replay::Lost) => {
            return Err(unavailable(
                "lost",
                "the recording lost records, so its lines can't be rebuilt".into(),
            ));
        }
        Ok(Replay::Ended) => return Err(ended()),
        Ok(Replay::Failed(reason)) => {
            tracing::warn!(recording = %id, %reason, "the history replay failed");
            return Err(ApiError::new(
                Code::Internal,
                "the session couldn't rebuild these lines",
            ));
        }
        Err(_) => {
            tracing::warn!(recording = %id, "the history replay took over 30 s");
            return Err(ApiError::new(
                Code::Internal,
                "rebuilding these lines took too long",
            ));
        }
    };
    played(state, id, principal, "lines");
    Ok(json!({
        "recording": id,
        "first": first,
        "count": count,
        "lines": lines,
        "complete": complete,
    }))
}

/// Verifies a recording whole, collecting its output and resizes in recorded order, up to any
/// lost record.
fn replay_steps(
    data: &[u8],
    id: &str,
    key: salsa_ipc::Secret,
) -> Result<(Replayed, salsa_rec::Verified), salsa_rec::ReadError> {
    use salsa_ipc::ReplayStep;
    let (mut steps, mut lost) = (Vec::new(), false);
    let v = salsa_rec::verify(data, id, data_key(key), |r| match r.kind {
        _ if lost => {}
        salsa_rec::kind::OUTPUT => steps.push(ReplayStep::Output(r.payload.to_vec())),
        salsa_rec::kind::RESIZE => steps.push(ReplayStep::Resize {
            cols: u16::from_be_bytes([r.payload[0], r.payload[1]]),
            rows: u16::from_be_bytes([r.payload[2], r.payload[3]]),
        }),
        salsa_rec::kind::LOST => lost = true,
        _ => {}
    })?;
    Ok(((steps, lost), v))
}

/// How a history replay ended.
enum Replay {
    Lines(Vec<Option<String>>, bool),
    /// It would go past a lost record.
    Lost,
    /// The session ended first.
    Ended,
    Failed(String),
}

/// Has the session's adapter replay `steps` for lines `[first, first + count)`: in its turn, one
/// piece of at most [`HISTORY_CHUNK`] of output at a time, until it answers with the lines.
async fn replay(
    hub: &crate::hub::Hub,
    first: u64,
    count: u32,
    (cols, rows): (u16, u16),
    steps: Vec<salsa_ipc::ReplayStep>,
    lost: bool,
) -> Replay {
    use salsa_ipc::{HistoryAnswer, ReplayStep, ToAdapter};
    let _turn = hub.history_turn().await;
    let id = NEXT_HISTORY.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    hub.history_start(ToAdapter::History {
        id,
        first,
        count,
        cols,
        rows,
    })
    .await;
    let mut steps = steps.into_iter().peekable();
    loop {
        let mut piece = Vec::new();
        let mut bytes = 0;
        while let Some(step) = steps.peek() {
            let len = match step {
                ReplayStep::Output(data) => data.len(),
                ReplayStep::Resize { .. } => 0,
            };
            if bytes > 0 && bytes + len > HISTORY_CHUNK {
                break;
            }
            bytes += len;
            piece.extend(steps.next());
        }
        let end = steps.peek().is_none();
        let message = ToAdapter::HistoryData {
            id,
            steps: piece,
            // A recording that lost records ends here for the replay, but not for its lines.
            last: end && !lost,
        };
        match hub.history_piece(message).await {
            None => return Replay::Ended,
            Some(HistoryAnswer::Lines { lines, complete }) => {
                return Replay::Lines(lines, complete);
            }
            Some(HistoryAnswer::Failed(reason)) => return Replay::Failed(reason),
            Some(HistoryAnswer::More) if end => {
                return if lost {
                    Replay::Lost
                } else {
                    Replay::Failed("the adapter wanted more than the whole recording".into())
                };
            }
            Some(HistoryAnswer::More) => {}
        }
    }
}

/// The header of [`cluster_recording`]'s `anchors` answer: the anchor key's Ed25519 public key,
/// base64url.
pub const ANCHOR_KEY_HEADER: &str = "salsa-anchor-key";

/// The largest body [`cluster_recording`] reads.
const MAX_CLUSTER_RECORDING_BODY: usize = 1024;

/// `POST /cluster/recording`, what another node's `salsa recording verify`
/// and `export` read of a recording in this node's spool, to verify it there as this node would:
/// with `{"recording": ID, "part": "file"}`, the recording's file as it is now (404 when this
/// spool hasn't it), which that node opens with the instance's recording key; with `"part":
/// "anchors"` (and no recording, for `salsa anchor verify`'s check of every node's anchors),
/// this node's anchor log as it is now (empty when it has none), and its anchor
/// key's public key in [`ANCHOR_KEY_HEADER`], which checks it. Asked over a link alone: any other
/// connection is refused.
pub(crate) async fn cluster_recording(
    axum::extract::State(state): axum::extract::State<AppState>,
    link: Option<axum::Extension<crate::relay::Link>>,
    body: axum::body::Bytes,
) -> Response {
    use axum::http::StatusCode;
    let refuse = |status: StatusCode, error: &str, reason: &str| {
        (
            status,
            axum::Json(json!({"error": error, "reason": reason})),
        )
            .into_response()
    };
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Asked {
        #[serde(default)]
        recording: String,
        part: String,
    }
    let asked = match serde_json::from_slice::<Asked>(&body) {
        Ok(asked) if body.len() <= MAX_CLUSTER_RECORDING_BODY => asked,
        _ => {
            return refuse(
                StatusCode::BAD_REQUEST,
                "malformed",
                "the body is {\"recording\": ID, \"part\": \"file\" or \"anchors\"}",
            );
        }
    };
    let Some(node) = link.as_deref().and_then(|l| l.node()) else {
        tracing::warn!("a recording asked on a connection no node's hello marked, refused");
        return refuse(
            StatusCode::FORBIDDEN,
            "not_a_node",
            "a recording is asked over a connection a node of this instance proved itself on, \
             with its bound hello (POST /cluster/hello)",
        );
    };
    let id = asked.recording;
    match asked.part.as_str() {
        "file" => {}
        "anchors" => {
            tracing::info!(%node, "the anchor log read by another node");
            return anchors_answer(&state).await;
        }
        _ => {
            return refuse(
                StatusCode::BAD_REQUEST,
                "malformed",
                "the part is \"file\" or \"anchors\"",
            );
        }
    }
    let not_here = || {
        refuse(
            StatusCode::NOT_FOUND,
            "not_found",
            "this node's spool has no such recording",
        )
    };
    if !salsa_rec::valid_id(&id) {
        return not_here();
    }
    let path = salsa_rec::recording_path(&spool_dir(&state.config.state_dir), &id);
    let file = match tokio::fs::File::open(&path).await {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return not_here(),
        Err(e) => {
            tracing::warn!(recording = %id, error = %e, "a recording's file for another node");
            return refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                &e.to_string(),
            );
        }
    };
    tracing::info!(recording = %id, %node, "a recording's file read by another node");
    let stream = futures_util::stream::unfold(Some(file), |file| async move {
        use tokio::io::AsyncReadExt;
        let mut file = file?;
        let mut piece = vec![0u8; 256 * 1024];
        match file.read(&mut piece).await {
            Ok(0) => None,
            Ok(n) => {
                piece.truncate(n);
                Some((Ok(axum::body::Bytes::from(piece)), Some(file)))
            }
            Err(e) => Some((Err(e), None)),
        }
    });
    (
        [(CONTENT_TYPE, "application/octet-stream")],
        axum::body::Body::from_stream(stream),
    )
        .into_response()
}

/// [`cluster_recording`]'s `anchors`: the anchor log, with the anchor key's public key.
async fn anchors_answer(state: &AppState) -> Response {
    use base64::Engine as _;
    let failed = |e: String| {
        tracing::warn!(error = %e, "the anchor log for another node");
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(json!({"error": "internal", "reason": e})),
        )
            .into_response()
    };
    let public = match state.keys.anchor_key().await {
        Ok(public) => public,
        Err(e) => return failed(format!("the anchor key: {e}")),
    };
    let log = match tokio::fs::read(state.anchors.log_path()).await {
        Ok(log) => log,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return failed(format!("reading the anchor log: {e}")),
    };
    (
        [
            (CONTENT_TYPE, "application/x-ndjson".to_owned()),
            (
                axum::http::header::HeaderName::from_static(ANCHOR_KEY_HEADER),
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(public),
            ),
        ],
        log,
    )
        .into_response()
}
