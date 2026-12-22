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

use std::fs::OpenOptions;
use std::io::Write;
use std::os::fd::OwnedFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_ipc::RecordingSetup;
use salsa_ipc::keys::split_composite;
use serde_json::{Value, json};

use crate::AppState;
use crate::api::{ApiError, Code};
use crate::certs::CertPlan;
use crate::config;

/// The most lines one history request reads.
pub(crate) const MAX_HISTORY_LINES: u64 = 1000;
/// The most output in one `HistoryData` piece.
pub(crate) const HISTORY_CHUNK: usize = 256 * 1024;
/// How long the adapter may take to replay a history request.
pub(crate) const HISTORY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
/// The largest `first`: 2^53 − 1, an integer every JSON reader holds exactly.
pub(crate) const MAX_FIRST: u64 = (1 << 53) - 1;

/// The spool's directory, under the state directory.
pub(crate) const SPOOL_DIR: &str = "spool";

/// The spool's path.
pub fn spool_dir(state_dir: &Path) -> PathBuf {
    state_dir.join(SPOOL_DIR)
}

/// Makes `<state>/spool/` (0700) when it is missing; refuses one that others may read, write or
/// enter.
pub(crate) fn prepare_spool(state_dir: &Path) -> Result<PathBuf> {
    prepare_private(spool_dir(state_dir))
}

/// Makes the directory `dir` (0700) when it is missing; refuses one that others may read, write
/// or enter.
pub(crate) fn prepare_private(dir: PathBuf) -> Result<PathBuf> {
    let shown = dir.display();
    match std::fs::symlink_metadata(&dir) {
        Ok(meta) => {
            if !meta.is_dir() {
                bail!("{shown} isn't a directory");
            }
            let mode = meta.permissions().mode() & 0o777;
            if mode & 0o077 != 0 {
                bail!(
                    "{shown} is readable or writable by others (mode {mode:03o}); run chmod 700 {shown}"
                );
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)
                .map_err(|e| anyhow::anyhow!("creating {shown}: {e}"))?;
            // The mode, whatever the umask.
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Err(e) => bail!("{shown}: {e}"),
    }
    Ok(dir)
}

/// Removes every `.ID.rec.tmp` in the spool: a header that was never renamed into place, whose
/// recording never started, left by a server killed in [`write_header`].
/// Nothing else is touched. Logs `spool: removed N temporary files` when it removed any; returns
/// how many.
pub(crate) fn sweep_spool(spool: &Path) -> Result<usize> {
    let mut removed = 0;
    for entry in std::fs::read_dir(spool).with_context(|| format!("reading {}", spool.display()))? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !(name.starts_with('.') && name.ends_with(".rec.tmp")) || !entry.file_type()?.is_file() {
            continue;
        }
        let path = entry.path();
        std::fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
        removed += 1;
    }
    if removed > 0 {
        tracing::info!(count = removed, "spool: removed {removed} temporary files");
    }
    Ok(removed)
}

/// What a session's recording is made from, fixed when it opens, besides its certificates' plan
/// (the keys, the target, its SSH user and the owner) and its [`Kind`].
#[derive(Debug, Clone)]
pub(crate) struct Plan {
    pub(crate) spool: PathBuf,
    /// `[recording]` as it holds now.
    pub(crate) policy: config::Recording,
    /// An embed session's user, for the header's `user`.
    pub(crate) embed_user: Option<String>,
    /// The recordings' index, which the recording's row is written to as it starts and as it
    /// ends; `None` in the tests that make a recording alone.
    pub(crate) index: Option<Index>,
}

/// Which session a recording is of: a terminal's, at `Open`'s size, or an agent's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Terminal {
        cols: u16,
        rows: u16,
    },
    /// 120 × 40, the transcript cast's size; the input isn't a terminal's.
    Agent,
    /// A desktop's display stream: its size is in the stream, and its
    /// keystrokes are never recorded.
    Desktop,
}

/// A recording, made: the fd its adapter appends to, and what `Open` tells the adapter.
pub(crate) struct Made {
    pub(crate) fd: OwnedFd,
    pub(crate) setup: RecordingSetup,
}

impl Plan {
    /// Makes the recording of session `id`. On an error nothing is left behind but
    /// the keys process's log line, and the edge logs `recording unavailable`.
    pub(crate) async fn make(
        &self,
        id: &str,
        certs: &CertPlan,
        kind: Kind,
    ) -> Result<Made, String> {
        let made = self.try_make(id, certs, kind).await;
        match &made {
            Ok(m) => tracing::info!(
                recording = %id,
                target = %certs.target,
                mode = %self.policy.mode.as_str(),
                input = m.setup.input,
                "recording started"
            ),
            Err(reason) => {
                tracing::warn!(target = %certs.target, %reason, "recording unavailable")
            }
        }
        made
    }

    async fn try_make(&self, id: &str, certs: &CertPlan, kind: Kind) -> Result<Made, String> {
        let (key, kek, wrapped) = certs.keys.new_recording_key(id).await?;
        let (name, cols, rows, input) = match kind {
            Kind::Terminal { cols, rows } => ("terminal", cols, rows, self.policy.input),
            Kind::Agent => (
                salsa_rec::AGENT_KIND,
                salsa_rec::AGENT_COLS,
                salsa_rec::AGENT_ROWS,
                false,
            ),
            Kind::Desktop => (salsa_rec::DESKTOP_KIND, 0, 0, false),
        };
        let header = salsa_rec::Header {
            recording: id.to_owned(),
            kind: name.into(),
            target: certs.target.clone(),
            ssh_user: certs.user.clone(),
            principal: certs.principal.clone(),
            user: self.embed_user.clone(),
            started_at: salsa_ipc::time::rfc3339(salsa_control::store::now()),
            cols,
            rows,
            mode: self.policy.mode.as_str().into(),
            input,
            freeze_after_s: self.policy.freeze_after_s,
            key: salsa_rec::HeaderKey {
                alg: salsa_rec::KEY_ALG.into(),
                kek,
                wrapped: salsa_rec::encode_wrapped(&wrapped),
            },
        };
        let bytes = header.to_bytes();
        let header_sha256 = salsa_rec::sha256(&bytes);
        let spool = self.spool.clone();
        let name = id.to_owned();
        let fd = tokio::task::spawn_blocking(move || write_header(&spool, &name, &bytes))
            .await
            .map_err(|e| format!("writing the header: {e}"))??;
        if let Some(index) = &self.index {
            index.started(&header).await;
        }
        Ok(Made {
            fd,
            setup: RecordingSetup {
                key,
                header_sha256,
                mode: self.policy.mode,
                input,
                freeze_after_s: self.policy.freeze_after_s,
            },
        })
    }
}

/// Writes the header as `.ID.rec.tmp`, syncs it, renames it to `ID.rec` and syncs the directory,
/// then opens `ID.rec` for appending. No temporary file is left on an error.
fn write_header(spool: &Path, id: &str, header: &[u8]) -> Result<OwnedFd, String> {
    let tmp = spool.join(format!(".{id}.rec.tmp"));
    let path = salsa_rec::recording_path(spool, id);
    let written = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        file.write_all(header)?;
        file.sync_data()?;
        std::fs::rename(&tmp, &path)?;
        std::fs::File::open(spool)?.sync_all()
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("writing {}: {e}", path.display()));
    }
    // O_WRONLY | O_APPEND | O_CLOEXEC: the adapter can only add to the end.
    OpenOptions::new()
        .append(true)
        .open(&path)
        .map(OwnedFd::from)
        .map_err(|e| format!("opening {}: {e}", path.display()))
}

// ---------------------------------------------------------------------------------------------
// The index

/// The recordings' index in the store, as this node writes it ([`salsa_control::recordings`]): a
/// recording's row as it starts ([`Plan::make`]), whole as its adapter exits ([`Index::ended`]),
/// and at the edge's start for what the spool holds that has no row of this node's, or whose row
/// hasn't ended though its session isn't running ([`catch_up_at_start`]): a state directory from before the
/// index, and a recording a crash cut short.
#[derive(Clone, Debug)]
pub(crate) struct Index {
    pub(crate) db: crate::db::Db,
    pub(crate) spool: PathBuf,
    /// The edge's tracker of what its shutdown waits for: a recording's end written as its
    /// session closes at the shutdown is its node's last word on it, which a node removed after
    /// never writes again.
    pub(crate) tracker: tokio_util::task::TaskTracker,
}

/// How often, and how many times, the row of a recording that ended is tried again while the
/// store is away or busy: ten minutes. What is still unwritten then, the next start writes.
const ENDED_RETRY: std::time::Duration = std::time::Duration::from_secs(1);
const ENDED_TRIES: u32 = 600;

/// The row of the recording whose header is `h`, as node `node`'s.
fn row_of(
    node: &str,
    h: &salsa_rec::Header,
    end: Option<salsa_control::recordings::RecordingEnd>,
) -> salsa_control::recordings::RecordingRow {
    salsa_control::recordings::RecordingRow {
        id: h.recording.clone(),
        node: node.to_owned(),
        kind: h.kind.clone(),
        target: h.target.clone(),
        principal: h.principal.clone(),
        user: h.user.clone(),
        started_at: h.started_at.clone(),
        end,
    }
}

/// What a scan says of a recording's end: whether its last whole segment is its last, its length
/// and its size.
fn end_of(s: &salsa_rec::Summary) -> salsa_control::recordings::RecordingEnd {
    salsa_control::recordings::RecordingEnd {
        complete: s.complete,
        duration_ms: s.t_last_us / 1000,
        bytes: s.bytes,
    }
}

/// Opens a recording's file in the spool: every read of one at the edge starts here, so that a
/// test counts them (the list opens none).
pub(crate) fn open_recording(path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(test)]
    OPENED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::fs::File::open(path)
}

/// The spool's files opened through [`open_recording`], for the tests that count them.
#[cfg(test)]
pub(crate) static OPENED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The recording `id`'s file, scanned ([`salsa_rec::scan`]): `None` when there is none, or it
/// can't be read (logged as `recording unreadable`).
fn scan_file(path: &Path, id: &str) -> Option<salsa_rec::Summary> {
    let scanned = open_recording(path)
        .map_err(|e| (e.kind(), e.to_string()))
        .and_then(|mut f| {
            salsa_rec::scan(&mut f, id)
                .map_err(|e| (e.kind(), e.to_string()))?
                .map_err(|e| (std::io::ErrorKind::InvalidData, e))
        });
    match scanned {
        Ok(summary) => Some(summary),
        Err((std::io::ErrorKind::NotFound, _)) => None,
        Err((_, reason)) => {
            tracing::warn!(path = %path.display(), %reason, "recording unreadable");
            None
        }
    }
}

impl Index {
    pub(crate) fn of(state: &AppState) -> Self {
        Self {
            db: state.db.clone(),
            spool: spool_dir(&state.config.state_dir),
            tracker: state.tracker.clone(),
        }
    }

    /// Writes the row of a recording that has just started. A failure is logged, and its end
    /// writes it whole.
    async fn started(&self, header: &salsa_rec::Header) {
        let row = row_of(self.db.node(), header, None);
        let id = row.id.clone();
        if let Err(e) = self.db.run(move |s| s.recording_started(&row)).await {
            tracing::warn!(recording = %id, error = %format!("{e:#}"), "recording not indexed yet");
        }
    }

    /// The recording `id` has ended (its adapter exited): its file is read and its row written
    /// whole, in a task of its own, tried again while the store is away, which the edge's
    /// shutdown waits for.
    pub(crate) fn ended(&self, id: String) {
        let index = self.clone();
        self.tracker.spawn(async move {
            for try_ in 0..ENDED_TRIES {
                match index.index(&id).await {
                    Ok(_) => return,
                    Err(e) if try_ == 0 => {
                        tracing::warn!(recording = %id, error = %format!("{e:#}"), "recording not indexed yet");
                    }
                    Err(_) => {}
                }
                tokio::time::sleep(ENDED_RETRY).await;
            }
        });
    }

    /// Reads the recording `id`'s file now and writes its row whole, as this node's: whether there
    /// was one to read.
    pub(crate) async fn index(&self, id: &str) -> anyhow::Result<bool> {
        let (path, rid) = (salsa_rec::recording_path(&self.spool, id), id.to_owned());
        let scanned = tokio::task::spawn_blocking(move || scan_file(&path, &rid)).await?;
        let Some(summary) = scanned else {
            return Ok(false);
        };
        let row = row_of(self.db.node(), &summary.header, Some(end_of(&summary)));
        self.db.run(move |s| s.put_recording(&row)).await?;
        Ok(true)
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
    let index = Index::of(state);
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
            let mut file = open_recording(&path).ok()?;
            Some(salsa_rec::read_header(&mut file, &rid).ok()?.ok())
        })
        .await
        .ok()
        .flatten()
    };
    let Some(header) = header else {
        return Err(elsewhere(state, &plays, id).await);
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

/// The data key `key` holds, for [`salsa_rec::verify`] and what is built on it.
pub(crate) fn data_key(
    key: salsa_ipc::Secret,
) -> impl FnOnce(&salsa_rec::Header) -> Result<salsa_rec::DataKey, salsa_rec::ReadError> {
    move |_| {
        salsa_rec::DataKey::from_bytes(key.expose())
            .ok_or_else(|| salsa_rec::ReadError::Key("a malformed data key".into()))
    }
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
        Ok(Err(e)) => {
            tracing::warn!(path = %path.display(), reason = %e, "recording unreadable");
            return Err(ApiError::new(Code::Internal, "the recording can't be read"));
        }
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

/// The header of [`cluster_anchors`]' answer: the anchor key's Ed25519 public key, base64url.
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

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use salsa_ipc::keys::{CertKind, FromKeys, ToKeys};
    use salsa_ipc::{Channel, IpcSocket, ToAdapter};

    use super::*;
    use crate::keys::Keys;
    use crate::session::Session;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// A stand-in adapter: it reports what fd 5 is, with the file's size then, and logs every
    /// datagram it receives, in hex.
    fn stand_in(dir: &Path) -> PathBuf {
        let python = salsa_devkit::testenv::which("python3").expect("python3 is in the dev shell");
        let script = dir.join("stand-in");
        std::fs::write(
            &script,
            format!(
                "#!{python} -I\n\
                 import fcntl, json, os, socket, sys\n\
                 d = {dir:?}\n\
                 def fd5():\n\
                 \x20   try:\n\
                 \x20       return {{'path': os.readlink('/proc/self/fd/5'), 'size': os.fstat(5).st_size,\n\
                 \x20               'append': bool(fcntl.fcntl(5, fcntl.F_GETFL) & os.O_APPEND)}}\n\
                 \x20   except OSError:\n\
                 \x20       return None\n\
                 with open(os.path.join(d, 'report.json'), 'w') as f:\n\
                 \x20   json.dump({{'argv': sys.argv[1:], 'fd5': fd5()}}, f)\n\
                 ipc = socket.socket(fileno=3)\n\
                 ipc.send(bytes([0, {version}]))\n\
                 while True:\n\
                 \x20   datagram = ipc.recv(65536)\n\
                 \x20   if not datagram:\n\
                 \x20       break\n\
                 \x20   with open(os.path.join(d, 'received.log'), 'a') as f:\n\
                 \x20       f.write(datagram.hex() + '\\n')\n",
                python = python.display(),
                dir = dir.display().to_string(),
                version = salsa_ipc::IPC_VERSION,
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    /// The first message the stand-in received after the hello: `Open` or `OpenExec`.
    async fn first_message(dir: &Path) -> ToAdapter {
        for _ in 0..500 {
            let text = std::fs::read_to_string(dir.join("received.log")).unwrap_or_default();
            if let Some(line) = text.lines().find(|l| l.len() > 4) {
                let bytes: Vec<u8> = (0..line.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&line[i..i + 2], 16).unwrap())
                    .collect();
                let (ours, theirs) = IpcSocket::pair().unwrap();
                let theirs = IpcSocket::from_owned(theirs).unwrap();
                ours.send_datagram(&bytes).await.unwrap();
                return theirs.recv::<ToAdapter>().await.unwrap().unwrap();
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("the stand-in received no Open");
    }

    fn open_exec() -> ToAdapter {
        ToAdapter::OpenExec {
            websocket: None,
            target: salsa_ipc::SshTarget {
                host: "127.0.0.1".into(),
                port: 1,
                user: "u".into(),
                host_trust: salsa_ipc::HostTrust::Pin("SHA256:x".into()),
            },
            job_ttl_s: 60,
            max_sessions: 10,
            sudo_path: "/usr/bin/sudo".into(),
            secrets: Vec::new(),
            password: None,
            recording: None,
        }
    }

    /// The stand-in's report, once it has made one.
    async fn stand_in_report(dir: &Path) -> serde_json::Value {
        for _ in 0..500 {
            if let Ok(text) = std::fs::read_to_string(dir.join("report.json"))
                && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
            {
                return v;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the stand-in never reported");
    }

    /// A keys process that refuses every recording key.
    async fn refusing_keys() -> Keys {
        let (edge, theirs) = IpcSocket::pair().unwrap();
        let theirs = IpcSocket::from_owned(theirs).unwrap();
        tokio::spawn(async move {
            theirs.hello(Channel::Keys).await.unwrap();
            while let Ok(Some(request)) = theirs.recv::<ToKeys>().await {
                let answer = match request {
                    ToKeys::UserCa { id } => FromKeys::UserCa {
                        id,
                        public_key: "ssh-ed25519 AAAA".into(),
                    },
                    ToKeys::NewRecordingKey { id, .. } => FromKeys::Refused {
                        id,
                        reason: "no recording key today".into(),
                    },
                    other => panic!("{other:?}"),
                };
                theirs.send(&answer).await.unwrap();
            }
        });
        Keys::connect(edge).await.unwrap()
    }

    fn open() -> ToAdapter {
        ToAdapter::Open {
            websocket: None,
            target: salsa_ipc::SshTarget {
                host: "127.0.0.1".into(),
                port: 1,
                user: "u".into(),
                host_trust: salsa_ipc::HostTrust::Pin("SHA256:x".into()),
            },
            cols: 100,
            rows: 30,
            viewer_id: "v-1".into(),
            appearance: salsa_ipc::Appearance {
                theme: [0; 19],
                cell_px: [9, 18],
            },
            policy: Default::default(),
            password: None,
            prompt_timeout_s: 60,
            recording: None,
            watch: None,
        }
    }

    fn plans(keys: &Keys, spool: &Path) -> (CertPlan, Plan) {
        let certs = CertPlan {
            keys: keys.clone(),
            target: "dev-ssh".into(),
            target_owner: String::new(),
            user: "u".into(),
            kind: CertKind::Terminal,
            principal: "dev".into(),
            ttl_s: 60,
        };
        let recording = Plan {
            spool: spool.to_owned(),
            policy: config::Recording {
                mode: salsa_ipc::RecordingMode::FailClosed,
                input: true,
                freeze_after_s: 7,
                auditor_role: "auditor".into(),
                agent_rate: config::AgentRate::FullRate,
                audit_track: false,
                checkpoints: true,
            },
            embed_user: None,
            index: None,
        };
        (certs, recording)
    }

    #[tokio::test]
    async fn recordings_are_created_before_the_adapter() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        std::fs::create_dir(&state).unwrap();
        let program = stand_in(dir.path());
        let supervisor = crate::supervisor::in_process(program).await;
        let keys = crate::keys::in_process_at(&state).await;

        // The spool: made 0700; one open to others refuses to start, naming the fix.
        let spool = prepare_spool(&state).unwrap();
        assert_eq!(mode(&spool), 0o700);
        std::fs::set_permissions(&spool, std::fs::Permissions::from_mode(0o750)).unwrap();
        let err = format!("{:#}", prepare_spool(&state).unwrap_err());
        let shown = spool.display();
        assert_eq!(
            err,
            format!("{shown} is readable or writable by others (mode 750); run chmod 700 {shown}")
        );
        std::fs::set_permissions(&spool, std::fs::Permissions::from_mode(0o700)).unwrap();
        prepare_spool(&state).unwrap();

        let (certs, plan) = plans(&keys, &spool);
        let session = Session::spawn(&supervisor, certs, open(), Some(plan))
            .await
            .unwrap();
        let id = session.id.clone();
        let file = spool.join(format!("{id}.rec"));

        // The file: 0600, its header, and nothing left behind.
        assert_eq!(mode(&file), 0o600);
        let names: Vec<String> = std::fs::read_dir(&spool)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, [format!("{id}.rec")]);
        let bytes = std::fs::read(&file).unwrap();
        let summary = salsa_rec::scan(&mut std::io::Cursor::new(&bytes), &id)
            .unwrap()
            .unwrap();
        let h = &summary.header;
        assert_eq!(summary.segments, 0);
        assert_eq!(summary.bytes as usize, bytes.len());
        assert_eq!(
            (
                h.kind.as_str(),
                h.target.as_str(),
                h.ssh_user.as_str(),
                h.principal.as_str()
            ),
            ("terminal", "dev-ssh", "u", "dev")
        );
        assert_eq!((h.cols, h.rows), (100, 30));
        assert_eq!(
            (h.mode.as_str(), h.input, h.freeze_after_s),
            ("fail_closed", true, 7)
        );
        let started = h.started_unix().unwrap();
        assert!(
            (salsa_control::store::now() - started).abs() < 60,
            "{}",
            h.started_at
        );
        let recording_key = salsa_keys::RecordingKey::open(&state).unwrap();
        assert_eq!(h.key.kek, recording_key.kek());

        // The adapter: --recording, and fd 5 that file, open for appending, its header already
        // written when it started.
        let mut report = None;
        for _ in 0..500 {
            if let Ok(text) = std::fs::read_to_string(dir.path().join("report.json"))
                && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
            {
                report = Some(v);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let report = report.expect("the stand-in reported");
        assert_eq!(
            report["argv"].as_array().unwrap().last().unwrap(),
            "--recording"
        );
        assert_eq!(report["fd5"]["path"], file.display().to_string());
        assert_eq!(report["fd5"]["append"], true);
        assert_eq!(report["fd5"]["size"], bytes.len());

        // Open carries the recording: the data key the header wraps, and the header's hash.
        let ToAdapter::Open {
            recording: Some(setup),
            ..
        } = first_message(dir.path()).await
        else {
            panic!("Open without a recording");
        };
        assert_eq!(setup.header_sha256, salsa_rec::sha256(&bytes));
        assert_eq!(
            (setup.mode, setup.input, setup.freeze_after_s),
            (salsa_ipc::RecordingMode::FailClosed, true, 7)
        );
        let wrapped = h.wrapped_key().unwrap();
        let opened = recording_key
            .open_data_key(&id, &h.key.kek, &wrapped)
            .unwrap();
        assert_eq!(setup.key.expose(), opened.as_slice());
        drop(session);

        // An agent session's recording is made the same way, before its adapter.
        std::fs::remove_file(dir.path().join("report.json")).unwrap();
        let (certs, plan) = plans(&keys, &spool);
        let agent = Session::spawn(&supervisor, certs, open_exec(), Some(plan))
            .await
            .unwrap();
        let agent_file = spool.join(format!("{}.rec", agent.id));
        let report = stand_in_report(dir.path()).await;
        assert_eq!(report["fd5"]["path"], agent_file.display().to_string());
        let summary = salsa_rec::scan(&mut std::fs::File::open(&agent_file).unwrap(), &agent.id)
            .unwrap()
            .unwrap();
        assert_eq!(summary.header.kind, "agent");
        drop(agent);

        // A keys process that refuses the data key: the open fails, with no adapter and no file.
        let refusing = refusing_keys().await;
        let spool2 = dir.path().join("spool2");
        std::fs::create_dir(&spool2).unwrap();
        std::fs::remove_file(dir.path().join("report.json")).unwrap();
        let (certs, plan) = plans(&refusing, &spool2);
        let err = Session::spawn(&supervisor, certs, open(), Some(plan))
            .await
            .err()
            .expect("a refused key fails the open");
        assert_eq!(err, "no recording key today");
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(
            !dir.path().join("report.json").exists(),
            "an adapter started"
        );
        assert_eq!(std::fs::read_dir(&spool2).unwrap().count(), 0);

        // A spool that can't be written: the same, and no temporary file.
        std::fs::set_permissions(&spool2, std::fs::Permissions::from_mode(0o500)).unwrap();
        let (certs, plan) = plans(&keys, &spool2);
        let err = Session::spawn(&supervisor, certs, open(), Some(plan))
            .await
            .err()
            .expect("an unwritable spool fails the open");
        assert!(err.contains("spool2"), "{err}");
        std::fs::set_permissions(&spool2, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(std::fs::read_dir(&spool2).unwrap().count(), 0);
        assert!(
            !dir.path().join("report.json").exists(),
            "an adapter started"
        );
    }

    #[tokio::test]
    async fn agent_sessions_are_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        std::fs::create_dir(&state).unwrap();
        let program = stand_in(dir.path());
        let supervisor = crate::supervisor::in_process(program).await;
        let keys = crate::keys::in_process_at(&state).await;
        let spool = prepare_spool(&state).unwrap();

        let (mut certs, plan) = plans(&keys, &spool);
        certs.kind = CertKind::Agent;
        certs.principal = "sp-0123456789abcdef".into();
        let session = Session::spawn(&supervisor, certs, open_exec(), Some(plan))
            .await
            .unwrap();
        let id = session.id.clone();
        let file = spool.join(format!("{id}.rec"));

        // The header: kind agent, 120 × 40, input false whatever `[recording] input` says, the
        // policy's mode and N, and the owner.
        assert_eq!(mode(&file), 0o600);
        let bytes = std::fs::read(&file).unwrap();
        let summary = salsa_rec::scan(&mut std::io::Cursor::new(&bytes), &id)
            .unwrap()
            .unwrap();
        let h = &summary.header;
        assert_eq!(summary.segments, 0);
        assert_eq!(
            (h.kind.as_str(), h.target.as_str(), h.ssh_user.as_str()),
            ("agent", "dev-ssh", "u")
        );
        assert_eq!(h.principal, "sp-0123456789abcdef");
        assert_eq!((h.cols, h.rows), (120, 40));
        assert_eq!(
            (h.mode.as_str(), h.input, h.freeze_after_s),
            ("fail_closed", false, 7)
        );

        // The adapter: --recording, and fd 5 that file, open for appending, its header written.
        let report = stand_in_report(dir.path()).await;
        assert_eq!(
            report["argv"].as_array().unwrap().last().unwrap(),
            "--recording"
        );
        assert_eq!(report["fd5"]["path"], file.display().to_string());
        assert_eq!(report["fd5"]["append"], true);
        assert_eq!(report["fd5"]["size"], bytes.len());

        // OpenExec carries the recording: the data key the header wraps, and the header's hash.
        let ToAdapter::OpenExec {
            recording: Some(setup),
            ..
        } = first_message(dir.path()).await
        else {
            panic!("OpenExec without a recording");
        };
        assert_eq!(setup.header_sha256, salsa_rec::sha256(&bytes));
        assert_eq!(
            (setup.mode, setup.input, setup.freeze_after_s),
            (salsa_ipc::RecordingMode::FailClosed, false, 7)
        );
        let recording_key = salsa_keys::RecordingKey::open(&state).unwrap();
        let opened = recording_key
            .open_data_key(&id, &h.key.kek, &h.wrapped_key().unwrap())
            .unwrap();
        assert_eq!(setup.key.expose(), opened.as_slice());
        drop(session);

        // A refused key fails the open, with no adapter and no file.
        let spool2 = dir.path().join("spool2");
        std::fs::create_dir(&spool2).unwrap();
        std::fs::remove_file(dir.path().join("report.json")).unwrap();
        let refusing = refusing_keys().await;
        let (certs, plan) = plans(&refusing, &spool2);
        let err = Session::spawn(&supervisor, certs, open_exec(), Some(plan))
            .await
            .err()
            .expect("a refused key fails the open");
        assert_eq!(err, "no recording key today");
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(
            !dir.path().join("report.json").exists(),
            "an adapter started"
        );
        assert_eq!(std::fs::read_dir(&spool2).unwrap().count(), 0);
    }
}
