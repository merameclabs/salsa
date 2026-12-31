//! A recording's records as a verified stream, for the desktop player: the
//! contract's `recording_records` (`GET /api/v1/recordings/{id}/records[?from_ms=T]`),
//! and its display checkpoints (`recording_checkpoint`, `GET
//! /api/v1/recordings/{id}/checkpoint?at_ms=T`).
//!
//! - **Access** is `recording_cast`'s ([`crate::recording::access`]), decided from the header
//!   alone.
//! - **Pass 1** reads the file through [`salsa_rec::Segments`] a segment at a time, in a blocking
//!   task that stops when the request goes away. It verifies everything and builds the
//!   recording's [`Index`]; then the recording is checked against its anchors. A recording that
//!   fails is 409 `recording_invalid`, and nothing of it is sent.
//! - **Not again at each seek**: what pass 1 found is
//!   kept ([`Indexed`], for [`INDEXED_GAP`], at most [`INDEXED_MAX`]), by the file's path, with
//!   the file's length, time and inode. A request for a file that hasn't changed since uses it as
//!   it is; one for a file that only grew (a live recording, not yet complete) verifies the
//!   segments that follow ([`salsa_rec::Segments::resume`]); any other change verifies the whole
//!   file again. The anchors are checked at every request.
//! - **Pass 2** reads only the segments it sends, each at its place
//!   ([`salsa_rec::read_segment_at`]): the stream's from its start's segment, and those of its
//!   context records. Each segment's hash must be the one pass 1 verified before its records go;
//!   one that isn't ends the body at once, without the end marker. It reads no further than the
//!   segments pass 1 verified, so a live recording is sent as it was. The body goes out through a
//!   bounded channel of [`QUEUE_SEGMENTS`] pieces, so the edge holds a few segments at most; a
//!   client that goes away closes it, and the read stops.
//! - **Parsing:** the edge reads a `display` record's first byte (its SWP type, F4), the JSON of
//!   `call`, `reply` and `event` records, which it wrote itself, and a `checkpoint` record's head
//!   (`salsa_rec::checkpoint`). Nothing else of a recording.
//!
//! The body: `n` (4 bytes, big-endian), the summary JSON, the records as stored, then 13 zero
//! bytes. A stream from a time starts at an `Epoch` ([`Start`]), after its context records, in
//! their order: the newest `cursor` and `pointer` before it, the `secret_blanks` event of the
//! last screen before it that greyed something and the `secret_typed` event of each field typed
//! since and still blanked there ([`salsa_rec::blanks`]), so that the player greys them from the
//! start,
//! and the `mark` event of each of the agent's marks still shown there ([`salsa_rec::marks`]), so
//! that the player draws it from the start.
//! A checkpoint's body is laid out the same, with a head of its own.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use axum::body::{Body, Bytes};
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use salsa_control::Principal;
use salsa_proto::display::msg_type;
use salsa_rec::{Record, kind};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::AppState;
use crate::api::{ApiError, Code};
use crate::recording::{Access, is_live, open_key};

/// The body's media type.
pub(crate) const CONTENT: &str = "application/vnd.salsa.records";
/// The most `epochs_ms` entries, and the most timeline items, a summary lists.
pub(crate) const MAX_INDEX: usize = 10_000;
/// The largest summary.
pub(crate) const MAX_SUMMARY: usize = 4 * 1024 * 1024;
/// The pieces of the body the edge holds at once, each a segment's records at most.
pub(crate) const QUEUE_SEGMENTS: usize = 4;
/// The end marker: `t_us` 0, `kind` 0, `len` 0.
pub(crate) const END: [u8; salsa_rec::RECORD_HEAD] = [0; salsa_rec::RECORD_HEAD];
/// What pass 1 found of a recording is kept while it is asked for at least this often.
pub(crate) const INDEXED_GAP: Duration = Duration::from_secs(10 * 60);
/// The most recordings whose pass 1 is kept at once, the least recently asked for going first.
pub(crate) const INDEXED_MAX: usize = 32;

/// Where a record is: its segment, and its place among that segment's records.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Loc {
    pub(crate) seg: u64,
    pub(crate) rec: u32,
}

impl Loc {
    fn packed(self) -> u64 {
        (self.seg << 32) | u64::from(self.rec)
    }

    fn unpacked(at: u64) -> Self {
        Self {
            seg: at >> 32,
            rec: at as u32,
        }
    }
}

/// An `Epoch` the stream may start at, and the context records before it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Start {
    /// The `Epoch` record.
    pub(crate) at: Loc,
    pub(crate) t_us: u64,
    /// The newest `cursor` and `pointer` records before it.
    pub(crate) cursor: Option<Loc>,
    pub(crate) pointer: Option<Loc>,
    /// The events of what is blanked there ([`salsa_rec::blanks`]): the last screen's
    /// `secret_blanks`, and the `secret_typed` of each field typed since; oldest first.
    pub(crate) blanked: Vec<Loc>,
    /// The `mark` events of the agent's marks shown there ([`salsa_rec::marks`]), oldest first.
    pub(crate) marked: Vec<Loc>,
}

/// A display checkpoint that counts (`salsa_rec::checkpoint::Chain`): its time (its first
/// part's), its parts, and the key it is drawn from (its own place, for a key).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Shot {
    pub(crate) t_us: u64,
    pub(crate) key: usize,
    pub(crate) width: u16,
    pub(crate) height: u16,
    pub(crate) parts: Vec<Loc>,
}

/// What pass 1 learns of a recording's records: the summary's index, where a stream from any
/// time starts, where each segment is, and its display checkpoints.
#[derive(Clone, Debug, Default)]
pub(crate) struct Index {
    /// The next record's place.
    next: Loc,
    /// Each segment's offset in the file.
    pub(crate) offsets: Vec<u64>,
    first_t_us: Option<u64>,
    pub(crate) epochs_ms: Vec<u64>,
    pub(crate) timeline: Vec<Value>,
    pub(crate) truncated: bool,
    /// Where each listed call's row is.
    calls: HashMap<u64, usize>,
    /// Inside a lost stretch: from a `lost` record to the next `Epoch`.
    lost: bool,
    last_cursor: Option<Loc>,
    last_pointer: Option<Loc>,
    /// What is blanked now, each with where its event is.
    blanked: salsa_rec::blanks::Blanked<Loc>,
    /// The agent's marks shown now, each with where its `mark` is.
    marked: salsa_rec::marks::Marked<Loc>,
    /// Each `Epoch`, and the time of the first `FrameEnd` after it that counts (none in a lost
    /// stretch): a stream from `from_ms` starts at the newest whose first frame is at or before
    /// it, the `Epoch` before F.
    starts: Vec<(Start, Option<u64>)>,
    /// The display checkpoints that count, in order.
    pub(crate) shots: Vec<Shot>,
    chain: salsa_rec::checkpoint::Chain,
    /// The time of the checkpoint whose parts are coming: its first part's.
    shot_t_us: u64,
    /// The segments that hold a record the trajectory reads (`salsa_rec::TrajectoryBuilder`), in
    /// order: an agent's calls, their data and replies, events and images.
    pub(crate) agent_segs: Vec<u64>,
}

impl Index {
    /// Takes a verified segment's records.
    pub(crate) fn segment(&mut self, seg: &salsa_rec::Segment<'_>) {
        self.offsets.push(seg.offset);
        self.next = Loc {
            seg: seg.index,
            rec: 0,
        };
        for r in &seg.records {
            self.push(r);
        }
    }

    /// Takes the next record, in stored order.
    pub(crate) fn push(&mut self, r: &Record<'_>) {
        let at = self.next;
        self.next.rec += 1;
        self.first_t_us.get_or_insert(r.t_us);
        if salsa_rec::TrajectoryBuilder::reads(r.kind) && self.agent_segs.last() != Some(&at.seg) {
            self.agent_segs.push(at.seg);
        }
        let t_ms = r.t_us / 1000;
        match r.kind {
            // A display record's first byte is its SWP type.
            kind::DISPLAY => match r.payload.first().map(|&b| u64::from(b)) {
                Some(msg_type::EPOCH) => {
                    self.lost = false;
                    if self.epochs_ms.len() < MAX_INDEX {
                        self.epochs_ms.push(t_ms);
                    } else {
                        self.truncated = true;
                    }
                    let start = Start {
                        at,
                        t_us: r.t_us,
                        cursor: self.last_cursor,
                        pointer: self.last_pointer,
                        blanked: self.blanked.marks().copied().collect(),
                        marked: self.marked.kept().copied().collect(),
                    };
                    self.starts.push((start, None));
                }
                Some(msg_type::FRAME_END) if !self.lost => {
                    if let Some((_, first @ None)) = self.starts.last_mut() {
                        *first = Some(r.t_us);
                    }
                }
                _ => {}
            },
            kind::CURSOR => self.last_cursor = Some(at),
            kind::POINTER => self.last_pointer = Some(at),
            kind::CHECKPOINT => {
                if salsa_rec::checkpoint::head(r.payload).is_some_and(|h| h.3 == 0) {
                    self.shot_t_us = r.t_us;
                }
                if let Some(c) = self.chain.push(at.packed(), r.payload) {
                    let key = if c.form == salsa_rec::checkpoint::KEY {
                        Some(self.shots.len())
                    } else {
                        self.shots.last().map(|s| s.key)
                    };
                    if let Some(key) = key {
                        self.shots.push(Shot {
                            t_us: self.shot_t_us,
                            key,
                            width: c.width,
                            height: c.height,
                            parts: c.parts.into_iter().map(Loc::unpacked).collect(),
                        });
                    }
                }
            }
            kind::LOST => {
                self.lost = true;
                self.mark(t_ms, r);
            }
            kind::EVENT => {
                self.blanked.push(r.kind, r.payload, || at);
                let mut began = false;
                self.marked.push(r.kind, r.payload, |_| {
                    began = true;
                    at
                });
                // An agent's mark's row is at the first ms it is shown at: a seek to it shows it.
                self.mark(if began { r.t_us.div_ceil(1000) } else { t_ms }, r);
            }
            kind::CALL => {
                // The edge wrote it; an older build's may lack a field, and is skipped.
                let v: Value = serde_json::from_slice(r.payload).unwrap_or_default();
                if let (Some(call), Some(tool)) = (v["call"].as_u64(), v["tool"].as_str()) {
                    let row = json!({
                        "t_ms": t_ms, "kind": "call", "call": call, "tool": tool, "status": null,
                    });
                    if self.list(row) {
                        self.calls.insert(call, self.timeline.len() - 1);
                    }
                }
            }
            kind::REPLY => {
                let v: Value = serde_json::from_slice(r.payload).unwrap_or_default();
                if let (Some(call), Some(status)) = (v["call"].as_u64(), v["status"].as_u64())
                    && let Some(&row) = self.calls.get(&call)
                {
                    self.timeline[row]["status"] = status.into();
                }
            }
            _ => {}
        }
    }

    /// A `lost` record's mark, or an `input_frozen`, `input_resumed`, `lease` or agent's `mark`
    /// event's.
    fn mark(&mut self, t_ms: u64, r: &Record<'_>) {
        if let Some(text) = salsa_rec::marker_text(r.kind, r.payload) {
            self.list(json!({"t_ms": t_ms, "kind": "mark", "text": text}));
        }
    }

    /// Lists a timeline row, unless 10,000 are listed: whether it was.
    fn list(&mut self, row: Value) -> bool {
        if self.timeline.len() >= MAX_INDEX {
            self.truncated = true;
            return false;
        }
        self.timeline.push(row);
        true
    }

    /// S for a stream from `from_ms`: the `Epoch` before F, the newest counted `FrameEnd` at or
    /// before it. None without `from_ms`, or with no such F: every record is sent.
    pub(crate) fn start(&self, from_ms: Option<u64>) -> Option<Start> {
        let from = from_ms?.saturating_mul(1000);
        self.starts
            .iter()
            .rev()
            .find(|(_, first)| first.is_some_and(|f| f <= from))
            .map(|(s, _)| s.clone())
    }

    /// `start_ms` for a stream from `from_ms`: the time of the first record sent after the
    /// context records; 0 when nothing is sent.
    pub(crate) fn start_ms(&self, from_ms: Option<u64>) -> u64 {
        self.start(from_ms)
            .map(|s| s.t_us)
            .or(self.first_t_us)
            .unwrap_or(0)
            / 1000
    }

    /// The newest checkpoint at or before `at_ms`, and the parts that draw it: its key's, then each
    /// delta's to it.
    pub(crate) fn shot(&self, at_ms: u64) -> Option<(&Shot, Vec<Loc>)> {
        let at = at_ms.saturating_mul(1000);
        let n = self.shots.partition_point(|s| s.t_us <= at);
        let shot = self.shots.get(n.checked_sub(1)?)?;
        let parts = self.shots[shot.key..n]
            .iter()
            .flat_map(|s| s.parts.iter().copied())
            .collect();
        Some((shot, parts))
    }
}

/// What pass 1 found of a recording, kept for the next request: see the module's docs.
pub(crate) struct Indexed {
    pub(crate) resume: salsa_rec::Resume,
    pub(crate) index: Index,
    stamp: Stamp,
}

impl Indexed {
    pub(crate) fn verified(&self) -> &salsa_rec::Verified {
        &self.resume.verified
    }
}

/// What a file was when it was read: a file that is all of these still is what was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    ino: u64,
}

impl Stamp {
    fn of(file: &std::fs::File) -> std::io::Result<Self> {
        use std::os::unix::fs::MetadataExt as _;
        let m = file.metadata()?;
        Ok(Self {
            len: m.len(),
            modified: m.modified().ok(),
            ino: m.ino(),
        })
    }
}

/// Kept [`Indexed`] recordings, by path, and when each was last asked for.
type Kept = HashMap<PathBuf, (Arc<Indexed>, Instant)>;

/// This server's [`Kept`].
static INDEXED: LazyLock<Mutex<Kept>> = LazyLock::new(Mutex::default);

/// How many times this server verified each recording whole (pass 1 from its header), by its
/// path: a test reads its own recording's to see that a seek didn't, whatever other tests read
/// meanwhile.
#[cfg(test)]
static WHOLE_READS: LazyLock<Mutex<HashMap<PathBuf, u64>>> = LazyLock::new(Mutex::default);

/// [`WHOLE_READS`] of the recording at `path`.
#[cfg(test)]
pub(crate) fn whole_reads(path: &Path) -> u64 {
    let reads = WHOLE_READS.lock().unwrap_or_else(|e| e.into_inner());
    reads.get(path).copied().unwrap_or(0)
}

/// The kept [`Indexed`] of `path`, asked for now.
fn indexed(path: &Path) -> Option<Arc<Indexed>> {
    let now = Instant::now();
    let mut kept = INDEXED.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|_, (_, at)| now.saturating_duration_since(*at) < INDEXED_GAP);
    let (indexed, at) = kept.get_mut(path)?;
    *at = now;
    Some(indexed.clone())
}

/// Keeps `indexed` for `path`.
fn keep(path: &Path, indexed: Arc<Indexed>) {
    let now = Instant::now();
    let mut kept = INDEXED.lock().unwrap_or_else(|e| e.into_inner());
    kept.insert(path.to_owned(), (indexed, now));
    while kept.len() > INDEXED_MAX {
        let Some(oldest) = kept
            .iter()
            .min_by_key(|(_, (_, at))| *at)
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        kept.remove(&oldest);
    }
}

/// Sets a flag when dropped: the request went away, and a blocking read should stop.
struct Cancel(Arc<AtomicBool>);

impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Why pass 1 stopped.
pub(crate) enum Failed {
    Read(salsa_rec::ReadError),
    Cancelled,
}

/// How pass 1 had the recording: kept as it was, the segments that follow verified, or the whole
/// file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Had {
    Kept,
    Grown,
    Whole,
}

impl Had {
    fn name(self) -> &'static str {
        match self {
            Self::Kept => "kept",
            Self::Grown => "grown",
            Self::Whole => "whole",
        }
    }
}

/// The data key `key` holds.
fn data_key(key: &salsa_ipc::Secret) -> Result<salsa_rec::DataKey, salsa_rec::ReadError> {
    salsa_rec::DataKey::from_bytes(key.expose())
        .ok_or_else(|| salsa_rec::ReadError::Key("a malformed data key".into()))
}

/// Pass 1: the recording `id` at `path`, from `file`, verified as `verify_reader` does and
/// indexed: kept from an earlier request when the file is as it was then, the segments that follow
/// when it only grew, or the whole file read (see the module's docs). Stops when `cancel` is set.
/// `key` is `None` when the header couldn't be read: the whole file is read, and fails.
pub(crate) fn pass1(
    path: &Path,
    file: &mut std::fs::File,
    id: &str,
    key: Option<&salsa_ipc::Secret>,
    cancel: &AtomicBool,
) -> Result<(Arc<Indexed>, Had), Failed> {
    let io = |e: std::io::Error| Failed::Read(salsa_rec::ReadError::Io(e.to_string()));
    let stamp = Stamp::of(file).map_err(io)?;
    let feed = |segments: &mut salsa_rec::Segments<_>, index: &mut Index| -> Result<(), Failed> {
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Failed::Cancelled);
            }
            match segments.next_segment().map_err(Failed::Read)? {
                Some(seg) => index.segment(&seg),
                None => return Ok(()),
            }
        }
    };
    if let (Some(old), Some(key)) = (indexed(path), key) {
        if old.stamp == stamp {
            return Ok((old, Had::Kept));
        }
        let grown =
            old.stamp.ino == stamp.ino && stamp.len > old.stamp.len && !old.verified().complete;
        if grown {
            let data_key = data_key(key).map_err(Failed::Read)?;
            file.seek(SeekFrom::Start(old.verified().bytes_verified))
                .map_err(io)?;
            let reader = std::io::BufReader::with_capacity(256 * 1024, &mut *file);
            let mut segments = salsa_rec::Segments::resume(reader, &data_key, old.resume.clone());
            let mut index = old.index.clone();
            feed(&mut segments, &mut index)?;
            let resume = segments.finish_resumable().map_err(Failed::Read)?;
            let new = Arc::new(Indexed {
                resume,
                index,
                stamp,
            });
            keep(path, new.clone());
            return Ok((new, Had::Grown));
        }
    }
    #[cfg(test)]
    {
        let mut reads = WHOLE_READS.lock().unwrap_or_else(|e| e.into_inner());
        *reads.entry(path.to_owned()).or_default() += 1;
    }
    file.seek(SeekFrom::Start(0)).map_err(io)?;
    let reader = std::io::BufReader::with_capacity(256 * 1024, &mut *file);
    let key = |_: &salsa_rec::Header| match key {
        Some(key) => data_key(key),
        None => Err(salsa_rec::ReadError::Key(
            "the recording's header changed while it was read".into(),
        )),
    };
    let mut segments = salsa_rec::Segments::open(reader, id, key).map_err(Failed::Read)?;
    let mut index = Index::default();
    feed(&mut segments, &mut index)?;
    let resume = segments.finish_resumable().map_err(Failed::Read)?;
    let new = Arc::new(Indexed {
        resume,
        index,
        stamp,
    });
    keep(path, new.clone());
    Ok((new, Had::Whole))
}

/// What pass 2 sends: the records of the segments pass 1 verified, whose hashes they must still
/// have, from `start` on (with its context records) or every one.
pub(crate) struct Plan {
    pub(crate) indexed: Arc<Indexed>,
    pub(crate) start: Option<Start>,
}

/// One piece of the body, or the error that ends it at once.
pub(crate) type Piece = Result<Bytes, std::io::Error>;

/// Reads the segment at `seg` by what pass 1 verified of it.
pub(crate) fn segment_at<'b, R: Read + Seek>(
    reader: &mut R,
    indexed: &Indexed,
    seg: u64,
    key: &salsa_rec::DataKey,
    buf: &'b mut Vec<u8>,
) -> Result<salsa_rec::Segment<'b>, String> {
    let n = usize::try_from(seg).map_err(|e| e.to_string())?;
    let (Some(&offset), Some(hash)) = (
        indexed.index.offsets.get(n),
        indexed.verified().segment_hashes.get(n),
    ) else {
        return Err(format!("segment {seg} wasn't verified"));
    };
    salsa_rec::read_segment_at(reader, offset, seg, hash, key, buf).map_err(|e| e.to_string())
}

/// Ends the body of `id` with an error: a segment it sends isn't the one pass 1 verified.
fn changed(id: &str, tx: &mpsc::Sender<Piece>, why: String) {
    tracing::warn!(recording = %id, reason = %why, "recording changed while it was sent");
    let _ = tx.blocking_send(Err(std::io::Error::other(why)));
}

/// Pass 2: reads the segments it sends from `reader`, each at its place, and sends their records
/// by `plan` to `tx`, then the end marker. A segment whose hash changed ends the body with an
/// error, and a closed `tx` (the client went) stops it.
pub(crate) fn pass2<R: Read + Seek>(
    mut reader: R,
    id: &str,
    key: &salsa_rec::DataKey,
    plan: &Plan,
    tx: &mpsc::Sender<Piece>,
) {
    let changed = |why: String| changed(id, tx, why);
    let indexed = &*plan.indexed;
    let mut buf = Vec::new();
    // The context records, before the stream's start, in their order.
    let mut context = Vec::new();
    if let Some(s) = &plan.start {
        let mut locs: Vec<Loc> = [s.cursor, s.pointer].into_iter().flatten().collect();
        locs.extend(&s.blanked);
        locs.extend(&s.marked);
        locs.sort_unstable();
        for loc in locs {
            if tx.is_closed() {
                return;
            }
            match segment_at(&mut reader, indexed, loc.seg, key, &mut buf) {
                Ok(seg) => {
                    if let Some(r) = seg.records.get(loc.rec as usize) {
                        salsa_rec::encode_record(&mut context, r.t_us, r.kind, r.payload);
                    }
                }
                Err(e) => return changed(e),
            }
        }
    }
    let first = plan.start.as_ref().map_or(0, |s| s.at.seg);
    for n in first..indexed.verified().segment_hashes.len() as u64 {
        if tx.is_closed() {
            return;
        }
        let seg = match segment_at(&mut reader, indexed, n, key, &mut buf) {
            Ok(seg) => seg,
            Err(e) => return changed(e),
        };
        let piece = match &plan.start {
            Some(s) if n == s.at.seg => {
                let mut out = std::mem::take(&mut context);
                for r in seg.records.iter().skip(s.at.rec as usize) {
                    salsa_rec::encode_record(&mut out, r.t_us, r.kind, r.payload);
                }
                Bytes::from(out)
            }
            // Every record of the segment goes: its plaintext is them, as stored.
            _ => Bytes::copy_from_slice(seg.plaintext),
        };
        if !piece.is_empty() && tx.blocking_send(Ok(piece)).is_err() {
            return;
        }
    }
    let _ = tx.blocking_send(Ok(Bytes::from_static(&END)));
}

/// The summary, its keys in order.
#[derive(serde::Serialize)]
struct SummaryJson<'a> {
    format: u8,
    recording: &'a str,
    kind: &'a str,
    target: &'a str,
    principal: &'a str,
    started_at: &'a str,
    duration_ms: u64,
    state: &'a str,
    from_ms: u64,
    start_ms: u64,
    epochs_ms: &'a [u64],
    timeline: &'a [Value],
    truncated: bool,
}

/// A body's head: `json`'s length (4 bytes, big-endian), then `json`.
fn framed(json: &[u8]) -> Bytes {
    let mut out = Vec::with_capacity(4 + json.len());
    out.extend_from_slice(&(json.len() as u32).to_be_bytes());
    out.extend_from_slice(json);
    Bytes::from(out)
}

/// The body's head: the summary's length, then the summary, within [`MAX_SUMMARY`].
pub(crate) fn head(
    v: &salsa_rec::Verified,
    state: &str,
    from_ms: Option<u64>,
    index: &Index,
) -> Bytes {
    let h = &v.header;
    let start_ms = index.start_ms(from_ms);
    let (mut epochs, mut timeline) = (index.epochs_ms.as_slice(), index.timeline.as_slice());
    let mut truncated = index.truncated;
    loop {
        let json = serde_json::to_vec(&SummaryJson {
            format: 1,
            recording: &h.recording,
            kind: &h.kind,
            target: &h.target,
            principal: &h.principal,
            started_at: &h.started_at,
            duration_ms: v.t_last_us / 1000,
            state,
            from_ms: from_ms.unwrap_or(0),
            start_ms,
            epochs_ms: epochs,
            timeline,
            truncated,
        })
        .expect("a summary serializes");
        if json.len() <= MAX_SUMMARY || (timeline.is_empty() && epochs.is_empty()) {
            return framed(&json);
        }
        // Too large for the head: rows go from the end until it fits.
        truncated = true;
        if timeline.is_empty() {
            epochs = &epochs[..epochs.len() / 2];
        } else {
            timeline = &timeline[..timeline.len() / 2];
        }
    }
}

/// What a records or checkpoint request reads, once pass 1 has it: the file, what it holds, its
/// data key, and how pass 1 had it.
pub(crate) struct Opened {
    pub(crate) file: std::fs::File,
    pub(crate) indexed: Arc<Indexed>,
    pub(crate) key: salsa_rec::DataKey,
    had: Had,
}

/// Pass 1 for the recording `access` reached: verified (or kept) and checked against its
/// anchors, or the error to answer (409 `recording_invalid` for one that fails).
pub(crate) async fn open(state: &AppState, id: &str, access: &Access) -> Result<Opened, ApiError> {
    let Access { path, header, .. } = access;
    let file = {
        let path = path.clone();
        tokio::task::spawn_blocking(move || std::fs::File::open(path)).await
    };
    let mut file = match file {
        Ok(Ok(file)) => file,
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => return Err(access.missing()),
        Ok(Err(e)) => return Err(unreadable(path, &e.to_string())),
        Err(e) => return Err(ApiError::new(Code::Internal, e.to_string())),
    };
    // The header names the key that wrapped the data key; the keys process opens it. A header
    // that can't be read fails pass 1 at once.
    let key = match header {
        Some(h) => Some(open_key(state, id, h).await?),
        None => None,
    };
    let invalid = |reason: String| {
        tracing::warn!(recording = %id, %reason, "recording invalid");
        ApiError::new(Code::RecordingInvalid, reason)
    };

    // Pass 1, stopped if the request goes away.
    let cancelled = Arc::new(AtomicBool::new(false));
    let _cancel = Cancel(cancelled.clone());
    let (rid, key1, anchors, path1) = (
        id.to_owned(),
        key.clone(),
        state.anchors.clone(),
        path.clone(),
    );
    let pass = tokio::task::spawn_blocking(move || {
        let read = pass1(&path1, &mut file, &rid, key1.as_ref(), &cancelled);
        let read = read.and_then(|(indexed, had)| {
            anchors
                .check(&rid, &indexed.verified().segment_hashes)
                .map_err(|m| Failed::Read(salsa_rec::ReadError::Invalid(m)))?;
            Ok((indexed, had))
        });
        (read, file)
    })
    .await;
    let (indexed, had, file) = match pass {
        Ok((Ok((indexed, had)), file)) => (indexed, had, file),
        Ok((Err(Failed::Read(salsa_rec::ReadError::Invalid(reason))), _)) => {
            return Err(invalid(reason));
        }
        Ok((Err(Failed::Read(e)), _)) => return Err(unreadable(path, &e.to_string())),
        Ok((Err(Failed::Cancelled), _)) => {
            return Err(ApiError::new(Code::Internal, "the request went away"));
        }
        Err(e) => return Err(ApiError::new(Code::Internal, e.to_string())),
    };
    let Some(key) = key.as_ref().and_then(|k| data_key(k).ok()) else {
        // Pass 1 read a header that `access` couldn't: it changed meanwhile.
        return Err(unreadable(path, "the header changed while it was read"));
    };
    Ok(Opened {
        file,
        indexed,
        key,
        had,
    })
}

/// The body, from a bounded channel whose first piece is `head`, and a blocking task that fills
/// it by `fill`.
fn body(head: Bytes, fill: impl FnOnce(&mpsc::Sender<Piece>) + Send + 'static) -> Response {
    let (tx, rx) = mpsc::channel::<Piece>(QUEUE_SEGMENTS);
    let _ = tx.try_send(Ok(head));
    drop(tokio::task::spawn_blocking(move || fill(&tx)));
    let body = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|piece| (piece, rx))
    });
    ([(CONTENT_TYPE, CONTENT)], Body::from_stream(body)).into_response()
}

/// The records' body of the recording `access` reached, from `from_ms`: pass 1
/// verifies it whole and against its anchors before a byte is sent (409 `recording_invalid`),
/// or has it from an earlier request; its playback is audited, and pass 2 streams it: the
/// contract's `recording_records`.
pub(crate) async fn stream(
    state: &AppState,
    principal: &Principal,
    id: &str,
    access: Access,
    from_ms: Option<u64>,
) -> Result<Response, ApiError> {
    let Opened {
        file,
        indexed,
        key,
        had,
    } = open(state, id, &access).await?;
    let live_state = if is_live(state, id) {
        "live"
    } else {
        indexed.verified().state()
    };
    let head = head(indexed.verified(), live_state, from_ms, &indexed.index);
    let plan = Plan {
        start: indexed.index.start(from_ms),
        indexed,
    };
    tracing::info!(
        recording = %id,
        principal = %principal.id(),
        format = "records",
        from_ms = from_ms.unwrap_or(0),
        verified = had.name(),
        "recording played"
    );
    state.audit.played(id, principal.id(), "records");
    let rid = id.to_owned();
    Ok(body(head, move |tx| pass2(file, &rid, &key, &plan, tx)))
}

/// The (principal, recording) pairs served a checkpoint, and when last.
static SERVED_SHOTS: LazyLock<Mutex<HashMap<(String, String), Instant>>> =
    LazyLock::new(Mutex::default);

/// Whether a checkpoint of `recording` served to `principal` now is audited: when none was for
/// [`crate::video::PLAYBACK_GAP`], so a seek bar's thumbnails count as one playback.
fn shot_audited(principal: &str, recording: &str, now: Instant) -> bool {
    let mut served = SERVED_SHOTS.lock().unwrap_or_else(|e| e.into_inner());
    served.retain(|_, at| now.saturating_duration_since(*at) < crate::video::PLAYBACK_GAP);
    served
        .insert((principal.to_owned(), recording.to_owned()), now)
        .is_none()
}

/// The head of a checkpoint's body: `{"format", "recording", "at_ms", "t_ms", "width",
/// "height"}`, the last three null when the recording has no checkpoint at or before `at_ms`.
fn shot_head(id: &str, at_ms: u64, shot: Option<&Shot>) -> Bytes {
    let json = serde_json::to_vec(&json!({
        "format": 1,
        "recording": id,
        "at_ms": at_ms,
        "t_ms": shot.map(|s| s.t_us / 1000),
        "width": shot.map(|s| s.width),
        "height": shot.map(|s| s.height),
    }))
    .expect("a head serializes");
    framed(&json)
}

/// Sends the `checkpoint` records at `parts` from `reader`, a segment at a time, then the end
/// marker: as [`pass2`], a segment whose hash changed ends the body with an error.
pub(crate) fn pass_shot<R: Read + Seek>(
    mut reader: R,
    id: &str,
    key: &salsa_rec::DataKey,
    indexed: &Indexed,
    parts: &[Loc],
    tx: &mpsc::Sender<Piece>,
) {
    let mut buf = Vec::new();
    let mut k = 0;
    while k < parts.len() {
        if tx.is_closed() {
            return;
        }
        let seg_n = parts[k].seg;
        let seg = match segment_at(&mut reader, indexed, seg_n, key, &mut buf) {
            Ok(seg) => seg,
            Err(why) => return changed(id, tx, why),
        };
        let mut out = Vec::new();
        while k < parts.len() && parts[k].seg == seg_n {
            if let Some(r) = seg.records.get(parts[k].rec as usize) {
                salsa_rec::encode_record(&mut out, r.t_us, r.kind, r.payload);
            }
            k += 1;
        }
        if tx.blocking_send(Ok(Bytes::from(out))).is_err() {
            return;
        }
    }
    let _ = tx.blocking_send(Ok(Bytes::from_static(&END)));
}

/// The display checkpoint of the recording `access` reached at `at_ms`: its newest checkpoint at
/// or before it, as the `checkpoint` records that draw it (its key's, then each delta's), after
/// a head; none, with a head that says so, when it has none. Verified as its records are, and
/// audited once a playback ([`shot_audited`]): the contract's `recording_checkpoint`.
pub(crate) async fn checkpoint(
    state: &AppState,
    principal: &Principal,
    id: &str,
    access: Access,
    at_ms: u64,
) -> Result<Response, ApiError> {
    if !access.is(salsa_rec::DESKTOP_KIND) {
        return Err(ApiError::fields(vec![crate::api::FieldError {
            place: "path",
            name: "id".into(),
            detail: "only a desktop recording has display checkpoints".into(),
        }]));
    }
    let Opened {
        file,
        indexed,
        key,
        had,
    } = open(state, id, &access).await?;
    let (head, parts) = match indexed.index.shot(at_ms) {
        Some((shot, parts)) => (shot_head(id, at_ms, Some(shot)), parts),
        None => (shot_head(id, at_ms, None), Vec::new()),
    };
    if shot_audited(principal.id(), id, Instant::now()) {
        tracing::info!(
            recording = %id,
            principal = %principal.id(),
            format = "checkpoint",
            at_ms,
            verified = had.name(),
            "recording played"
        );
        state.audit.played(id, principal.id(), "checkpoint");
    }
    let rid = id.to_owned();
    Ok(body(head, move |tx| {
        pass_shot(file, &rid, &key, &indexed, &parts, tx)
    }))
}

pub(crate) fn unreadable(path: &std::path::Path, reason: &str) -> ApiError {
    tracing::warn!(path = %path.display(), %reason, "recording unreadable");
    ApiError::new(Code::Internal, "the recording can't be read")
}
