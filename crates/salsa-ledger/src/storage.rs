//! Recordings leave the node (`design/security.md` §8): with `[storage]`,
//! every recording in the spool and the anchor log go to an S3-compatible bucket, each object
//! under Object Lock in compliance mode for `[storage] retain` ([`crate::s3`]), so that what a
//! root attacker on the node can delete is bounded by how far the upload is behind.
//!
//! - **Objects:** a recording goes in parts, each a run of its file's bytes that ends at a whole
//!   segment: `PREFIX/recordings/ID/OFFSET`, `OFFSET` the part's first byte in the file, 20
//!   digits, so that the parts in key order are the file. The anchor log goes the same way, in
//!   whole lines: `PREFIX/anchors/OFFSET`. A recording thus leaves with what proves it: its chain
//!   of segments, and the signed anchors that hold them.
//! - **When:** the uploader looks every [`TICK`]. A privileged session's recording (`[recording]
//!   mode = "fail_closed"`, as its header says) goes at each look, so it is at most a look and an
//!   upload behind, well within [`PRIVILEGED_LAG`]. Any other goes when [`PART_BYTES`] of it
//!   wait, when the oldest of what waits was seen [`MAX_AGE`] ago, or when its last segment is
//!   whole. The anchor log's new lines go at most every [`ANCHORS_MIN_AGE`] while a privileged
//!   recording is open or a part went up in the last [`MAX_AGE`], and otherwise after [`MAX_AGE`].
//!   A part is at most [`PART_BYTES`] (at least one segment), so the objects of a long backlog
//!   are 62 to 64 MiB. Privileged recordings' parts go first at each look; a look that they kept
//!   busy for longer than a tick still sends one part of another recording, and the anchor log's.
//! - **Outages:** nothing a session does waits for the bucket (`design/reliability-and-scale.md`
//!   §2: sessions continue, spooling locally). The spool keeps every recording, so what the bucket
//!   hasn't taken waits there; a failure is tried again after 1 s, 2, 4, … up to [`RETRY_MAX`],
//!   logged once as `recording upload failing` and once as `recording upload resumed`.
//! - **The bucket must have Object Lock:** the uploader reads the bucket's setting before its
//!   first upload, and uploads nothing while it is off (the error says so).
//! - **The bucket says how far the upload has got, not the node:** before the first part of a
//!   recording (or of the anchor log) goes in a run, and again after any put that failed, the
//!   uploader lists what the bucket holds of it and goes on from the end of the parts that run on
//!   from byte 0, each one's first version ([`parts_of`], as [`fetch`] reads them). So a state
//!   that is lost, stale (a crash between a put and the state's write) or another prefix's never
//!   sends a part again from an offset the bucket is past, which would cut the copy a fetch
//!   reads. Each put is conditional too ([`crate::s3::Bucket::put_locked`]): a key that holds an
//!   object is refused and the bucket asked again, so the uploader never writes a second version
//!   over a part of its own.
//! - **State:** `<state>/anchors/storage.json` holds the bucket, how much of the anchor log and
//!   of each recording not yet whole there the bucket holds (one that left the spool too), and
//!   the latest failure, rewritten after each upload and each failed look; it is what `salsa
//!   recording uploads` shows. `<state>/anchors/storage-done` lists, a line each, the recordings
//!   the bucket holds whole: those a start doesn't ask the bucket about. A start with another
//!   bucket or prefix forgets both, and finds in the bucket what it holds under the new one.
//! - **Files** are read on the blocking pool, as the anchorer reads them.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use salsa_control::store::now_ms;
use salsa_rec::anchor::Chain;
use serde_json::{Value, json};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::s3::{self, Bucket};
use salsa_config::config::Storage;

/// How often the uploader looks at the spool.
pub const TICK: Duration = Duration::from_secs(2);
/// The most a privileged session's recording is behind (`design/security.md` §8).
pub const PRIVILEGED_LAG: Duration = Duration::from_secs(10);
/// What of another recording waits before it goes, and the largest part.
pub const PART_BYTES: u64 = 64 * 1024 * 1024;
/// The longest the oldest waiting segment of another recording waits.
pub const MAX_AGE: Duration = Duration::from_secs(300);
/// The anchor log's new lines go at most this often.
pub const ANCHORS_MIN_AGE: Duration = Duration::from_secs(10);
/// The first wait before a failure is tried again, and the longest.
pub const RETRY_MIN: Duration = Duration::from_secs(1);
pub const RETRY_MAX: Duration = Duration::from_secs(30);
/// The uploader's state, in `anchors/`.
pub const STATE_FILE: &str = "storage.json";
/// The recordings the bucket holds whole, in `anchors/`.
pub const DONE_FILE: &str = "storage-done";
/// The header's `mode` of a privileged session's recording.
const PRIVILEGED_MODE: &str = "fail_closed";

/// The uploader's timing, which tests shrink.
#[derive(Clone, Copy, Debug)]
pub struct Cadence {
    pub tick: Duration,
    pub part_bytes: u64,
    pub max_age: Duration,
    pub anchors_min_age: Duration,
}

impl Default for Cadence {
    fn default() -> Self {
        Self {
            tick: TICK,
            part_bytes: PART_BYTES,
            max_age: MAX_AGE,
            anchors_min_age: ANCHORS_MIN_AGE,
        }
    }
}

/// A recording part's key: `PREFIX/recordings/ID/OFFSET`.
pub fn recording_key(prefix: &str, id: &str, offset: u64) -> String {
    format!("{prefix}recordings/{id}/{offset:020}")
}

/// An anchor log part's key: `PREFIX/anchors/OFFSET`.
pub fn anchors_key(prefix: &str, offset: u64) -> String {
    format!("{prefix}anchors/{offset:020}")
}

/// Whether a recording's waiting bytes go now: `pending` bytes of whole segments, the oldest
/// seen `age` ago.
pub fn due(privileged: bool, last_whole: bool, pending: u64, age: Duration, c: &Cadence) -> bool {
    pending > 0 && (privileged || last_whole || pending >= c.part_bytes || age >= c.max_age)
}

/// Where the next part ends, given the ends of the whole segments past `from` (ascending): the
/// last within `part_bytes` of `from`, or the first.
pub fn part_end(ends: impl IntoIterator<Item = u64>, from: u64, part_bytes: u64) -> Option<u64> {
    let mut out = None;
    for end in ends {
        if end <= from {
            continue;
        }
        if out.is_some() && end - from > part_bytes {
            break;
        }
        out = Some(end);
    }
    out
}

/// A recording the uploader follows.
struct Followed {
    path: PathBuf,
    privileged: bool,
    chain: Chain,
    /// The ends of the whole segments past `uploaded`, each with when it was seen.
    ends: VecDeque<(u64, Instant)>,
    /// How much of it the bucket holds: what the bucket said once `synced`, and until then what
    /// the last run noted.
    uploaded: u64,
    /// The bucket was asked what it holds of it, in this run and since a put of it last failed.
    /// No part goes before that.
    synced: bool,
    /// `uploaded` is 0 or the end of one of its segments, as far as the chain has read.
    aligned: bool,
    /// The next look reads the chain again from the header: `uploaded` moved to where no
    /// segment the chain kept ends.
    rewind: bool,
    /// The puts in a row that the bucket refused because their key holds an object.
    refused: u32,
    /// Why it can't be uploaded on: it stopped there.
    error: Option<String>,
}

impl Followed {
    /// Its last segment is whole and in the bucket.
    fn done(&self) -> bool {
        self.synced && self.chain.last && self.uploaded == self.chain.pos
    }

    /// The bucket holds its first `end` bytes.
    fn sync(&mut self, end: u64) {
        self.synced = true;
        if end == self.uploaded {
            return;
        }
        self.uploaded = end;
        if self.ends.iter().any(|(e, _)| *e == end) {
            while self.ends.front().is_some_and(|(e, _)| *e <= end) {
                self.ends.pop_front();
            }
            self.aligned = true;
        } else {
            self.rewind = true;
        }
    }
}

/// A recording that isn't followed: what the last run noted of it, or what it was when it left
/// the spool.
struct Resume {
    uploaded: u64,
    whole: u64,
}

/// A chain that has read nothing: a recording whose header can't be read on from.
fn no_chain() -> Chain {
    Chain {
        pos: 0,
        next: 0,
        prev: [0; 32],
        last: false,
    }
}

/// What the uploader keeps between looks.
struct Inner {
    followed: BTreeMap<String, Followed>,
    /// The recordings not whole in the bucket that aren't followed: the last run's, until the
    /// first look, and those that left the spool, until each is back.
    resume: HashMap<String, Resume>,
    done: HashSet<String>,
    /// How much of the anchor log the bucket holds (as a recording's `uploaded` and `synced`),
    /// and when its first waiting line was seen.
    anchors: u64,
    anchors_synced: bool,
    anchors_refused: u32,
    /// Why the anchor log can't be uploaded on.
    anchors_error: Option<String>,
    anchors_since: Option<Instant>,
    /// Where the anchor log's whole lines end, as far as it has been read.
    anchors_whole: u64,
    object_lock: Option<bool>,
    error: Option<String>,
    failing_since_ms: Option<u64>,
    last_upload_ms: Option<u64>,
    last_part: Option<Instant>,
}

/// The uploader: what `[storage]` names, and where it has got to.
pub struct Uploader {
    config: Storage,
    bucket: Bucket,
    spool: PathBuf,
    anchor_log: PathBuf,
    state_path: PathBuf,
    done_path: PathBuf,
    cadence: Cadence,
    inner: Mutex<Inner>,
}

/// The bucket `config` names, with its secret and `ca_file` (read now).
pub fn bucket(config: &Storage, version: &str) -> Result<Bucket> {
    let roots = match &config.ca_file {
        None => Vec::new(),
        Some(path) => {
            salsa_control::oidc::read_roots(path, "[storage] ca_file").map_err(|e| anyhow!(e))?
        }
    };
    let secret = config
        .secret
        .as_ref()
        .context("[storage] has no secret access key")?;
    Bucket::new(
        &config.bucket_url,
        &config.region,
        s3::Credentials {
            access_key_id: config.access_key_id.clone(),
            secret: Zeroizing::new(secret.expose().to_vec()),
        },
        &roots,
        version,
    )
    .map_err(|e| anyhow!("[storage]: {e:#}"))
}

/// What a look found.
struct Looked {
    /// The recordings the bucket must be asked about before a part of theirs goes, privileged
    /// ones first.
    unsynced: Vec<(String, bool)>,
    /// The anchor log is such too.
    anchors_unsynced: bool,
    /// The parts due now, privileged recordings' first, then the longest waiting.
    parts: Vec<Part>,
    /// The anchor log's part due now.
    anchors: Option<Part>,
}

/// One upload the next look makes: a recording's part, or the anchor log's.
struct Part {
    /// The recording, `None` for the anchor log.
    id: Option<String>,
    path: PathBuf,
    from: u64,
    to: u64,
    privileged: bool,
}

impl Uploader {
    /// [`Self::new`], then [`Self::resume`], as an edge that starts alone does (`take_up`).
    #[cfg(any(test, feature = "test-support"))]
    pub fn open(
        config: &Storage,
        state_dir: &Path,
        version: &str,
        cadence: Cadence,
    ) -> Result<Arc<Self>> {
        let up = Self::new(config, state_dir, version, cadence)?;
        up.resume();
        Ok(up)
    }

    /// Reads `ca_file` (a bad one refuses to start). The state the last run left is read at
    /// [`Self::resume`].
    pub fn new(
        config: &Storage,
        state_dir: &Path,
        version: &str,
        cadence: Cadence,
    ) -> Result<Arc<Self>> {
        let bucket = bucket(config, version)?;
        let dir = crate::anchor::anchors_dir(state_dir);
        let inner = Inner {
            followed: BTreeMap::new(),
            resume: HashMap::new(),
            done: HashSet::new(),
            anchors: 0,
            anchors_synced: false,
            anchors_refused: 0,
            anchors_error: None,
            anchors_since: None,
            anchors_whole: 0,
            object_lock: None,
            error: None,
            failing_since_ms: None,
            last_upload_ms: None,
            last_part: None,
        };
        Ok(Arc::new(Self {
            config: config.clone(),
            bucket,
            spool: crate::spool::spool_dir(state_dir),
            anchor_log: crate::anchor::anchor_log_path(state_dir),
            state_path: dir.join(STATE_FILE),
            done_path: dir.join(DONE_FILE),
            cadence,
            inner: Mutex::new(inner),
        }))
    }

    /// Reads the state the last run left, when it was of the same bucket and prefix.
    pub fn resume(&self) {
        let (config, state_path, done_path) = (&self.config, &self.state_path, &self.done_path);
        let saved: Option<Value> = std::fs::read(state_path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        let same = saved.as_ref().is_some_and(|s| {
            s["bucket"] == config.bucket_url.as_str() && s["prefix"] == config.prefix.as_str()
        });
        if let (true, Some(s)) = (same, &saved) {
            let mut inner = self.lock();
            inner.anchors = s["anchors_uploaded"].as_u64().unwrap_or(0);
            inner.last_upload_ms = s["last_upload_ms"].as_u64();
            if let Some(map) = s["recordings"].as_object() {
                for (id, r) in map {
                    let uploaded = r["uploaded"].as_u64().unwrap_or(0);
                    let whole = r["whole"].as_u64().unwrap_or(uploaded);
                    inner.resume.insert(id.clone(), Resume { uploaded, whole });
                }
            }
            if let Ok(text) = std::fs::read_to_string(done_path) {
                inner.done = text
                    .lines()
                    .filter(|l| salsa_rec::valid_id(l))
                    .map(str::to_owned)
                    .collect();
            }
        } else if saved.is_some() || done_path.exists() {
            tracing::info!(
                bucket = config.bucket_url.as_str(),
                prefix = config.prefix,
                "recording upload: [storage] names another bucket or prefix, and goes on from \
                 what that one holds"
            );
            let _ = std::fs::remove_file(done_path);
        }
    }

    /// Starts the upload task, until `stop`.
    pub fn start(self: &Arc<Self>, stop: CancellationToken) {
        tokio::spawn(run(self.clone(), stop));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Lists the spool and reads on through each followed recording's new whole segments, and
    /// finds the anchor log's whole lines: what is due now, of what the bucket was asked about.
    fn look(&self, now: Instant) -> Result<Looked> {
        // The names alone: a recording's header is read once, when it is first followed.
        let mut ids = Vec::new();
        for dirent in std::fs::read_dir(&self.spool)
            .with_context(|| format!("listing {}", self.spool.display()))?
        {
            let name = dirent?.file_name();
            if let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".rec"))
                && salsa_rec::valid_id(id)
            {
                ids.push(id.to_owned());
            }
        }
        let mut inner = self.lock();
        let inner = &mut *inner;
        let present: HashSet<&str> = ids.iter().map(String::as_str).collect();
        // One that left the spool keeps what the bucket holds of it, should it come back.
        let gone: Vec<String> = inner
            .followed
            .keys()
            .filter(|id| !present.contains(id.as_str()))
            .cloned()
            .collect();
        for id in gone {
            if let Some(f) = inner.followed.remove(&id) {
                let (uploaded, whole) = (f.uploaded, f.chain.pos.max(f.uploaded));
                inner.resume.insert(id, Resume { uploaded, whole });
            }
        }
        for id in &ids {
            if inner.done.contains(id) {
                continue;
            }
            let path = salsa_rec::recording_path(&self.spool, id);
            if !inner.followed.contains_key(id) {
                let mut file = match File::open(&path) {
                    Ok(f) => f,
                    Err(_) => continue,
                };
                let Ok(header) = salsa_rec::read_header(&mut file, id)? else {
                    continue;
                };
                // What the last run noted, until the bucket says what it holds.
                let uploaded = inner.resume.remove(id).map_or(0, |r| r.uploaded);
                inner.followed.insert(
                    id.clone(),
                    Followed {
                        path: path.clone(),
                        privileged: header.mode == PRIVILEGED_MODE,
                        chain: no_chain(),
                        ends: VecDeque::new(),
                        uploaded,
                        synced: false,
                        aligned: false,
                        rewind: true,
                        refused: 0,
                        error: None,
                    },
                );
            }
            let f = inner.followed.get_mut(id).expect("followed");
            let Ok(mut file) = File::open(&f.path) else {
                continue;
            };
            if f.rewind {
                (f.chain, f.error) = match Chain::open(&mut file, id)? {
                    Ok(chain) => (chain, None),
                    Err(e) => (no_chain(), Some(e.to_string())),
                };
                f.ends.clear();
                f.aligned = f.uploaded == 0;
                f.rewind = false;
            }
            if f.error.is_some() {
                continue;
            }
            let size = file.seek(SeekFrom::End(0))?;
            while !f.chain.last {
                let before = f.chain.next;
                if let Err(e) = f.chain.advance(&mut file, size, |_, _| false)? {
                    f.error = Some(e.to_string());
                    break;
                }
                if f.chain.next == before {
                    break;
                }
                f.aligned |= f.chain.pos == f.uploaded;
                if f.chain.pos > f.uploaded {
                    f.ends.push_back((f.chain.pos, now));
                }
            }
            // What the bucket holds must end at one of the file's segments: the uploader's
            // parts do. (Until the bucket is asked, `uploaded` is only what was noted.)
            if !f.synced || f.error.is_some() {
                continue;
            }
            if f.chain.pos < f.uploaded {
                f.error = Some(format!(
                    "its file's whole segments end at byte {}, before the {} the bucket holds",
                    f.chain.pos, f.uploaded
                ));
            } else if !f.aligned {
                f.error = Some(format!(
                    "the bucket holds its first {} bytes, which don't end at one of its segments",
                    f.uploaded
                ));
                f.ends.clear();
            }
        }
        // One whose last part went up before a crash, and wasn't noted done.
        let finished: Vec<String> = inner
            .followed
            .iter()
            .filter(|(_, f)| f.done())
            .map(|(id, _)| id.clone())
            .collect();
        for id in finished {
            self.mark_done(inner, &id)?;
        }
        let mut parts = Vec::new();
        let mut unsynced = Vec::new();
        let mut privileged_open = false;
        for (id, f) in &inner.followed {
            if f.privileged && !f.done() {
                privileged_open = true;
            }
            if !f.synced {
                unsynced.push((id.clone(), f.privileged));
                continue;
            }
            if f.error.is_some() && f.ends.is_empty() {
                continue;
            }
            let pending = f.ends.back().map_or(0, |(e, _)| e - f.uploaded);
            let age = f.ends.front().map_or(Duration::ZERO, |(_, t)| now - *t);
            if !due(f.privileged, f.chain.last, pending, age, &self.cadence) {
                continue;
            }
            let to = part_end(
                f.ends.iter().map(|(e, _)| *e),
                f.uploaded,
                self.cadence.part_bytes,
            )
            .expect("pending bytes end at a segment");
            parts.push((
                !f.privileged,
                f.ends.front().map(|(_, t)| *t),
                Part {
                    id: Some(id.clone()),
                    path: f.path.clone(),
                    from: f.uploaded,
                    to,
                    privileged: f.privileged,
                },
            ));
        }
        // Privileged recordings first, then the longest waiting.
        parts.sort_by_key(|a| (a.0, a.1));
        let parts = parts.into_iter().map(|(_, _, p)| p).collect();
        unsynced.sort_by_key(|(_, privileged)| !privileged);
        // The anchor log's whole lines, once the bucket said how much of it it holds: that must
        // be whole lines of this log.
        let fits = match (inner.anchors_synced, File::open(&self.anchor_log)) {
            (false, _) => None,
            (true, Err(_)) => (inner.anchors > 0).then(|| Err(0)),
            (true, Ok(mut file)) => {
                let size = file.seek(SeekFrom::End(0))?;
                let mut before = *b"\n";
                if (1..=size).contains(&inner.anchors) {
                    file.seek(SeekFrom::Start(inner.anchors - 1))?;
                    file.read_exact(&mut before)?;
                }
                Some(if size < inner.anchors || before != *b"\n" {
                    Err(size)
                } else {
                    Ok((file, size))
                })
            }
        };
        let anchors = match fits {
            None => None,
            Some(Err(size)) => {
                let error = format!(
                    "the bucket holds {} bytes of an anchor log under this prefix, which aren't \
                     the first lines of this host's ({size} bytes): another host's or an earlier \
                     log's upload is there, so give this one a [storage] prefix of its own",
                    inner.anchors
                );
                if inner.anchors_error.as_ref() != Some(&error) {
                    tracing::warn!(error, "the anchor log isn't uploaded");
                    inner.anchors_error = Some(error);
                }
                None
            }
            Some(Ok((mut file, size))) => {
                inner.anchors_error = None;
                // Only the bytes after the last whole line found are read for the next.
                inner.anchors_whole = inner.anchors_whole.clamp(inner.anchors, size);
                let mut at = inner.anchors_whole;
                let mut buf = vec![0; 1 << 20];
                while at < size {
                    let n = (size - at).min(buf.len() as u64) as usize;
                    file.seek(SeekFrom::Start(at))?;
                    file.read_exact(&mut buf[..n])?;
                    if let Some(i) = buf[..n].iter().rposition(|b| *b == b'\n') {
                        inner.anchors_whole = at + i as u64 + 1;
                    }
                    at += n as u64;
                }
                let from = inner.anchors;
                match (inner.anchors_whole > from).then_some(inner.anchors_whole) {
                    None => {
                        inner.anchors_since = None;
                        None
                    }
                    Some(whole) => {
                        let since = *inner.anchors_since.get_or_insert(now);
                        let age = now - since;
                        let busy = privileged_open
                            || inner
                                .last_part
                                .is_some_and(|t| now - t < self.cadence.max_age);
                        let go = age >= self.cadence.max_age
                            || (busy && age >= self.cadence.anchors_min_age);
                        go.then(|| Part {
                            id: None,
                            path: self.anchor_log.clone(),
                            from,
                            to: whole.min(from + self.cadence.part_bytes),
                            privileged: false,
                        })
                    }
                }
            }
        };
        Ok(Looked {
            unsynced,
            anchors_unsynced: !inner.anchors_synced,
            parts,
            anchors,
        })
    }

    /// [`Self::look`], on the blocking pool.
    async fn looked(self: &Arc<Self>, now: Instant) -> Result<Looked, String> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || me.look(now))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("{e:#}"))
    }

    /// Asks the bucket how much it holds of the recording `id` (the anchor log, with `None`):
    /// the upload goes on from there, whatever was noted here.
    async fn sync(&self, id: Option<&str>) -> Result<(), String> {
        let dir = match id {
            Some(id) => recording_dir(&self.config.prefix, id),
            None => anchors_dir(&self.config.prefix),
        };
        let held = parts_of(&self.bucket, &dir)
            .await
            .map_err(|e| format!("listing what the bucket holds under {dir}: {e}"))?;
        let mut inner = self.lock();
        let noted = match id {
            None => {
                let noted = inner.anchors;
                if noted != held.end {
                    inner.anchors = held.end;
                    inner.anchors_since = None;
                }
                inner.anchors_synced = true;
                noted
            }
            Some(id) => {
                let Some(f) = inner.followed.get_mut(id) else {
                    return Ok(());
                };
                let noted = f.uploaded;
                f.sync(held.end);
                noted
            }
        };
        if noted != held.end {
            tracing::info!(
                under = dir,
                holds = held.end,
                noted,
                "recording upload goes on from what the bucket holds, not from what was noted"
            );
        }
        Ok(())
    }

    /// Reads a part's bytes. An anchor log part, cut at [`Cadence::part_bytes`], ends at its
    /// last whole line, and `to` with it.
    fn read(part: &mut Part) -> Result<Vec<u8>> {
        let mut file = File::open(&part.path)?;
        file.seek(SeekFrom::Start(part.from))?;
        let mut buf = vec![0; (part.to - part.from) as usize];
        file.read_exact(&mut buf)?;
        if part.id.is_none()
            && let Some(i) = buf.iter().rposition(|b| *b == b'\n')
        {
            buf.truncate(i + 1);
            part.to = part.from + buf.len() as u64;
        }
        Ok(buf)
    }

    /// Notes that `part` is in the bucket.
    fn uploaded(&self, part: &Part, now: Instant) -> Result<()> {
        let mut inner = self.lock();
        inner.last_upload_ms = Some(now_ms());
        match &part.id {
            None => {
                inner.anchors = part.to;
                inner.anchors_refused = 0;
                inner.anchors_since = None;
            }
            Some(id) => {
                inner.last_part = Some(now);
                let Some(f) = inner.followed.get_mut(id) else {
                    return Ok(());
                };
                f.uploaded = part.to;
                f.refused = 0;
                while f.ends.front().is_some_and(|(e, _)| *e <= part.to) {
                    f.ends.pop_front();
                }
                if f.done() {
                    self.mark_done(&mut inner, id)?;
                }
            }
        }
        Ok(())
    }

    /// Notes that the bucket holds the recording `id` whole: a line in `storage-done`, and it is
    /// followed no more.
    fn mark_done(&self, inner: &mut Inner, id: &str) -> Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(&self.done_path)
            .with_context(|| format!("opening {}", self.done_path.display()))?;
        file.write_all(format!("{id}\n").as_bytes())?;
        file.sync_data()?;
        inner.followed.remove(id);
        inner.done.insert(id.to_owned());
        Ok(())
    }

    /// `storage.json`'s value now.
    fn state(&self) -> Value {
        let inner = self.lock();
        let mut recordings: serde_json::Map<String, Value> = inner
            .followed
            .iter()
            .map(|(id, f)| {
                (
                    id.clone(),
                    json!({"uploaded": f.uploaded, "whole": f.chain.pos.max(f.uploaded), "error": f.error}),
                )
            })
            .collect();
        // Those not followed are kept: a failed look, or a recording out of the spool, loses
        // nothing of what was noted.
        for (id, r) in &inner.resume {
            recordings.insert(
                id.clone(),
                json!({"uploaded": r.uploaded, "whole": r.whole, "error": null, "away": true}),
            );
        }
        json!({
            "bucket": self.config.bucket_url.as_str(),
            "prefix": self.config.prefix,
            "object_lock": inner.object_lock,
            "anchors_uploaded": inner.anchors,
            "anchors_error": inner.anchors_error,
            "recordings": recordings,
            "done": inner.done.len(),
            "error": inner.error,
            "failing_since_ms": inner.failing_since_ms,
            "last_upload_ms": inner.last_upload_ms,
        })
    }

    /// Rewrites `storage.json`. A failed write is logged: the file reports, and a start resends
    /// from the old one.
    fn save(&self) {
        let text = format!("{}\n", self.state());
        if let Err(e) = crate::tls::write_atomically(&self.state_path, text.as_bytes(), 0o600) {
            tracing::warn!(error = %format!("{e:#}"), "writing the upload state failed");
        }
    }

    /// One look: the bucket is asked about what it wasn't yet, and every part due goes,
    /// privileged recordings' first, then the others' while the look is younger than a tick (one
    /// of them at least), then the anchor log's. Stops at the first failure. `true` when
    /// recordings are left that the bucket wasn't asked about: the next look doesn't wait.
    async fn once(self: &Arc<Self>) -> Result<bool, String> {
        // The spool first, bucket or none: what waits is in the state through an outage.
        let start = Instant::now();
        let mut looked = self.looked(start).await?;
        if self.lock().object_lock != Some(true) {
            let on = self
                .bucket
                .object_lock()
                .await
                .map_err(|e| format!("reading the bucket's Object Lock setting: {e}"));
            self.lock().object_lock = on.as_ref().ok().copied();
            match on? {
                true => tracing::info!(
                    bucket = self.config.bucket_url.as_str(),
                    "recording upload: the bucket has Object Lock"
                ),
                false => {
                    return Err(
                        "the bucket has no Object Lock: make it with Object Lock enabled, so \
                         that what goes there can't be deleted or changed"
                            .into(),
                    );
                }
            }
        }
        let mut left = looked.unsynced.len();
        if left > 0 || looked.anchors_unsynced {
            // Privileged recordings first; the others while the look is young, as their parts.
            let mut others = 0;
            for (id, privileged) in &looked.unsynced {
                if !privileged {
                    if others > 0 && start.elapsed() > self.cadence.tick {
                        break;
                    }
                    others += 1;
                }
                self.sync(Some(id)).await?;
                left -= 1;
            }
            if looked.anchors_unsynced {
                self.sync(None).await?;
            }
            looked = self.looked(start).await?;
            let me = self.clone();
            let _ = tokio::task::spawn_blocking(move || me.save()).await;
        }
        let mut others = 0;
        for part in looked.parts {
            // Another recording's backlog yields to the next look, where a privileged one's
            // waiting part goes first; but one part of it goes at every look, or privileged
            // recordings whose uploads take a look or longer would hold it back for good.
            if !part.privileged {
                if others > 0 && start.elapsed() > self.cadence.tick {
                    break;
                }
                others += 1;
            }
            self.put(part).await?;
        }
        // The anchor log's lines are what proves the parts that went: they never yield.
        if let Some(part) = looked.anchors {
            self.put(part).await?;
        }
        Ok(left > 0)
    }

    /// Uploads one part, and notes it.
    async fn put(self: &Arc<Self>, part: Part) -> Result<(), String> {
        let shown = part.path.display().to_string();
        let (part, bytes) = tokio::task::spawn_blocking(move || {
            let mut part = part;
            Self::read(&mut part).map(|bytes| (Arc::new(part), bytes))
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("reading {shown}: {e:#}"))?;
        let key = match &part.id {
            Some(id) => recording_key(&self.config.prefix, id, part.from),
            None => anchors_key(&self.config.prefix, part.from),
        };
        let until = salsa_control::store::now() + self.config.retain_s as i64;
        if let Err(e) = self.bucket.put_locked(&key, bytes, until).await {
            // Whether it is there or not, only the bucket knows: it is asked before the next.
            let refused = {
                let mut inner = self.lock();
                let (synced, refused) = match &part.id {
                    None => {
                        let inner = &mut *inner;
                        (&mut inner.anchors_synced, &mut inner.anchors_refused)
                    }
                    Some(id) => match inner.followed.get_mut(id) {
                        Some(f) => (&mut f.synced, &mut f.refused),
                        None => return Err(format!("putting {key}: {e}")),
                    },
                };
                *synced = false;
                *refused = if e.exists() { *refused + 1 } else { 0 };
                *refused
            };
            return match refused {
                0 => Err(format!("putting {key}: {e}")),
                // The bucket was ahead of what it last listed: a put whose answer was lost.
                1 => {
                    tracing::info!(
                        key,
                        "the bucket already holds this part: it is asked how far the upload got"
                    );
                    Ok(())
                }
                _ => Err(format!(
                    "putting {key}: the bucket refuses it as already there, and lists no such \
                     object ({e})"
                )),
            };
        }
        tracing::debug!(key, bytes = part.to - part.from, "recording part uploaded");
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            let noted = me.uploaded(&part, Instant::now());
            me.save();
            noted
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))
    }
}

/// The upload task: a look every tick (at once, while a start has recordings left to ask the
/// bucket about), and after a failure a wait that doubles.
async fn run(up: Arc<Uploader>, stop: CancellationToken) {
    let mut retry = RETRY_MIN;
    loop {
        let wait = match up.once().await {
            Ok(more) => {
                let resumed = {
                    let mut inner = up.lock();
                    let was = inner.error.take();
                    inner.failing_since_ms = None;
                    was
                };
                if let Some(was) = resumed {
                    tracing::info!(was, "recording upload resumed");
                    let me = up.clone();
                    let _ = tokio::task::spawn_blocking(move || me.save()).await;
                }
                retry = RETRY_MIN;
                if more {
                    Duration::ZERO
                } else {
                    up.cadence.tick
                }
            }
            Err(error) => {
                let first = {
                    let mut inner = up.lock();
                    let first = inner.error.is_none();
                    if first {
                        inner.failing_since_ms = Some(now_ms());
                    }
                    inner.error = Some(error.clone());
                    first
                };
                if first {
                    tracing::warn!(error, "recording upload failing");
                }
                let me = up.clone();
                let _ = tokio::task::spawn_blocking(move || me.save()).await;
                let wait = retry;
                retry = (retry * 2).min(RETRY_MAX);
                wait
            }
        };
        tokio::select! {
            _ = stop.cancelled() => return,
            _ = tokio::time::sleep(wait) => {}
        }
    }
}

/// `storage.json`'s value in lines, for a person: `salsa recording uploads`.
pub fn describe(v: &Value) -> String {
    let mut out = format!(
        "bucket {} (prefix {:?}): Object Lock {}\n",
        v["bucket"].as_str().unwrap_or_default(),
        v["prefix"].as_str().unwrap_or_default(),
        match v["object_lock"].as_bool() {
            Some(true) => "on",
            Some(false) => "OFF: nothing is uploaded",
            None => "not read yet",
        }
    );
    match v["last_upload_ms"].as_u64() {
        Some(ms) => out.push_str(&format!(
            "last upload {}\n",
            salsa_ipc::time::rfc3339((ms / 1000) as i64)
        )),
        None => out.push_str("nothing uploaded yet\n"),
    }
    if let Some(error) = v["error"].as_str() {
        let since = v["failing_since_ms"]
            .as_u64()
            .map(|ms| salsa_ipc::time::rfc3339((ms / 1000) as i64))
            .unwrap_or_default();
        out.push_str(&format!("failing since {since}: {error}\n"));
    }
    out.push_str(&format!(
        "{} recordings whole in the bucket; the anchor log's first {} bytes\n",
        v["done"].as_u64().unwrap_or(0),
        v["anchors_uploaded"].as_u64().unwrap_or(0)
    ));
    if let Some(e) = v["anchors_error"].as_str() {
        out.push_str(&format!("the anchor log stopped: {e}\n"));
    }
    if let Some(open) = v["recordings"].as_object() {
        for (id, r) in open {
            out.push_str(&format!(
                "{id}: {} of {} bytes in the bucket",
                r["uploaded"].as_u64().unwrap_or(0),
                r["whole"].as_u64().unwrap_or(0)
            ));
            if r["away"] == true {
                out.push_str(", and its file isn't in the spool");
            }
            if let Some(e) = r["error"].as_str() {
                out.push_str(&format!(", stopped: {e}"));
            }
            out.push('\n');
        }
    }
    out
}

/// Where a recording's parts are: `PREFIX/recordings/ID/`.
fn recording_dir(prefix: &str, id: &str) -> String {
    format!("{prefix}recordings/{id}/")
}

/// Where the anchor log's parts are: `PREFIX/anchors/`.
fn anchors_dir(prefix: &str) -> String {
    format!("{prefix}anchors/")
}

/// The offset a part's key names: the 20 digits after `dir`.
fn part_offset(key: &str, dir: &str) -> Option<u64> {
    key.strip_prefix(dir)
        .filter(|o| o.len() == 20 && o.bytes().all(|b| b.is_ascii_digit()))?
        .parse()
        .ok()
}

/// What the bucket holds under a recording's `dir` (or the anchor log's): [`parts_of`]'s.
pub struct Parts {
    /// The parts that run on from byte 0, each one's first version, with its first byte.
    pub parts: Vec<(u64, s3::Version)>,
    /// Where they end: how much of the file the bucket holds.
    pub end: u64,
    /// Parts with a later version or a delete marker over their first: someone with the
    /// uploader's credentials wrote there again.
    pub overwritten: Vec<String>,
    /// Keys beside the parts that are none of them: one whose name is no offset, or that starts
    /// inside a part or past the last one's end. Someone with the uploader's credentials put it.
    pub stray: Vec<String>,
}

/// Lists the versions under `dir` and finds the parts that run on from byte 0, each one's first
/// version, which Object Lock keeps as it was put. The uploader's parts are such a run, so no key
/// put later can take a part's place or break the run; and the uploader goes on from the run's
/// end, so it is the whole of what was uploaded.
pub async fn parts_of(bucket: &Bucket, dir: &str) -> Result<Parts, s3::Error> {
    // Each key's versions come newest first: its first is the last listed.
    let mut first: BTreeMap<u64, s3::Version> = BTreeMap::new();
    let mut later: BTreeSet<String> = BTreeSet::new();
    let mut stray: BTreeSet<String> = BTreeSet::new();
    for v in bucket.versions(dir).await? {
        let Some(offset) = part_offset(&v.key, dir) else {
            stray.insert(v.key);
            continue;
        };
        if v.delete_marker || first.contains_key(&offset) {
            later.insert(v.key.clone());
        }
        if !v.delete_marker {
            first.insert(offset, v);
        }
    }
    let mut parts = Vec::new();
    let mut end = 0;
    for (offset, v) in first {
        if offset != end {
            later.remove(&v.key);
            stray.insert(v.key);
            continue;
        }
        end += v.size;
        parts.push((offset, v));
    }
    Ok(Parts {
        parts,
        end,
        overwritten: later.into_iter().collect(),
        stray: stray.into_iter().collect(),
    })
}

/// What [`fetch`] found of a recording or the anchor log in the bucket.
pub struct Fetched {
    /// Its bytes: each part's first version, in order.
    pub bytes: Vec<u8>,
    /// [`Parts::overwritten`].
    pub overwritten: Vec<String>,
    /// [`Parts::stray`], and the keys that run on past a recording's last segment: the recording
    /// ended there, so they are no part of it.
    pub stray: Vec<String>,
}

/// Reads the bucket's copy of the recording `id` (or, with `None`, the anchor log): the parts
/// [`parts_of`] finds, and of a recording nothing past its last segment. A key that is no such
/// part is named in [`Fetched::stray`] and not read into the copy.
pub async fn fetch(bucket: &Bucket, prefix: &str, id: Option<&str>) -> Result<Fetched> {
    let dir = match id {
        Some(id) => recording_dir(prefix, id),
        None => anchors_dir(prefix),
    };
    let held = parts_of(bucket, &dir).await?;
    let mut stray = held.stray;
    let mut bytes = Vec::new();
    for (_, v) in &held.parts {
        let data = bucket.get(&v.key, Some(&v.version_id)).await?;
        if data.len() as u64 != v.size {
            anyhow::bail!(
                "{} is {} bytes, not the {} listed",
                v.key,
                data.len(),
                v.size
            );
        }
        bytes.extend_from_slice(&data);
    }
    // A recording ends at its last segment: whoever holds the uploader's key can put a key at
    // that offset once the recording is whole, and it is none of its parts.
    if let Some(id) = id {
        let mut file = std::io::Cursor::new(&bytes);
        let size = bytes.len() as u64;
        if let Ok(Ok(mut chain)) = Chain::open(&mut file, id)
            && matches!(chain.advance(&mut file, size, |_, _| true), Ok(Ok(())))
            && chain.last
            && chain.pos < size
            && held.parts.iter().any(|(offset, _)| *offset == chain.pos)
        {
            for (offset, v) in &held.parts {
                if *offset >= chain.pos {
                    stray.push(v.key.clone());
                }
            }
            stray.sort();
            bytes.truncate(chain.pos as usize);
        }
    }
    let mut overwritten = held.overwritten;
    overwritten.retain(|key| !stray.contains(key));
    Ok(Fetched {
        bytes,
        overwritten,
        stray,
    })
}

/// A `[storage]` on the stand-in bucket, for tests.
#[cfg(any(test, feature = "test-support"))]
pub mod testing {
    use salsa_devkit::s3::{self as fake, FakeS3};

    use super::*;

    /// `[storage]` for the stand-in `bucket`, under the prefix `gw1/`, its CA in `dir`.
    pub fn config(bucket: &FakeS3, dir: &Path) -> Storage {
        let ca = dir.join("ca.pem");
        std::fs::write(&ca, &bucket.ca_pem).unwrap();
        Storage {
            bucket_url: url::Url::parse(&bucket.url).unwrap(),
            region: fake::REGION.into(),
            access_key_id: fake::ACCESS_KEY_ID.into(),
            secret: Some(Arc::new(salsa_control::oidc::ClientSecret::new(
                fake::SECRET.as_bytes().to_vec(),
            ))),
            retain_s: 3600,
            prefix: "gw1/".into(),
            ca_file: Some(ca),
        }
    }

    /// Quick looks; another recording waits for 64 KiB or 2 s.
    pub fn quick() -> Cadence {
        Cadence {
            tick: Duration::from_millis(50),
            part_bytes: 64 * 1024,
            max_age: Duration::from_secs(2),
            anchors_min_age: Duration::from_millis(200),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_when() {
        let c = Cadence::default();
        let (z, min) = (Duration::ZERO, Duration::from_secs(60));
        // Privileged: whatever waits, at once.
        assert!(due(true, false, 1, z, &c));
        assert!(!due(true, false, 0, z, &c));
        // Others: 64 MiB, five minutes, or the end.
        assert!(!due(false, false, PART_BYTES - 1, min * 4, &c));
        assert!(due(false, false, PART_BYTES, z, &c));
        assert!(due(false, false, 1, MAX_AGE, &c));
        assert!(due(false, true, 1, z, &c));
        assert!(!due(false, true, 0, MAX_AGE, &c));
    }

    #[test]
    fn parts_end_at_segments_within_the_limit() {
        let ends = [100, 200, 350, 500];
        assert_eq!(part_end(ends, 0, 1000), Some(500));
        assert_eq!(part_end(ends, 0, 360), Some(350));
        assert_eq!(part_end(ends, 100, 250), Some(350));
        // At least one segment, however long.
        assert_eq!(part_end(ends, 0, 10), Some(100));
        assert_eq!(part_end(ends, 500, 10), None);
        assert_eq!(part_end([] as [u64; 0], 0, 10), None);
    }

    #[test]
    fn keys_sort_as_the_file() {
        assert_eq!(
            recording_key("gw1/", "s-0123456789abcdef01234567", 77),
            "gw1/recordings/s-0123456789abcdef01234567/00000000000000000077"
        );
        assert!(anchors_key("", 9) < anchors_key("", 10));
        assert!(s3::plain_path(&recording_key("a/", "s-0", u64::MAX)));
        // A part's key names its offset in 20 digits, and nothing else does.
        let key = recording_key("gw1/", "s-0", 77);
        assert_eq!(part_offset(&key, "gw1/recordings/s-0/"), Some(77));
        assert_eq!(part_offset(&key, "gw1/recordings/s-1/"), None);
        for no in [
            "+0000000000000000077",
            "0000000000000000077",
            "000000000000000000077",
        ] {
            assert_eq!(part_offset(&format!("d/{no}"), "d/"), None, "{no}");
        }
    }
}
