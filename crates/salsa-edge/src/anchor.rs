//! The anchorer: every [`ANCHOR_EVERY`] it anchors what changed,
//! each recording's newest whole, durable segment and the audit log's head, in a Merkle root signed
//! by control's anchor key (which the keys process holds) and chained to the anchor before.
//!
//! - **Before the edge listens** ([`Anchors::load`]) it reads `<state>/anchors/anchors.jsonl` once:
//!   a final line without `\n` is removed (`anchor log torn line removed`), and any other damage
//!   stops the edge. It keeps the last anchor, and each recording's newest leaf, which playback
//!   checks from the first request ([`Anchors::check`]).
//! - **After it listens** ([`run`]) it resumes each recording after its newest anchored segment,
//!   then ticks: it lists the spool, reads each recording's whole segments written since the last
//!   it saw (checking that each continues the chain, with no key), fdatasyncs each file it read new
//!   segments from, reads the audit head, and when something is new signs an anchor, appends its
//!   line and fdatasyncs the log before any witness hears of it.
//! - **Never in a session's way:** file work runs on the blocking pool, and nothing a session does
//!   waits for anchoring.

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, FileExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use salsa_control::store::now_ms;
use salsa_rec::anchor::{
    Anchor, Chain, ChainError, Hash, Held, Leaf, Line, check_segments, parse_log,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::db::Db;
use crate::keys::Keys;

/// How often the anchorer anchors what changed.
pub(crate) const ANCHOR_EVERY: Duration = Duration::from_secs(5);
/// The anchor log's directory, under the state directory.
pub(crate) const ANCHORS_DIR: &str = "anchors";
/// The anchor log's file name.
pub(crate) const LOG_FILE: &str = "anchors.jsonl";

// The keys process signs only what `salsa_ipc::keys` calls an anchor message; `salsa_rec` builds
// them with its own copies of the constants, since it depends on no other Salsa crate.
const _: () = {
    let (a, b) = (
        salsa_rec::anchor::ANCHOR_MESSAGE_PREFIX,
        salsa_ipc::keys::ANCHOR_MESSAGE_PREFIX,
    );
    let mut i = 0;
    while i < a.len() {
        assert!(a[i] == b[i]);
        i += 1;
    }
    assert!(salsa_rec::anchor::ANCHOR_MESSAGE_LEN == salsa_ipc::keys::ANCHOR_MESSAGE_LEN);
};

/// `<state>/anchors/`.
pub(crate) fn anchors_dir(state_dir: &Path) -> PathBuf {
    state_dir.join(ANCHORS_DIR)
}

/// The anchor log of a state directory: `<state>/anchors/anchors.jsonl`.
pub fn anchor_log_path(state_dir: &Path) -> PathBuf {
    anchors_dir(state_dir).join(LOG_FILE)
}

/// The witnesses' state of a state directory: `<state>/anchors/witnesses.json`.
pub fn witnesses_path(state_dir: &Path) -> PathBuf {
    anchors_dir(state_dir).join(crate::witness::STATE_FILE)
}

/// The anchor log, as the edge holds it: what playback and the witnesses read.
pub(crate) struct Anchors {
    dir: PathBuf,
    /// Each recording's newest leaf.
    newest: RwLock<HashMap<String, Held>>,
    /// Where each anchor's line starts (anchor `seq` at `seq − 1`), then the log's length.
    offsets: Mutex<Vec<u64>>,
    /// The last anchor's `seq`, 0 for none: witnesses watch it.
    last: watch::Sender<u64>,
}

impl std::fmt::Debug for Anchors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Anchors")
            .field("dir", &self.dir)
            .field("last", &*self.last.borrow())
            .finish_non_exhaustive()
    }
}

impl Anchors {
    /// [`Self::new`], then [`Self::load`], as an edge that starts alone does (`take_up`).
    #[cfg(test)]
    pub(crate) fn open(state_dir: &Path) -> Result<Arc<Self>> {
        let anchors = Self::new(state_dir)?;
        anchors.load()?;
        Ok(anchors)
    }

    /// Makes `<state>/anchors/` (0700) when it is missing: an anchor log not read yet, with no
    /// anchor, until [`Self::load`].
    pub(crate) fn new(state_dir: &Path) -> Result<Arc<Self>> {
        let dir = anchors_dir(state_dir);
        if !dir.is_dir() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)
                .map_err(|e| anyhow::anyhow!("creating {}: {e}", dir.display()))?;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        let (tx, _) = watch::channel(0);
        Ok(Arc::new(Self {
            dir,
            newest: RwLock::default(),
            offsets: Mutex::new(vec![0]),
            last: tx,
        }))
    }

    /// Reads the anchor log, applying its rules: a torn final line is removed, and a line
    /// that doesn't parse, or a `seq` or `prev` that doesn't follow, refuses to start. Only the
    /// edge that writes the log may read it so (planned maintenance: an edge that takes over reads
    /// it once the one before has gone).
    pub(crate) fn load(&self) -> Result<()> {
        let path = self.log_path();
        let mut data = match std::fs::read(&path) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => bail!("{}: {e}", path.display()),
        };
        let whole = salsa_rec::anchor::Log::whole_len(&data);
        if whole < data.len() {
            let bytes = data.len() - whole;
            OpenOptions::new()
                .write(true)
                .open(&path)
                .and_then(|f| {
                    f.set_len(whole as u64)?;
                    f.sync_data()
                })
                .map_err(|e| anyhow::anyhow!("{}: removing a torn line: {e}", path.display()))?;
            data.truncate(whole);
            tracing::warn!(bytes, "anchor log torn line removed");
        }
        let log = parse_log(&data).map_err(|e| {
            anyhow::anyhow!(
                "{}: {}: the anchor log is damaged; move it aside to start a new one (salsa anchor \
                 verify says more)",
                path.display(),
                e.located()
            )
        })?;
        let mut offsets = Vec::with_capacity(log.lines.len() + 1);
        let mut at = 0u64;
        offsets.push(0);
        for line in data.split_inclusive(|&b| b == b'\n') {
            at += line.len() as u64;
            offsets.push(at);
        }
        *self.newest.write().unwrap_or_else(|e| e.into_inner()) =
            log.newest_leaves().into_iter().collect();
        *self.offsets.lock().unwrap_or_else(|e| e.into_inner()) = offsets;
        self.last.send_replace(log.last().map_or(0, |a| a.seq));
        Ok(())
    }

    /// The anchor log's path.
    pub(crate) fn log_path(&self) -> PathBuf {
        self.dir.join(LOG_FILE)
    }

    /// The witnesses' state: `witnesses.json` beside the log.
    pub(crate) fn witnesses_path(&self) -> PathBuf {
        self.dir.join(crate::witness::STATE_FILE)
    }

    /// The last anchor's `seq`, 0 for none, and a receiver that hears of each new one.
    pub(crate) fn watch(&self) -> watch::Receiver<u64> {
        self.last.subscribe()
    }

    /// The last anchor's `seq`, 0 for none.
    pub(crate) fn last_seq(&self) -> u64 {
        *self.last.borrow()
    }

    /// Reads the anchor numbered `seq` from the log (blocking): `None` when the log has none.
    pub(crate) fn read(&self, seq: u64) -> std::io::Result<Option<Anchor>> {
        let (start, end) = {
            let offsets = self.offsets.lock().unwrap_or_else(|e| e.into_inner());
            let i = seq as usize;
            if i == 0 || i >= offsets.len() {
                return Ok(None);
            }
            (offsets[i - 1], offsets[i])
        };
        let mut buf = vec![0u8; (end - start) as usize];
        File::open(self.log_path())?.read_exact_at(&mut buf, start)?;
        let text = buf.strip_suffix(b"\n").unwrap_or(&buf);
        match Line::parse(text) {
            Ok(line) if line.anchor.seq == seq => Ok(Some(line.anchor)),
            Ok(line) => Err(std::io::Error::other(format!(
                "the anchor log changed: anchor {} where anchor {seq} was",
                line.anchor.seq
            ))),
            Err(e) => Err(std::io::Error::other(format!("anchor {seq}: {e}"))),
        }
    }

    /// Checks a recording whose whole segments, which the recording's own checks accepted, hash to
    /// `segments` against its newest leaf. Holds no state: a file that is put back
    /// passes again. The error is the failure's message.
    pub(crate) fn check(&self, id: &str, segments: &[Hash]) -> Result<(), String> {
        let held = self
            .newest
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .copied();
        let Some(held) = held else { return Ok(()) };
        check_segments(segments, &[held])
    }

    /// Checks a recording whose whole segments hash to `segments` against every leaf of it in the
    /// log as it is now, as `salsa recording verify` does (blocking: it
    /// reads the log): what the log says of it, or the failure's message; an `Err` when the log
    /// can't be read.
    pub(crate) fn check_every(
        &self,
        id: &str,
        segments: &[Hash],
    ) -> std::io::Result<Result<salsa_rec::anchor::Anchored, String>> {
        let data = match std::fs::read(self.log_path()) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Ok(salsa_rec::anchor::Anchored::default()));
            }
            Err(e) => return Err(e),
        };
        let log = salsa_rec::anchor::parse_log(&data)
            .map_err(|e| std::io::Error::other(format!("the anchor log: {}", e.located())))?;
        Ok(salsa_rec::anchor::check_recording(&log, id, segments))
    }

    /// Records an anchor appended at `start`, its line `len` bytes long.
    fn appended(&self, line: &Line, start: u64, len: u64) {
        {
            let mut offsets = self.offsets.lock().unwrap_or_else(|e| e.into_inner());
            debug_assert_eq!(offsets.last(), Some(&start));
            offsets.push(start + len);
        }
        {
            let mut newest = self.newest.write().unwrap_or_else(|e| e.into_inner());
            for leaf in &line.leaves {
                newest.insert(leaf.recording.clone(), leaf.held(line.anchor.seq));
            }
        }
        self.last.send_replace(line.anchor.seq);
    }
}

/// A recording, as the anchorer reads it.
#[derive(Debug, Default)]
struct Track {
    /// Where reading is; `None` until the header is read, and again after the file changed
    /// under it, so that the next tick reads it from the header.
    chain: Option<Chain>,
    /// The newest whole segment read: its index, hash, and where it ends.
    read: Option<(u64, Hash, u64)>,
    /// The newest segment an anchor holds, and the anchor.
    anchored: Option<(Held, u64)>,
    /// Its `last` segment is anchored: it isn't read again.
    done: bool,
    /// The reason last logged, until it reads well again.
    warned: Option<String>,
}

/// What one recording's read found.
enum Found {
    /// Nothing wrong: new whole segments, if any, are synced.
    Nothing,
    /// Data no anchor holds yet is wrong.
    NotAnchored(String),
    /// Data an anchor holds is gone or different.
    Changed(String),
}

impl Track {
    /// Reads the recording `id` at `path` on from where it was (blocking). A file that can't be
    /// read or synced is this recording's problem alone: it falls back to what is anchored, to be
    /// read again from its header at the next tick.
    fn read_on(&mut self, id: &str, path: &Path) -> Found {
        self.try_read_on(id, path).unwrap_or_else(|e| {
            self.chain = None;
            self.read = None;
            Found::NotAnchored(format!("it can't be read: {e}"))
        })
    }

    fn try_read_on(&mut self, id: &str, path: &Path) -> std::io::Result<Found> {
        let mut file = match File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.chain = None;
                return Ok(Found::Nothing);
            }
            Err(e) => return Err(e),
        };
        let size = file.seek(SeekFrom::End(0))?;
        if let (Some((held, end)), Some(_)) = (&self.anchored, &self.chain)
            && size < *end
        {
            self.chain = None;
            return Ok(Found::Changed(format!(
                "the file is {size} bytes, shorter than segment {} that anchor {} holds",
                held.index, held.anchor
            )));
        }
        if self.chain.is_none() {
            match self.reopen(&mut file, id, size)? {
                Ok(()) => {}
                Err(found) => return Ok(found),
            }
        }
        let chain = self.chain.as_mut().expect("the chain is open");
        if size < chain.pos {
            // Data read but not yet anchored was cut: read it again from the header.
            self.chain = None;
            self.read = None;
            return Ok(Found::NotAnchored(format!(
                "the file is {size} bytes, shorter than what was read"
            )));
        }
        let before = chain.next;
        let mut newest = None;
        let advanced = chain.advance(&mut file, size, |index, hash| {
            newest = Some((index, *hash));
            true
        })?;
        if chain.next > before {
            // What is anchored must survive a crash (F2: a read-only fd syncs the file), so the
            // segments read count only once they are synced.
            file.sync_data()?;
        }
        if let Some((index, hash)) = newest {
            self.read = Some((index, hash, chain.pos));
        }
        match advanced {
            Err(e) => Ok(Found::NotAnchored(e.to_string())),
            Ok(()) => Ok(Found::Nothing),
        }
    }

    /// Reads the header, and, for a recording an anchor holds, every segment through the newest
    /// anchored one, checking it against the anchor.
    fn reopen(
        &mut self,
        file: &mut File,
        id: &str,
        size: u64,
    ) -> std::io::Result<Result<(), Found>> {
        let mut chain = match Chain::open(file, id)? {
            Ok(chain) => chain,
            Err(e) => {
                return Ok(Err(match &self.anchored {
                    Some(_) => Found::Changed(e.to_string()),
                    None => Found::NotAnchored(e.to_string()),
                }));
            }
        };
        self.read = None;
        if let Some((held, _)) = self.anchored {
            let mut at = None;
            let advanced = chain.advance(file, size, |index, hash| {
                if index == held.index {
                    at = Some(*hash);
                }
                index < held.index
            })?;
            let changed = match (advanced, at) {
                (Err(ChainError::Segment(k)), _) => Some(format!(
                    "segment {k} doesn't continue the chain, before segment {} that anchor {} holds",
                    held.index, held.anchor
                )),
                (Err(e), _) => Some(e.to_string()),
                (Ok(()), at) => held.check(at.as_ref()).err(),
            };
            if let Some(reason) = changed {
                return Ok(Err(Found::Changed(reason)));
            }
            self.anchored = Some((held, chain.pos));
            self.read = Some((held.index, held.segment, chain.pos));
            // A recording anchored through its `last` segment before a restart is done too.
            self.done = chain.is_done(held.index);
        }
        self.chain = Some(chain);
        Ok(Ok(()))
    }
}

/// The anchorer's own state, which moves to the blocking pool for each read.
struct Spool {
    dir: PathBuf,
    tracks: HashMap<String, Track>,
}

/// One recording's outcome, logged back on the async side.
type Report = (String, Found);

impl Spool {
    /// Lists the spool and reads each recording that isn't done (blocking).
    fn read(&mut self) -> std::io::Result<Vec<Report>> {
        let mut reports = Vec::new();
        for dirent in std::fs::read_dir(&self.dir)? {
            let dirent = dirent?;
            let name = dirent.file_name();
            let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".rec")) else {
                continue;
            };
            if !salsa_rec::valid_id(id) {
                continue;
            }
            let track = self.tracks.entry(id.to_owned()).or_default();
            if track.done {
                continue;
            }
            let found = track.read_on(id, &dirent.path());
            reports.push((id.to_owned(), found));
        }
        Ok(reports)
    }

    /// Each recording with segments read past what is anchored: its leaf.
    fn leaves(&self) -> Vec<Leaf> {
        self.tracks
            .iter()
            .filter_map(|(id, t)| {
                let (index, segment, _) = t.read?;
                let newer = t.anchored.is_none_or(|(held, _)| index > held.index);
                newer.then(|| Leaf {
                    recording: id.clone(),
                    index,
                    segment,
                })
            })
            .collect()
    }

    /// Marks an anchor's leaves anchored.
    fn anchored(&mut self, line: &Line) {
        for leaf in &line.leaves {
            if let Some(t) = self.tracks.get_mut(&leaf.recording)
                && let Some((index, _, end)) = t.read
                && index == leaf.index
            {
                t.anchored = Some((leaf.held(line.anchor.seq), end));
                t.done = t.chain.as_ref().is_some_and(|c| c.is_done(index));
            }
        }
    }
}

/// The spool as the log leaves it: each recording a leaf names, to be read from its header and
/// checked through its newest anchored segment.
fn fresh_spool(anchors: &Anchors, dir: PathBuf) -> Spool {
    let newest = anchors
        .newest
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let tracks = newest
        .into_iter()
        .map(|(id, held)| {
            let track = Track {
                anchored: Some((held, 0)),
                ..Track::default()
            };
            (id, track)
        })
        .collect();
    Spool { dir, tracks }
}

/// The anchorer: owned by its task.
pub(crate) struct Anchorer {
    anchors: Arc<Anchors>,
    keys: Keys,
    db: Db,
    spool: Option<Spool>,
    last: Option<Anchor>,
    /// The kinds of failure logged since the last anchor made.
    failing: HashSet<&'static str>,
}

/// A failure that makes no anchor this time.
struct Failed(&'static str, String);

impl Anchorer {
    /// The anchorer of the log `anchors` opened, and of the spool in `state_dir`: each recording
    /// a leaf names resumes after its newest anchored segment (blocking: it reads the last anchor).
    pub(crate) fn new(anchors: Arc<Anchors>, state_dir: &Path, keys: Keys, db: Db) -> Result<Self> {
        let last = anchors.read(anchors.last_seq())?;
        let spool = fresh_spool(&anchors, crate::recording::spool_dir(state_dir));
        Ok(Self {
            anchors,
            keys,
            db,
            spool: Some(spool),
            last,
            failing: HashSet::new(),
        })
    }

    /// One tick: reads what changed and, when something is new, makes an anchor. Returns it.
    pub(crate) async fn tick(&mut self) -> Option<Line> {
        let started = Instant::now();
        match self.try_tick().await {
            Ok(None) => None,
            Ok(Some(line)) => {
                if !self.failing.is_empty() {
                    self.failing.clear();
                    tracing::info!("anchoring resumed");
                }
                tracing::debug!(
                    seq = line.anchor.seq,
                    size = line.anchor.size,
                    audit_seq = line.anchor.audit_seq,
                    took_ms = started.elapsed().as_millis() as u64,
                    "anchor made"
                );
                Some(line)
            }
            Err(Failed(kind, error)) => {
                if self.failing.insert(kind) {
                    tracing::warn!(%error, "anchoring failed");
                } else {
                    tracing::debug!(%error, "anchoring failed");
                }
                None
            }
        }
    }

    async fn try_tick(&mut self) -> Result<Option<Line>, Failed> {
        let mut spool = self.spool.take().expect("one tick at a time");
        let dir = spool.dir.clone();
        let read = tokio::task::spawn_blocking(move || {
            let reports = spool.read();
            (spool, reports)
        })
        .await;
        let (spool, reports) = match read {
            Ok(read) => read,
            Err(e) => {
                // The spool's state went with the panic: start again from the log.
                self.spool = Some(fresh_spool(&self.anchors, dir));
                return Err(Failed("read", e.to_string()));
            }
        };
        self.spool = Some(spool);
        let spool = self.spool.as_mut().expect("just put back");
        let reports = reports.map_err(|e| Failed("read", format!("reading the spool: {e}")))?;
        for (id, found) in reports {
            let track = spool.tracks.get_mut(&id).expect("each report has a track");
            let (reason, changed) = match found {
                Found::Nothing => {
                    track.warned = None;
                    continue;
                }
                Found::NotAnchored(reason) => (reason, false),
                Found::Changed(reason) => (reason, true),
            };
            if track.warned.as_deref() == Some(&reason) {
                continue;
            }
            if changed {
                tracing::error!(recording = %id, %reason, "anchored recording changed");
            } else {
                tracing::warn!(recording = %id, %reason, "recording not anchored");
            }
            track.warned = Some(reason);
        }
        let leaves = spool.leaves();
        let (head_seq, head_hash) = self
            .db
            .run(|s| s.audit_head())
            .await
            .map_err(|e| Failed("read", format!("reading the audit log's head: {e:#}")))?;
        let (last_seq, last_hash) = self
            .last
            .as_ref()
            .map_or((0, salsa_rec::anchor::ZERO), |a| {
                (a.audit_seq, a.audit_hash)
            });
        // The audit head never falls: a store put back behind its anchors keeps the anchored head
        // until it catches up, and verification names the difference.
        let (audit_seq, audit_hash) = if head_seq > last_seq {
            (head_seq, head_hash)
        } else {
            (last_seq, last_hash)
        };
        if leaves.is_empty() && audit_seq == last_seq {
            return Ok(None);
        }
        let mut line = Line::unsigned(self.last.as_ref(), now_ms(), leaves, audit_seq, audit_hash);
        let (kid, sig) = self
            .keys
            .sign_anchor(line.anchor.message().to_vec())
            .await
            .map_err(|e| Failed("sign", format!("signing anchor {}: {e}", line.anchor.seq)))?;
        line.anchor.kid = kid;
        line.anchor.sig = sig;
        let path = self.anchors.log_path();
        let text = line.to_line();
        let len = text.len() as u64;
        let start = tokio::task::spawn_blocking(move || append(&path, text.as_bytes()))
            .await
            .map_err(|e| Failed("write", e.to_string()))?
            .map_err(|e| Failed("write", e))?;
        self.anchors.appended(&line, start, len);
        self.spool.as_mut().expect("put back").anchored(&line);
        self.last = Some(line.anchor.clone());
        Ok(Some(line))
    }
}

/// Appends one line to the anchor log or a file witness's file (0600, made when missing) and
/// fdatasyncs it: where it starts. A failed write is cut off again, so that no torn line stays in
/// the middle of the file.
pub(crate) fn append(path: &Path, line: &[u8]) -> Result<u64, String> {
    let shown = path.display();
    let mut file = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("opening {shown}: {e}"))?;
    let start = file
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("{shown}: {e}"))?;
    let written = file.write_all(line).and_then(|()| file.sync_data());
    if let Err(e) = written {
        let _ = file.set_len(start);
        return Err(format!("appending to {shown}: {e}"));
    }
    Ok(start)
}

/// The anchorer's task: the first tick at once (which resumes every recording), then one every
/// [`ANCHOR_EVERY`], until `stop`.
pub(crate) async fn run(mut anchorer: Anchorer, witnesses: usize, stop: CancellationToken) {
    anchorer.tick().await;
    tracing::info!(
        anchors = anchorer.anchors.last_seq(),
        witnesses,
        "anchoring started"
    );
    let mut every = tokio::time::interval(ANCHOR_EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    every.tick().await;
    loop {
        tokio::select! {
            _ = stop.cancelled() => break,
            _ = every.tick() => {}
        }
        anchorer.tick().await;
    }
}

/// Recordings for tests, written segment by segment with `salsa_rec`'s sealer.
#[cfg(test)]
pub(crate) mod testrec {
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use salsa_control::audit::Event;
    use salsa_rec::anchor::{parse_log, verify_log};
    use salsa_rec::{DataKey, Header, HeaderKey, Sealer, SegmentMeta, kind};

    use super::{Anchorer, Anchors, LOG_FILE, anchors_dir};
    use crate::db::Db;
    use crate::keys::Keys;

    pub(crate) struct Env {
        _dir: tempfile::TempDir,
        pub(crate) state: PathBuf,
        pub(crate) spool: PathBuf,
        pub(crate) keys: Keys,
        pub(crate) db: Db,
    }

    pub(crate) async fn env() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        std::fs::create_dir(&state).unwrap();
        let db = Db::open_in(state.clone()).unwrap();
        let spool = crate::recording::prepare_spool(&state).unwrap();
        let keys = crate::keys::in_process_at(&state).await;
        Env {
            _dir: dir,
            state,
            spool,
            keys,
            db,
        }
    }

    impl Env {
        pub(crate) fn anchorer(&self) -> (Arc<Anchors>, Anchorer) {
            let anchors = Anchors::open(&self.state).unwrap();
            let anchorer = Anchorer::new(
                anchors.clone(),
                &self.state,
                self.keys.clone(),
                self.db.clone(),
            )
            .unwrap();
            (anchors, anchorer)
        }

        /// The log, checked by every rule with the anchor key's public key.
        pub(crate) fn verified(&self) -> salsa_rec::anchor::Log {
            let data = std::fs::read(anchors_dir(&self.state).join(LOG_FILE)).unwrap();
            let log = parse_log(&data).unwrap();
            let public = salsa_keys::anchor::public_key(&self.state).unwrap();
            verify_log(&log, &public).unwrap();
            log
        }

        pub(crate) async fn audit(&self, subject: &str) -> u64 {
            let subject = subject.to_owned();
            self.db
                .run(move |s| {
                    s.audit_append(
                        "dev",
                        &subject,
                        &Event::TargetRemoved {
                            reason: None,
                            secrets: Default::default(),
                        },
                        1,
                    )
                })
                .await
                .unwrap()
        }
    }

    /// A recording in a spool: its file, and the sealer of its next segment.
    pub(crate) struct Writer {
        pub(crate) path: PathBuf,
        sealer: Sealer,
        t: u64,
    }

    impl Writer {
        /// A recording of `id` in `spool`, its header written, its data key `key` wrapped as
        /// `kek` and `wrapped` (any bytes for a reader without the key).
        pub(crate) fn new(
            spool: &Path,
            id: &str,
            key: &DataKey,
            kek: &str,
            wrapped: &[u8],
        ) -> Self {
            let header = Header {
                recording: id.into(),
                kind: "terminal".into(),
                target: "dev-ssh".into(),
                ssh_user: "u".into(),
                principal: "dev".into(),
                user: None,
                started_at: "2026-11-06T12:00:00Z".into(),
                cols: 80,
                rows: 24,
                mode: "best_effort".into(),
                input: false,
                freeze_after_s: 30,
                key: HeaderKey {
                    alg: salsa_rec::KEY_ALG.into(),
                    kek: kek.into(),
                    wrapped: salsa_rec::encode_wrapped(wrapped),
                },
            };
            let bytes = header.to_bytes();
            let path = salsa_rec::recording_path(spool, id);
            std::fs::write(&path, &bytes).unwrap();
            Self {
                path,
                sealer: Sealer::new(key, salsa_rec::sha256(&bytes)),
                t: 1000,
            }
        }

        /// One with a test key that no reader opens.
        pub(crate) fn keyless(spool: &Path, id: &str) -> Self {
            let key = DataKey::from_bytes(&[5; 32]).unwrap();
            Self::new(spool, id, &key, "rk-0000000000000000", &[1; 60])
        }

        /// The next segment's bytes, holding the output `text`, without writing them.
        pub(crate) fn seal(&mut self, text: &str, last: bool) -> Vec<u8> {
            let mut plain = Vec::new();
            salsa_rec::encode_record(&mut plain, self.t, kind::OUTPUT, text.as_bytes());
            let mut records = 1;
            if last {
                salsa_rec::encode_record(
                    &mut plain,
                    self.t,
                    kind::EVENT,
                    br#"{"event":"end","reason":"closed"}"#,
                );
                records = 2;
            }
            let meta = SegmentMeta {
                t_first_us: self.t,
                t_last_us: self.t,
                records,
                last,
            };
            self.t += 1000;
            let mut out = Vec::new();
            self.sealer.seal(&plain, meta, &mut out);
            out
        }

        /// Appends `bytes` to the file.
        pub(crate) fn write(&self, bytes: &[u8]) {
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&self.path)
                .unwrap();
            f.write_all(bytes).unwrap();
        }

        /// Seals and appends the next segment.
        pub(crate) fn segment(&mut self, text: &str, last: bool) {
            let bytes = self.seal(text, last);
            self.write(&bytes);
        }
    }
}

#[cfg(test)]
mod tests {

    use super::testrec::{Writer, env};
    use super::*;
    use crate::testlog::Logs;

    const A: &str = "s-aaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "s-bbbbbbbbbbbbbbbbbbbbbbbb";

    fn leaves(line: &Line) -> Vec<(&str, u64)> {
        line.leaves
            .iter()
            .map(|l| (l.recording.as_str(), l.index))
            .collect()
    }

    fn hashes(path: &Path) -> Vec<Hash> {
        let mut file = File::open(path).unwrap();
        let size = file.seek(SeekFrom::End(0)).unwrap();
        let mut chain = Chain::open(&mut file, &path.file_stem().unwrap().to_string_lossy())
            .unwrap()
            .unwrap();
        let mut out = Vec::new();
        chain
            .advance(&mut file, size, |_, h| {
                out.push(*h);
                true
            })
            .unwrap()
            .unwrap();
        out
    }

    #[tokio::test]
    async fn anchorer_anchors_what_changed() {
        let (logs, _guard) = Logs::capture();
        let env = env().await;
        let mut a = Writer::keyless(&env.spool, A);
        a.segment("a0", false);
        a.segment("a1", false);
        let mut b = Writer::keyless(&env.spool, B);
        b.segment("b0", false);
        // A recording with only its header, and a file that isn't a recording's: nothing.
        Writer::keyless(&env.spool, "s-cccccccccccccccccccccccc");
        std::fs::write(env.spool.join("notes.txt"), "x").unwrap();
        let (anchors, mut anchorer) = env.anchorer();

        // The first anchor holds every recording's newest whole segment, and the empty audit log.
        let first = anchorer.tick().await.expect("a first anchor");
        assert_eq!(leaves(&first), [(A, 1), (B, 0)]);
        let a_hashes = hashes(&a.path);
        assert_eq!(first.leaves[0].segment, a_hashes[1]);
        assert_eq!(
            (first.anchor.seq, first.anchor.audit_seq, first.anchor.prev),
            (1, 0, salsa_rec::anchor::ZERO)
        );
        assert_eq!(anchors.last_seq(), 1);
        assert_eq!(anchors.read(1).unwrap().unwrap(), first.anchor);
        let line = std::fs::read_to_string(anchors.log_path()).unwrap();
        assert_eq!(line, first.to_line());
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&anchors.log_path()), 0o600);
        assert_eq!(mode(&anchors_dir(&env.state)), 0o700);
        assert_eq!(logs.count("anchor made"), 1);

        // Nothing new: no anchor.
        assert!(anchorer.tick().await.is_none());

        // New segments: one leaf per recording, at its newest.
        a.segment("a2", false);
        a.segment("a3", false);
        let next = anchorer.tick().await.expect("an anchor of A");
        assert_eq!(leaves(&next), [(A, 3)]);
        assert_eq!(next.anchor.prev, first.anchor.hash());

        // A torn final segment isn't anchored until it is whole.
        let seg = b.seal("b1", false);
        b.write(&seg[..seg.len() - 5]);
        assert!(anchorer.tick().await.is_none());
        b.write(&seg[seg.len() - 5..]);
        let line = anchorer.tick().await.expect("an anchor of B");
        assert_eq!(leaves(&line), [(B, 1)]);

        // An audit entry alone makes an anchor with no leaf.
        let seq = env.audit("x").await;
        let line = anchorer.tick().await.expect("an anchor of the audit log");
        assert!(line.leaves.is_empty());
        assert_eq!((line.anchor.audit_seq, line.anchor.size), (seq, 0));
        assert!(anchorer.tick().await.is_none());

        // A segment that doesn't continue the chain: `recording not anchored`, once; put back,
        // the recording is anchored on.
        let good = a.seal("a4", false);
        let mut bad = good.clone();
        bad[12] ^= 1;
        let len = std::fs::metadata(&a.path).unwrap().len();
        a.write(&bad);
        assert!(anchorer.tick().await.is_none());
        assert!(anchorer.tick().await.is_none());
        let warned = logs.lines("recording not anchored");
        assert_eq!(warned.len(), 1, "{warned:?}");
        assert!(
            warned[0].contains(A) && warned[0].contains("segment 4 doesn't continue the chain")
        );
        std::fs::OpenOptions::new()
            .write(true)
            .open(&a.path)
            .unwrap()
            .set_len(len)
            .unwrap();
        a.write(&good);
        let line = anchorer
            .tick()
            .await
            .expect("an anchor of the put-back recording");
        assert_eq!(leaves(&line), [(A, 4)]);

        // A file that can't be read is its recording's problem alone: the audit entry is
        // anchored meanwhile, and the file, readable again, is anchored on.
        b.segment("b2", false);
        let chmod = |mode| {
            std::fs::set_permissions(&b.path, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        chmod(0o000);
        let seq = env.audit("y").await;
        let line = anchorer.tick().await.expect("an anchor despite B");
        assert!(line.leaves.is_empty());
        assert_eq!(line.anchor.audit_seq, seq);
        assert!(anchorer.tick().await.is_none());
        let warned = logs.lines("recording not anchored");
        assert_eq!(warned.len(), 2, "{warned:?}");
        assert!(warned[1].contains(B) && warned[1].contains("it can't be read"));
        chmod(0o600);
        let line = anchorer
            .tick()
            .await
            .expect("an anchor of B, readable again");
        assert_eq!(leaves(&line), [(B, 2)]);

        // A last segment: the recording is done, and isn't read again.
        a.segment("a5", true);
        let line = anchorer.tick().await.unwrap();
        assert_eq!(leaves(&line), [(A, 5)]);
        a.write(b"after the last segment");
        assert!(anchorer.tick().await.is_none());

        // The log holds by every rule; playback's view is each recording's newest leaf.
        let log = env.verified();
        assert_eq!(log.lines.len(), 8);
        assert_eq!(anchors.check(A, &hashes(&a.path)), Ok(()));
        assert_eq!(logs.count("anchoring failed"), 0);
        assert_eq!(logs.count("anchored recording changed"), 0);
    }

    #[tokio::test]
    async fn anchorer_resumes_from_its_log() {
        let (logs, _guard) = Logs::capture();
        let env = env().await;
        let mut a = Writer::keyless(&env.spool, A);
        a.segment("a0", false);
        a.segment("a1", false);
        let mut b = Writer::keyless(&env.spool, B);
        b.segment("b0", false);
        let (_, mut anchorer) = env.anchorer();
        let first = anchorer.tick().await.unwrap();
        drop(anchorer);

        // A restart continues seq and prev, and resumes each recording after its anchored
        // segment.
        a.segment("a2", false);
        let (anchors, mut anchorer) = env.anchorer();
        assert_eq!(anchors.last_seq(), 1);
        let line = anchorer.tick().await.unwrap();
        assert_eq!(
            (line.anchor.seq, line.anchor.prev),
            (2, first.anchor.hash())
        );
        assert_eq!(leaves(&line), [(A, 2)]);
        env.verified();
        drop(anchorer);

        // A torn final line, as a crash leaves, is removed at start.
        let path = anchors.log_path();
        let whole = std::fs::read(&path).unwrap();
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        f.write_all(br#"{"anchor":{"v":1,"seq":3"#).unwrap();
        drop(f);
        let (anchors, mut anchorer) = env.anchorer();
        assert_eq!(std::fs::read(&path).unwrap(), whole);
        let torn = logs.lines("anchor log torn line removed");
        assert_eq!(torn.len(), 1);
        assert!(torn[0].contains("bytes=24"), "{torn:?}");
        b.segment("b1", false);
        let line = anchorer.tick().await.unwrap();
        assert_eq!(line.anchor.seq, 3);
        env.verified();
        assert_eq!(anchors.last_seq(), 3);
        drop(anchorer);

        // A damaged line refuses to start, naming the file and the anchor.
        let good = std::fs::read(&path).unwrap();
        let mut lines: Vec<serde_json::Value> = good
            .split(|&c| c == b'\n')
            .filter(|l| !l.is_empty())
            .map(|l| serde_json::from_slice(l).unwrap())
            .collect();
        lines[0]["anchor"]["time_ms"] = serde_json::json!(1);
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(&path, text).unwrap();
        let err = format!("{:#}", Anchors::open(&env.state).unwrap_err());
        assert_eq!(
            err,
            format!(
                "{}: anchor 2: prev isn't anchor 1's hash: the anchor log is damaged; move it \
                 aside to start a new one (salsa anchor verify says more)",
                path.display()
            )
        );
        std::fs::write(&path, b"{\"anchor\":\n").unwrap();
        let err = format!("{:#}", Anchors::open(&env.state).unwrap_err());
        assert!(err.contains("anchors.jsonl: line 1: "), "{err}");
        assert!(err.ends_with("the anchor log is damaged; move it aside to start a new one (salsa anchor verify says more)"));
        std::fs::write(&path, &good).unwrap();

        // A recording cut after its anchor: `anchored recording changed` at start, once; and
        // one rewritten.
        let a_file = std::fs::read(&a.path).unwrap();
        let b_file = std::fs::read(&b.path).unwrap();
        let cut_to = a_file.len() - 10;
        std::fs::write(&a.path, &a_file[..cut_to]).unwrap();
        let mut rewritten = b_file.clone();
        let n = rewritten.len();
        rewritten[n - 1] ^= 1;
        std::fs::write(&b.path, &rewritten).unwrap();
        let (_, mut anchorer) = env.anchorer();
        assert!(anchorer.tick().await.is_none());
        assert!(anchorer.tick().await.is_none());
        let changed = logs.lines("anchored recording changed");
        assert_eq!(changed.len(), 2, "{changed:?}");
        let of = |id: &str| changed.iter().find(|l| l.contains(id)).unwrap().clone();
        assert!(
            of(A).contains("the recording ends before segment 2, which anchor 2 holds"),
            "{changed:?}"
        );
        assert!(of(A).contains("ERROR"), "{changed:?}");
        assert!(
            of(B).contains("segment 1 isn't the one anchor 3 holds"),
            "{changed:?}"
        );

        // Put back, both are anchored on, and nothing is logged again.
        std::fs::write(&a.path, &a_file).unwrap();
        std::fs::write(&b.path, &b_file).unwrap();
        a.segment("a3", false);
        let line = anchorer.tick().await.unwrap();
        assert_eq!(leaves(&line), [(A, 3)]);
        assert_eq!(logs.count("anchored recording changed"), 2);
        env.verified();

        // While running, a file cut shorter than what is anchored is named too.
        std::fs::write(&a.path, &a_file[..cut_to]).unwrap();
        assert!(anchorer.tick().await.is_none());
        assert_eq!(logs.count("anchored recording changed"), 3);
    }
}
