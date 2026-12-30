//! The recorder: it seals a session's records into segments and appends
//! them to the session's recording, its fd 5, which the edge made and opened for appending. The
//! adapter opens no file. Terminal sessions and agent sessions use it alike.
//!
//! - **Taking records:** the engine, the session and the IPC reader hold a [`Recorder`], and hand
//!   it records with their time without waiting: an unbounded channel, behind a gate that caps
//!   what waits in memory at [`MAX_PENDING`]. A record that would pass the cap is dropped and
//!   counted, and a `lost` record goes in before the next one that fits.
//! - **Sealing** (the `recorder` thread): records gather into the open segment, which is sealed
//!   when its plaintext reaches [`SEGMENT_BYTES`], when its first record is [`SEAL_AFTER`] old, or
//!   when the recording ends (the `end` event, in a segment flagged `last`). It takes the records
//!   that came within [`NAP`] of one together, and is not woken by each.
//! - **Writing** (the `spool-writer` thread): every sealed segment, in order, with one
//!   `write_all` each, then one `fdatasync` per batch. A record is durable once that returns. A
//!   failed write or sync is retried every [`RETRY_AFTER`], carrying on from where it stopped. A
//!   thread of its own, so a hung disk never stops the recorder from measuring the lag.
//! - **Lag** is now minus the capture time of the oldest record that isn't durable, checked at
//!   least every [`LAG_CHECK`]. [`LagPolicy`] decides what it means: under `fail_closed`, input
//!   freezes at N and the session ends at 2N or at the first loss; `best_effort` only logs.
//! - **The dev stall** ([`Recorder::stall`]): while stalled, segments are sealed but nothing is
//!   written or synced, as a hung disk would behave.
//! - **The end:** the final segment is written and synced within [`FINAL_WRITE`]; then the
//!   recorder logs `recording ended` and its threads finish.
//!
//! Recorded content never reaches a log line.

use std::collections::{HashSet, VecDeque};
use std::fs::File;
use std::io::Write;
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use nix::fcntl::{FcntlArg, OFlag, fcntl};
use salsa_ipc::{FailCode, FromAdapter, Notice, RecordingMode, RecordingSetup};
use salsa_rec::{DataKey, Sealer, SegmentMeta, kind, output_bytes, record_size};
use serde_json::json;

pub use salsa_rec::SEGMENT_BYTES;

/// A segment is sealed once its first record is this old.
pub const SEAL_AFTER: Duration = Duration::from_millis(250);
/// The most record and segment bytes that wait in memory.
pub const MAX_PENDING: usize = 8 * 1024 * 1024;
/// A failed write or sync is retried this often.
pub const RETRY_AFTER: Duration = Duration::from_secs(1);
/// How long the final segment may take to be written and synced.
pub const FINAL_WRITE: Duration = Duration::from_secs(1);
/// The lag is checked at least this often while a record waits to be durable. With none
/// waiting the recorder sleeps until the next record comes: an idle session's wakes nothing.
pub const LAG_CHECK: Duration = Duration::from_millis(100);
/// After a record the recorder sleeps this long, and then takes what came meanwhile together:
/// a thread that waits on its queue is woken by every record, a system call for the thread
/// that handed it over and a turn of this one, and a desktop's records come thousands a second
/// (an RDP host's tiles, 3,700: the recorder's thread took 0.8 % of a core while a window was
/// dragged, and takes 0.3 %). Each record has its own time already; a segment is sealed, and
/// the lag checked, this much later at most.
pub const NAP: Duration = Duration::from_millis(2);
/// How often a stalled writer looks again.
const STALL_POLL: Duration = Duration::from_millis(10);
/// Segment buffers kept for reuse after they are written; more are freed.
const KEEP_BUFFERS: usize = 4;

/// Checks that fd 5 is a regular file open for appending, and only for writing. Called before
/// the sandbox.
pub fn check_fd(fd: OwnedFd) -> Result<File, String> {
    let flags = fcntl(&fd, FcntlArg::F_GETFL).map_err(|e| format!("fd 5: {e}"))?;
    let flags = OFlag::from_bits_truncate(flags);
    let file = File::from(fd);
    let meta = file.metadata().map_err(|e| format!("fd 5: {e}"))?;
    if !meta.is_file() {
        return Err("fd 5 isn't a regular file".into());
    }
    if !flags.contains(OFlag::O_APPEND) || (flags & OFlag::O_ACCMODE) != OFlag::O_WRONLY {
        return Err("fd 5 isn't open for appending only".into());
    }
    Ok(file)
}

/// How a recording ends: its `end` event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// The shell exited.
    Exit {
        status: Option<u32>,
        signal: Option<String>,
    },
    /// The edge shut the session down.
    Closed,
    /// The target went away without an exit status.
    TargetClosed,
    /// The session never opened.
    OpenFailed(FailCode),
    /// `fail_closed` ended it.
    RecordingFailed,
    /// Any other failure.
    Failed(FailCode),
}

impl End {
    /// The `end` event's JSON.
    pub fn event(&self) -> serde_json::Value {
        match self {
            Self::Exit { status, signal } => {
                let mut v = json!({"event": "end", "reason": "exit"});
                if let Some(status) = status {
                    v["exit_status"] = json!(status);
                }
                if let Some(signal) = signal {
                    v["exit_signal"] = json!(signal);
                }
                v
            }
            Self::Closed => json!({"event": "end", "reason": "closed"}),
            Self::TargetClosed => json!({"event": "end", "reason": "target_closed"}),
            Self::OpenFailed(code) => {
                json!({"event": "end", "reason": "open_failed", "code": code.as_str()})
            }
            Self::RecordingFailed => json!({"event": "end", "reason": "recording_failed"}),
            Self::Failed(code) => {
                json!({"event": "end", "reason": "failed", "code": code.as_str()})
            }
        }
    }
}

/// What the lag means now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// `best_effort`: the lag reached N.
    Behind,
    /// `best_effort`: it fell back below N.
    CaughtUp,
    /// `fail_closed`: input freezes.
    Freeze,
    /// `fail_closed`: input resumes.
    Resume,
    /// `fail_closed`: the session ends, for its lag or a lost record.
    Fail(FailReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailReason {
    Lag,
    Lost,
}

impl FailReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lag => "lag",
            Self::Lost => "lost",
        }
    }
}

/// The recording policy as a pure function of the lag over time: N is
/// `freeze_after_s`.
#[derive(Debug, Clone)]
pub struct LagPolicy {
    mode: RecordingMode,
    n: Duration,
    /// `fail_closed`: input is frozen. `best_effort`: the lag has reached N.
    over: bool,
    failed: bool,
}

impl LagPolicy {
    pub fn new(mode: RecordingMode, freeze_after_s: u32) -> Self {
        Self {
            mode,
            n: Duration::from_secs(freeze_after_s.into()),
            over: false,
            failed: false,
        }
    }

    /// What `lag`, and whether any record has been lost, mean now. Once it has failed, nothing.
    pub fn observe(&mut self, lag: Duration, lost: bool) -> Option<Action> {
        if self.failed {
            return None;
        }
        let fail_closed = matches!(self.mode, RecordingMode::FailClosed);
        if fail_closed && (lost || lag >= 2 * self.n) {
            self.failed = true;
            return Some(Action::Fail(if lost {
                FailReason::Lost
            } else {
                FailReason::Lag
            }));
        }
        if (lag >= self.n) == self.over {
            return None;
        }
        self.over = !self.over;
        Some(match (fail_closed, self.over) {
            (true, true) => Action::Freeze,
            (true, false) => Action::Resume,
            (false, true) => Action::Behind,
            (false, false) => Action::CaughtUp,
        })
    }
}

/// What the recorder does to the session.
pub struct Hooks {
    /// Messages for the edge: the `recording` notices, and `Failed`.
    pub edge: Box<dyn Fn(FromAdapter) + Send>,
    /// Ends the session: disconnect from the target and exit.
    pub stop: Box<dyn Fn() + Send>,
}

/// A handle on the session's recorder. Cloning it is cheap; nothing it does waits on the disk.
#[derive(Clone)]
pub struct Recorder {
    tx: Sender<Msg>,
    shared: Arc<Shared>,
    start: Instant,
}

enum Msg {
    Record {
        t_us: u64,
        kind: u8,
        payload: Vec<u8>,
        arrived: Instant,
    },
    /// The recording's last record.
    End { t_us: u64, payload: Vec<u8> },
    /// The writer made this many segments durable; their buffers come back for reuse.
    Written { buffers: Vec<Vec<u8>> },
    /// The node is fenced, or no longer (`locking: fail_closed`): [`Recorder::lock`].
    Lock(bool),
    /// A record was lost: the lag policy looks now, though no record waits.
    Lost,
}

struct Shared {
    id: String,
    mode: RecordingMode,
    input: bool,
    freeze_after_s: u32,
    gate: Mutex<Gate>,
    stats: Mutex<Stats>,
    stalled: AtomicBool,
    frozen: AtomicBool,
    /// The outage model's freeze (`locking: fail_closed`): the edge's, while the node is
    /// fenced.
    locked: AtomicBool,
    /// fdatasync calls that returned: one per batch.
    syncs: AtomicU64,
}

/// What waits in memory, and what was captured: the senders' side.
#[derive(Default)]
struct Gate {
    /// Record bytes waiting to be durable.
    pending: usize,
    /// Records and output bytes captured, lost records aside.
    records: u64,
    output_bytes: u64,
    lost_records: u64,
    lost_bytes: u64,
    /// Dropped since the last `lost` record.
    unreported: (u64, u64),
    ended: bool,
}

impl Gate {
    /// Counts a record captured, whose bytes wait to be durable.
    fn admit(&mut self, payload_len: usize) {
        self.pending += record_size(payload_len);
        self.records += 1;
    }
}

/// What is durable: the recorder's side.
#[derive(Default)]
struct Stats {
    durable_records: u64,
    durable_output_bytes: u64,
    segments: u64,
    lag_ms: u64,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Recorder {
    /// Starts the recorder of session `id` on `file`, the recording the edge made, whose
    /// header hashes to `setup.header_sha256`. Returns its handle, and a receiver that hears
    /// when it has finished (after the end, or once every handle is gone).
    pub fn start(
        id: &str,
        file: File,
        setup: RecordingSetup,
        hooks: Hooks,
    ) -> std::io::Result<(Self, Receiver<()>)> {
        let key = DataKey::from_bytes(setup.key.expose()).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "the data key isn't 32 bytes",
            )
        })?;
        let sealer = Sealer::new(&key, setup.header_sha256);
        drop(key);
        let shared = Arc::new(Shared {
            id: id.to_owned(),
            mode: setup.mode,
            input: setup.input,
            freeze_after_s: setup.freeze_after_s,
            gate: Mutex::default(),
            stats: Mutex::default(),
            stalled: AtomicBool::new(false),
            frozen: AtomicBool::new(false),
            locked: AtomicBool::new(false),
            syncs: AtomicU64::new(0),
        });
        let (tx, rx) = mpsc::channel();
        let (segments_tx, segments_rx) = mpsc::channel::<Vec<u8>>();
        let (done_tx, done) = mpsc::channel();
        {
            let (shared, back) = (shared.clone(), tx.clone());
            std::thread::Builder::new()
                .name("spool-writer".into())
                .spawn(move || write_segments(file, segments_rx, back, &shared))?;
        }
        let start = Instant::now();
        let mut thread = Thread {
            shared: shared.clone(),
            sealer,
            segments: segments_tx,
            hooks,
            start,
            policy: LagPolicy::new(setup.mode, setup.freeze_after_s),
            open: Vec::new(),
            open_records: 0,
            open_t: (u64::MAX, 0),
            open_output: 0,
            open_since: None,
            in_flight: VecDeque::new(),
            pool: Vec::new(),
            ended: None,
            last_sealed: false,
            quiet: false,
        };
        std::thread::Builder::new()
            .name("recorder".into())
            .spawn(move || {
                thread.run(rx);
                let _ = done_tx.send(());
            })?;
        Ok((Self { tx, shared, start }, done))
    }

    /// Microseconds from the start of recording to `at`.
    pub fn t_us(&self, at: Instant) -> u64 {
        at.saturating_duration_since(self.start).as_micros() as u64
    }

    /// Whether input is frozen: by a recording that fell behind (`recording: fail_closed`), or
    /// by the edge while the node is fenced (`locking: fail_closed`, [`Recorder::lock`]).
    pub fn frozen(&self) -> bool {
        self.shared.frozen.load(Ordering::Relaxed) || self.shared.locked.load(Ordering::Relaxed)
    }

    /// The outage model's freeze (`ToAdapter::Lock`): while `locked`, input is frozen as a
    /// recording that fell behind freezes it. The recorder's thread tells the edge (a `locking`
    /// notice) and records `input_frozen` or `input_resumed` with `"reason":"locking"`, once a
    /// change.
    pub fn lock(&self, locked: bool) {
        let _ = self.tx.send(Msg::Lock(locked));
    }

    /// Whether the controller's input is recorded.
    pub fn records_input(&self) -> bool {
        self.shared.input
    }

    /// PTY output as received at `at`, in records of at most 64 KiB.
    pub fn output(&self, at: Instant, data: &[u8]) {
        let t_us = self.t_us(at);
        for piece in data.chunks(salsa_rec::MAX_OUTPUT_RECORD) {
            self.push(t_us, kind::OUTPUT, piece.to_vec());
        }
    }

    /// An event record: `{"event": NAME, …}`.
    pub fn event(&self, at: Instant, event: serde_json::Value) {
        self.push(self.t_us(at), kind::EVENT, event.to_string().into_bytes());
    }

    /// A record of `kind` at `t_us`.
    pub fn push(&self, t_us: u64, kind: u8, payload: Vec<u8>) {
        let size = record_size(payload.len());
        let mut gate = lock(&self.shared.gate);
        if gate.ended {
            return;
        }
        if gate.pending + size > MAX_PENDING {
            gate.lost_records += 1;
            gate.lost_bytes += size as u64;
            gate.unreported.0 += 1;
            gate.unreported.1 += size as u64;
            // The first of a run wakes a recorder that sleeps with nothing waiting.
            if gate.unreported.0 == 1 {
                let _ = self.tx.send(Msg::Lost);
            }
            return;
        }
        let arrived = Instant::now();
        if gate.unreported.0 > 0 {
            let (records, bytes) = std::mem::take(&mut gate.unreported);
            tracing::warn!(records, bytes, "recording lost records");
            let lost = json!({"records": records, "bytes": bytes})
                .to_string()
                .into_bytes();
            gate.admit(lost.len());
            let _ = self.tx.send(Msg::Record {
                t_us,
                kind: kind::LOST,
                payload: lost,
                arrived,
            });
        }
        gate.admit(payload.len());
        gate.output_bytes += output_bytes(kind, payload.len());
        let _ = self.tx.send(Msg::Record {
            t_us,
            kind,
            payload,
            arrived,
        });
    }

    /// The recording's last record, the `end` event; records after it are dropped.
    pub fn end(&self, at: Instant, end: &End) {
        let payload = end.event().to_string().into_bytes();
        let mut gate = lock(&self.shared.gate);
        if gate.ended {
            return;
        }
        gate.ended = true;
        gate.admit(payload.len());
        let _ = self.tx.send(Msg::End {
            t_us: self.t_us(at),
            payload,
        });
    }

    /// The dev stall (`Query::StallSpool`): while true, nothing is written or synced.
    pub fn stall(&self, stalled: bool) {
        let was = self.shared.stalled.swap(stalled, Ordering::SeqCst);
        if stalled && !was {
            tracing::warn!("spool stalled (dev fault)");
        } else if !stalled && was {
            tracing::info!("spool resumed (dev fault)");
        }
    }

    /// The answer to the recorder's dev queries, `Recording` and `StallSpool`: the counters, or
    /// `null` from a session that doesn't record.
    pub fn answer(recorder: Option<&Self>, query: salsa_ipc::Query) -> String {
        let Some(r) = recorder else {
            return "null".to_owned();
        };
        if let salsa_ipc::Query::StallSpool(stalled) = query {
            r.stall(stalled);
        }
        r.status_json()
    }

    /// The counters, as `Query::Recording` answers.
    pub fn status_json(&self) -> String {
        let s = &self.shared;
        // Both at once, as [`Thread::written`] changes them: a record is waiting or durable,
        // never both.
        let gate = lock(&s.gate);
        let stats = lock(&s.stats);
        json!({
            "recording": s.id,
            "mode": s.mode.as_str(),
            "input": s.input,
            "freeze_after_s": s.freeze_after_s,
            "records": gate.records,
            "output_bytes": gate.output_bytes,
            "durable_records": stats.durable_records,
            "durable_output_bytes": stats.durable_output_bytes,
            "segments": stats.segments,
            "pending_bytes": gate.pending,
            "lag_ms": stats.lag_ms,
            "frozen": s.frozen.load(Ordering::Relaxed),
            "stalled": s.stalled.load(Ordering::Relaxed),
            "lost_records": gate.lost_records,
            "lost_bytes": gate.lost_bytes,
        })
        .to_string()
    }

    /// Record bytes waiting to be durable.
    pub fn pending_bytes(&self) -> usize {
        lock(&self.shared.gate).pending
    }

    /// `fail_closed`'s N, in seconds.
    pub fn freeze_after_s(&self) -> u32 {
        self.shared.freeze_after_s
    }

    /// fdatasync calls so far (tests).
    pub fn syncs(&self) -> u64 {
        self.shared.syncs.load(Ordering::Relaxed)
    }
}

/// A sealed segment on its way to the disk.
struct InFlight {
    records: u32,
    output_bytes: u64,
    plain_bytes: usize,
    /// Its earliest record time.
    t_first_us: u64,
}

/// The recorder thread's state.
struct Thread {
    shared: Arc<Shared>,
    sealer: Sealer,
    segments: Sender<Vec<u8>>,
    hooks: Hooks,
    start: Instant,
    policy: LagPolicy,
    /// The open segment's plaintext, records and times (earliest, latest).
    open: Vec<u8>,
    open_records: u32,
    open_t: (u64, u64),
    open_output: u64,
    /// When its first record arrived.
    open_since: Option<Instant>,
    /// Sealed and not yet durable, oldest first.
    in_flight: VecDeque<InFlight>,
    pool: Vec<Vec<u8>>,
    /// When the end was sealed.
    ended: Option<Instant>,
    last_sealed: bool,
    /// The last lag check found no record waiting and nothing to report, and no message has
    /// come since: the next check waits for one.
    quiet: bool,
}

impl Thread {
    fn run(&mut self, rx: Receiver<Msg>) {
        let mut next_check = Instant::now() + LAG_CHECK;
        let mut disconnected = false;
        loop {
            let now = Instant::now();
            let mut deadline = (!self.quiet).then_some(next_check);
            for at in [
                self.open_since.map(|since| since + SEAL_AFTER),
                self.ended.map(|ended| ended + FINAL_WRITE),
            ] {
                deadline = match (deadline, at) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
            }
            let received = match deadline {
                Some(deadline) if disconnected => {
                    std::thread::sleep(deadline.saturating_duration_since(now));
                    Err(RecvTimeoutError::Timeout)
                }
                Some(deadline) => rx.recv_timeout(deadline.saturating_duration_since(now)),
                // Nothing waits and nothing is due: until the next message.
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            if received.is_ok() {
                self.quiet = false;
            }
            match received {
                Ok(message) => {
                    let record = matches!(message, Msg::Record { .. });
                    self.take(message);
                    if record {
                        // The records behind it are taken with it; and those that come in the
                        // next moment are taken together after it, the thread asleep meanwhile
                        // and not woken by each ([`NAP`]).
                        while let Ok(more) = rx.try_recv() {
                            self.take(more);
                        }
                        std::thread::sleep(NAP);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    // Every handle is gone without an end: what is open goes out unflagged.
                    disconnected = true;
                    if self.ended.is_none() {
                        self.seal(false);
                        self.ended = Some(Instant::now());
                    }
                }
            }
            let now = Instant::now();
            if self
                .open_since
                .is_some_and(|since| now >= since + SEAL_AFTER)
            {
                self.seal(false);
            }
            if !self.quiet && now >= next_check {
                self.check_lag(now);
                next_check = now + LAG_CHECK;
                // With no record waiting the lag is zero until one comes; a policy that is
                // over its limit still has its catching up to say at the next check.
                self.quiet = self.in_flight.is_empty()
                    && self.open_records == 0
                    && self.ended.is_none()
                    && !self.policy.over;
            }
            if let Some(ended) = self.ended {
                let complete = self.in_flight.is_empty();
                if complete || now >= ended + FINAL_WRITE {
                    let stats = lock(&self.shared.stats);
                    tracing::info!(
                        segments = stats.segments,
                        records = stats.durable_records,
                        complete = complete && self.last_sealed,
                        "recording ended"
                    );
                    return;
                }
            }
        }
    }

    /// One message from a [`Recorder`] or the spool's writer.
    fn take(&mut self, message: Msg) {
        match message {
            Msg::Record {
                t_us,
                kind,
                payload,
                arrived,
            } => {
                if self.ended.is_none() {
                    self.add(t_us, kind, &payload, arrived);
                } else {
                    // Taken before a failure ended the recording: it goes nowhere.
                    let mut gate = lock(&self.shared.gate);
                    gate.pending = gate.pending.saturating_sub(record_size(payload.len()));
                }
            }
            Msg::End { t_us, payload } => self.finish(t_us, &payload),
            Msg::Written { buffers } => self.written(buffers),
            Msg::Lock(locked) => self.lock(locked),
            Msg::Lost => {}
        }
    }

    /// Adds a record to the open segment, sealing it at [`SEGMENT_BYTES`].
    fn add(&mut self, t_us: u64, kind: u8, payload: &[u8], arrived: Instant) {
        self.append(t_us, kind, payload);
        self.open_output += output_bytes(kind, payload.len());
        self.open_since.get_or_insert(arrived);
        if self.open.len() >= SEGMENT_BYTES {
            self.seal(false);
        }
    }

    /// Encodes a record into the open segment.
    fn append(&mut self, t_us: u64, kind: u8, payload: &[u8]) {
        salsa_rec::encode_record(&mut self.open, t_us, kind, payload);
        self.open_records += 1;
        self.open_t = (self.open_t.0.min(t_us), self.open_t.1.max(t_us));
    }

    /// The edge's freeze, or its end (`locking: fail_closed`): the state, a `locking` notice to
    /// the edge, and the event in the recording. Nothing once the recording has ended.
    fn lock(&mut self, locked: bool) {
        if self.ended.is_some() || self.shared.locked.swap(locked, Ordering::SeqCst) == locked {
            return;
        }
        (self.hooks.edge)(FromAdapter::Notice(Notice {
            kind: "locking".into(),
            allowed: !locked,
            count: 1,
            detail: None,
            controller_only: false,
        }));
        let event = if locked {
            "input_frozen"
        } else {
            "input_resumed"
        };
        let payload = json!({"event": event, "reason": "locking"}).to_string();
        self.add_own(kind::EVENT, payload.as_bytes());
        if locked {
            tracing::warn!("the node is fenced: input frozen");
        } else {
            tracing::info!("the fence lifted: input resumed");
        }
    }

    /// One of the recorder's own records (the freeze events, a failure's end), counted as
    /// captured.
    fn add_own(&mut self, kind: u8, payload: &[u8]) {
        let t_us = Instant::now()
            .saturating_duration_since(self.start)
            .as_micros() as u64;
        lock(&self.shared.gate).admit(payload.len());
        self.add(t_us, kind, payload, Instant::now());
    }

    /// Seals the open segment, if it holds anything, and hands it to the writer.
    fn seal(&mut self, last: bool) {
        if self.open_records == 0 {
            return;
        }
        let meta = SegmentMeta {
            t_first_us: self.open_t.0,
            t_last_us: self.open_t.1,
            records: self.open_records,
            last,
        };
        let mut buf = self.pool.pop().unwrap_or_default();
        buf.clear();
        self.sealer.seal(&self.open, meta, &mut buf);
        self.in_flight.push_back(InFlight {
            records: self.open_records,
            output_bytes: self.open_output,
            plain_bytes: self.open.len(),
            t_first_us: self.open_t.0,
        });
        let _ = self.segments.send(buf);
        self.open.clear();
        // A burst (a large paste) grew it: give that back.
        if self.open.capacity() > 2 * SEGMENT_BYTES {
            self.open = Vec::new();
        }
        self.open_records = 0;
        self.open_t = (u64::MAX, 0);
        self.open_output = 0;
        self.open_since = None;
        self.last_sealed = last;
    }

    /// The end event, in a segment flagged `last`.
    fn finish(&mut self, t_us: u64, payload: &[u8]) {
        if self.ended.is_some() {
            return;
        }
        self.append(t_us, kind::EVENT, payload);
        self.seal(true);
        self.ended = Some(Instant::now());
    }

    /// The writer made `buffers.len()` more segments durable. The counters say so all at once.
    fn written(&mut self, buffers: Vec<Vec<u8>>) {
        let now = Instant::now();
        {
            let mut gate = lock(&self.shared.gate);
            let mut stats = lock(&self.shared.stats);
            let mut released = 0;
            for _ in 0..buffers.len() {
                let Some(seg) = self.in_flight.pop_front() else {
                    break;
                };
                stats.segments += 1;
                stats.durable_records += u64::from(seg.records);
                stats.durable_output_bytes += seg.output_bytes;
                released += seg.plain_bytes;
            }
            gate.pending = gate.pending.saturating_sub(released);
            stats.lag_ms = self.lag(now).as_millis() as u64;
        }
        for buf in buffers {
            if self.pool.len() < KEEP_BUFFERS && buf.capacity() <= 2 * SEGMENT_BYTES {
                self.pool.push(buf);
            }
        }
        self.check_lag(now);
    }

    /// How old the oldest record that isn't durable is.
    fn lag(&self, now: Instant) -> Duration {
        let now_us = now.saturating_duration_since(self.start).as_micros() as u64;
        let oldest = self
            .in_flight
            .iter()
            .map(|s| s.t_first_us)
            .chain((self.open_records > 0).then_some(self.open_t.0))
            .min();
        Duration::from_micros(oldest.map_or(0, |t| now_us.saturating_sub(t)))
    }

    /// Measures the lag, and acts on what it means.
    fn check_lag(&mut self, now: Instant) {
        let lag = self.lag(now);
        let lag_ms = lag.as_millis() as u64;
        lock(&self.shared.stats).lag_ms = lag_ms;
        if self.ended.is_some() {
            return;
        }
        let lost = lock(&self.shared.gate).lost_records > 0;
        let Some(action) = self.policy.observe(lag, lost) else {
            return;
        };
        match action {
            Action::Behind => tracing::warn!(lag_ms, "recording behind"),
            Action::CaughtUp => tracing::info!(lag_ms, "recording caught up"),
            Action::Freeze | Action::Resume => {
                let frozen = action == Action::Freeze;
                self.shared.frozen.store(frozen, Ordering::SeqCst);
                (self.hooks.edge)(FromAdapter::Notice(Notice {
                    kind: "recording".into(),
                    allowed: !frozen,
                    count: 1,
                    detail: None,
                    controller_only: false,
                }));
                let event = if frozen {
                    "input_frozen"
                } else {
                    "input_resumed"
                };
                let payload = json!({"event": event, "lag_ms": lag_ms}).to_string();
                self.add_own(kind::EVENT, payload.as_bytes());
                if frozen {
                    tracing::warn!(lag_ms, "recording froze input");
                } else {
                    tracing::info!(lag_ms, "recording resumed input");
                }
            }
            Action::Fail(reason) => {
                tracing::error!(reason = reason.as_str(), lag_ms, "recording failed");
                let message = match reason {
                    FailReason::Lag => {
                        format!("the session's recording fell {} s behind", lag_ms / 1000)
                    }
                    FailReason::Lost => "the session's recording lost records".to_owned(),
                };
                // Input stays frozen until the session is gone.
                self.shared.frozen.store(true, Ordering::SeqCst);
                let payload = End::RecordingFailed.event().to_string();
                {
                    let mut gate = lock(&self.shared.gate);
                    gate.ended = true;
                    gate.admit(payload.len());
                }
                let t_us = now.saturating_duration_since(self.start).as_micros() as u64;
                self.finish(t_us, payload.as_bytes());
                (self.hooks.edge)(FromAdapter::Failed {
                    code: FailCode::RecordingFailed,
                    message,
                });
                (self.hooks.stop)();
            }
        }
    }
}

/// The writer thread: writes each batch of sealed segments in order, then syncs once.
fn write_segments(file: File, segments: Receiver<Vec<u8>>, back: Sender<Msg>, shared: &Shared) {
    let mut logged = HashSet::new();
    let mut fail = |what: &str, e: &std::io::Error| {
        if logged.insert((what.to_owned(), e.kind())) {
            tracing::warn!(error = %format!("{what}: {e}"), "recording write failed");
        }
        std::thread::sleep(RETRY_AFTER);
    };
    let wait_unstalled = || {
        while shared.stalled.load(Ordering::SeqCst) {
            std::thread::sleep(STALL_POLL);
        }
    };
    while let Ok(first) = segments.recv() {
        // A stall holds the batch; what was sealed meanwhile joins it.
        wait_unstalled();
        let mut batch = vec![first];
        batch.extend(segments.try_iter());
        for seg in &batch {
            let mut done = 0;
            while done < seg.len() {
                wait_unstalled();
                match (&file).write(&seg[done..]) {
                    Ok(0) => fail("write", &std::io::ErrorKind::WriteZero.into()),
                    Ok(n) => done += n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => fail("write", &e),
                }
            }
        }
        loop {
            wait_unstalled();
            match file.sync_data() {
                Ok(()) => break,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => fail("fdatasync", &e),
            }
        }
        shared.syncs.fetch_add(1, Ordering::Relaxed);
        if back.send(Msg::Written { buffers: batch }).is_err() {
            return;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;
    use std::sync::mpsc::TryRecvError;

    use salsa_ipc::Secret;
    use salsa_rec::{Header, HeaderKey};

    use super::*;

    pub(crate) const ID: &str = "s-0123456789abcdef01234567";
    pub(crate) const KEY: [u8; 32] = [5; 32];

    /// A recording file with its header, opened for appending, and the setup for it.
    pub(crate) fn recording(
        dir: &Path,
        mode: RecordingMode,
    ) -> (std::path::PathBuf, File, RecordingSetup) {
        let header = Header {
            recording: ID.into(),
            kind: "terminal".into(),
            target: "t".into(),
            ssh_user: "u".into(),
            principal: "dev".into(),
            user: None,
            started_at: "2026-11-06T12:00:00Z".into(),
            cols: 80,
            rows: 24,
            mode: mode.as_str().into(),
            input: false,
            freeze_after_s: 5,
            key: HeaderKey {
                alg: "A256GCM".into(),
                kek: "rk-0000000000000000".into(),
                wrapped: salsa_rec::encode_wrapped(&[0; 60]),
            },
        };
        let path = dir.join(format!("{ID}.rec"));
        let bytes = header.to_bytes();
        std::fs::write(&path, &bytes).unwrap();
        let file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        let setup = RecordingSetup {
            key: Secret::new(KEY.to_vec()),
            header_sha256: salsa_rec::sha256(&bytes),
            mode,
            input: false,
            freeze_after_s: 5,
        };
        (path, file, setup)
    }

    /// The positions a finished recording's `pointer` records hold, in order.
    pub(crate) fn recorded_pointers(path: &Path) -> Vec<(u16, u16)> {
        let data = std::fs::read(path).unwrap();
        let mut out = Vec::new();
        salsa_rec::verify(
            &data,
            ID,
            |_| Ok(salsa_rec::DataKey::from_bytes(&KEY).unwrap()),
            |rec| {
                assert_ne!(rec.kind, kind::INPUT, "a desktop records no keys");
                if rec.kind == kind::POINTER {
                    match salsa_proto::cursor::CursorMessage::decode(rec.payload) {
                        Ok(salsa_proto::cursor::CursorMessage::CursorPosition { x, y }) => {
                            out.push((x, y))
                        }
                        other => panic!("a pointer record that isn't a CursorPosition: {other:?}"),
                    }
                }
            },
        )
        .unwrap();
        out
    }

    /// Hooks that keep what they're given.
    pub(crate) fn capture_hooks() -> (Hooks, Receiver<FromAdapter>, Arc<AtomicBool>) {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let stopped = Arc::new(AtomicBool::new(false));
        let stop = stopped.clone();
        let hooks = Hooks {
            edge: Box::new(move |m| {
                let _ = lock(&tx).send(m);
            }),
            stop: Box::new(move || stop.store(true, Ordering::SeqCst)),
        };
        (hooks, rx, stopped)
    }

    fn status(r: &Recorder) -> serde_json::Value {
        serde_json::from_str(&r.status_json()).unwrap()
    }

    /// Waits up to 5 s for `f`.
    pub(crate) fn until(what: &str, f: impl Fn() -> bool) {
        let start = Instant::now();
        while !f() {
            assert!(start.elapsed() < Duration::from_secs(5), "never: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The file's records, verified, and whether it is complete.
    fn read(path: &Path) -> (Vec<(u8, Vec<u8>)>, salsa_rec::Verified) {
        let data = std::fs::read(path).unwrap();
        let mut records = Vec::new();
        let v = salsa_rec::verify(
            &data,
            ID,
            |_| Ok(DataKey::from_bytes(&KEY).unwrap()),
            |r| records.push((r.kind, r.payload.to_vec())),
        )
        .unwrap();
        (records, v)
    }

    #[test]
    fn recorder_seals_writes_and_syncs() {
        let dir = tempfile::tempdir().unwrap();
        let (path, file, setup) = recording(dir.path(), RecordingMode::BestEffort);
        let header_len = std::fs::metadata(&path).unwrap().len();
        let (hooks, _edge, _stopped) = capture_hooks();
        let (r, done) = Recorder::start(ID, file, setup, hooks).unwrap();

        // One small record waits in memory. The disk is stalled meanwhile, so that however long
        // this thread is kept waiting, nothing is durable yet.
        r.stall(true);
        let pushed = Instant::now();
        r.output(pushed, b"hello\r\n");
        let s = status(&r);
        assert_eq!(s["records"], 1);
        assert_eq!(s["output_bytes"], 7);
        assert_eq!(s["segments"], 0);
        assert_eq!(s["pending_bytes"], salsa_rec::record_size(7));
        assert_eq!(std::fs::metadata(&path).unwrap().len(), header_len);
        // Sealing by age: it is written SEAL_AFTER after it came, not sooner, and synced.
        r.stall(false);
        until("the first segment is written", || {
            std::fs::metadata(&path).unwrap().len() > header_len
        });
        assert!(pushed.elapsed() >= SEAL_AFTER, "sealed too early");
        until("the first segment is durable", || {
            status(&r)["segments"] == 1
        });
        let s = status(&r);
        assert_eq!(s["durable_records"], 1);
        assert_eq!(s["durable_output_bytes"], 7);
        assert_eq!(s["pending_bytes"], 0);
        assert_eq!(s["lag_ms"], 0);
        assert_eq!(r.syncs(), 1);

        // Sealing by size: a segment is sealed as soon as its plaintext reaches 64 KiB.
        let piece = vec![b'x'; 40 * 1024];
        r.output(Instant::now(), &piece);
        r.output(Instant::now(), &piece);
        until("the size-sealed segment is durable", || {
            status(&r)["segments"] == 2
        });
        let (records, _) = read(&path);
        assert_eq!(records.len(), 3);

        // One fdatasync per batch: three segments written while stalled go out with one sync.
        r.stall(true);
        let syncs = r.syncs();
        let stalled = Instant::now();
        for _ in 0..3 {
            r.output(Instant::now(), &vec![b'y'; SEGMENT_BYTES]);
        }
        // The lag grows while they wait; the recorder has sealed all three by the time it says so.
        let sent = stalled.elapsed().as_millis() as u64;
        until("the lag is counted", || {
            status(&r)["lag_ms"].as_u64().unwrap() >= sent + 200
        });
        let s = status(&r);
        assert_eq!(s["segments"], 2);
        assert_eq!(s["stalled"], true);
        r.stall(false);
        until("the batch is durable", || status(&r)["segments"] == 5);
        assert_eq!(r.syncs(), syncs + 1);
        let s = status(&r);
        assert_eq!(s["durable_output_bytes"], 7 + 80 * 1024 + 3 * SEGMENT_BYTES);
        assert_eq!(s["pending_bytes"], 0);

        // The end: in a segment flagged last, written within FINAL_WRITE; then nothing more.
        r.push(r.t_us(Instant::now()), kind::RESIZE, vec![0, 100, 0, 30]);
        let ended = Instant::now();
        r.end(
            ended,
            &End::Exit {
                status: Some(0),
                signal: None,
            },
        );
        r.output(Instant::now(), b"after the end");
        // Within FINAL_WRITE, and some slack for a busy machine.
        done.recv_timeout(FINAL_WRITE + Duration::from_millis(500))
            .unwrap();
        assert!(ended.elapsed() < FINAL_WRITE + Duration::from_millis(500));
        let (records, v) = read(&path);
        assert!(v.complete);
        assert_eq!(v.segments, 6);
        let (kind, last) = records.last().unwrap();
        assert_eq!(*kind, kind::EVENT);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(last).unwrap(),
            json!({"event": "end", "reason": "exit", "exit_status": 0})
        );
        assert_eq!(
            records[records.len() - 2],
            (kind::RESIZE, vec![0, 100, 0, 30])
        );
        assert_eq!(status(&r)["records"], 8);
    }

    /// Records that come faster than the recorder looks (it sleeps [`NAP`] after one, and takes
    /// what came meanwhile together) are all recorded, in their order and with their own
    /// times, and the end after them ends the recording as ever.
    #[test]
    fn records_that_come_while_the_recorder_sleeps_are_taken_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let (path, file, setup) = recording(dir.path(), RecordingMode::BestEffort);
        let (hooks, _edge, _stopped) = capture_hooks();
        let (r, done) = Recorder::start(ID, file, setup, hooks).unwrap();
        // Three bursts, a nap and more apart: 600 records of a few bytes, about 50 µs apart.
        for burst in 0..3u32 {
            for i in 0..200u32 {
                let n = burst * 200 + i;
                r.push(u64::from(n) * 10, kind::OUTPUT, n.to_be_bytes().to_vec());
                std::thread::sleep(Duration::from_micros(50));
            }
            std::thread::sleep(NAP * 3);
        }
        r.end(
            Instant::now(),
            &End::Exit {
                status: Some(0),
                signal: None,
            },
        );
        done.recv_timeout(FINAL_WRITE + Duration::from_millis(500))
            .unwrap();
        let data = std::fs::read(&path).unwrap();
        let mut records = Vec::new();
        let v = salsa_rec::verify(
            &data,
            ID,
            |_| Ok(DataKey::from_bytes(&KEY).unwrap()),
            |rec| records.push((rec.t_us, rec.kind, rec.payload.to_vec())),
        )
        .unwrap();
        assert!(v.complete);
        assert_eq!(records.len(), 601);
        for (n, (t_us, kind, payload)) in records[..600].iter().enumerate() {
            assert_eq!(
                (*t_us, *kind, &payload[..]),
                (n as u64 * 10, kind::OUTPUT, &(n as u32).to_be_bytes()[..])
            );
        }
        assert_eq!(records[600].1, kind::EVENT);
        let s = status(&r);
        assert_eq!(
            (s["records"].clone(), s["durable_records"].clone()),
            (json!(601), json!(601))
        );
    }

    #[test]
    fn recorder_holds_records_while_stalled_and_drops_past_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        let (path, file, setup) = recording(dir.path(), RecordingMode::BestEffort);
        let header_len = std::fs::metadata(&path).unwrap().len();
        let (hooks, _edge, _stopped) = capture_hooks();
        let (r, done) = Recorder::start(ID, file, setup, hooks).unwrap();

        // A stall holds every write.
        r.stall(true);
        for i in 0..10u8 {
            r.output(Instant::now(), &[b'0' + i; 1000]);
            std::thread::sleep(Duration::from_millis(40));
        }
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(std::fs::metadata(&path).unwrap().len(), header_len);
        assert_eq!(status(&r)["segments"], 0);

        // Past MAX_PENDING, records are dropped and counted.
        let big = vec![b'z'; 60 * 1024];
        let fits = (MAX_PENDING - status(&r)["pending_bytes"].as_u64().unwrap() as usize)
            / salsa_rec::record_size(big.len());
        for _ in 0..fits + 5 {
            r.output(Instant::now(), &big);
        }
        let s = status(&r);
        assert_eq!(s["lost_records"], 5, "{s}");
        assert_eq!(s["lost_bytes"], 5 * salsa_rec::record_size(big.len()));
        assert!(s["pending_bytes"].as_u64().unwrap() as usize <= MAX_PENDING);

        // The resume writes them all, in order; the next record that fits follows a lost record.
        r.stall(false);
        until("the backlog is durable", || {
            status(&r)["pending_bytes"] == 0
        });
        r.output(Instant::now(), b"next");
        r.end(Instant::now(), &End::Closed);
        done.recv_timeout(FINAL_WRITE + Duration::from_millis(500))
            .unwrap();
        let (records, v) = read(&path);
        assert!(v.complete);
        for (i, (kind, data)) in records[..10].iter().enumerate() {
            assert_eq!(
                (*kind, data.as_slice()),
                (kind::OUTPUT, &[b'0' + i as u8; 1000][..])
            );
        }
        assert_eq!(records.len(), 10 + fits + 3);
        assert!(
            records[10..10 + fits]
                .iter()
                .all(|(k, d)| *k == kind::OUTPUT && *d == big)
        );
        let (kind, lost) = &records[10 + fits];
        assert_eq!(*kind, kind::LOST);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(lost).unwrap(),
            json!({"records": 5, "bytes": 5 * salsa_rec::record_size(big.len())})
        );
        assert_eq!(records[11 + fits], (kind::OUTPUT, b"next".to_vec()));
        assert_eq!(records[12 + fits].0, kind::EVENT);

        // A session that ends while stalled stays incomplete.
        let dir = tempfile::tempdir().unwrap();
        let (path, file, setup) = recording(dir.path(), RecordingMode::BestEffort);
        let (hooks, _edge, _stopped) = capture_hooks();
        let (r, done) = Recorder::start(ID, file, setup, hooks).unwrap();
        r.output(Instant::now(), b"lost to the stall");
        r.stall(true);
        // Read before the end is sent: the recorder counts from when it takes it.
        let ended = Instant::now();
        r.end(ended, &End::Closed);
        // It waits FINAL_WRITE for the final write, then gives up.
        assert_eq!(
            done.recv_timeout(Duration::from_millis(500)),
            Err(RecvTimeoutError::Timeout)
        );
        done.recv_timeout(FINAL_WRITE).unwrap();
        assert!(ended.elapsed() >= FINAL_WRITE);
        let (_, v) = read(&path);
        assert!(!v.complete);
        assert_eq!(v.segments, 0);
    }

    #[test]
    fn fail_closed_freezes_then_ends() {
        let s = Duration::from_secs;
        let ms = Duration::from_millis;
        // Freezing at N, and resuming below it; then ending at 2N.
        let mut p = LagPolicy::new(RecordingMode::FailClosed, 30);
        assert_eq!(p.observe(s(0), false), None);
        assert_eq!(p.observe(ms(29_999), false), None);
        assert_eq!(p.observe(s(30), false), Some(Action::Freeze));
        assert_eq!(p.observe(s(31), false), None);
        assert_eq!(p.observe(ms(29_999), false), Some(Action::Resume));
        assert_eq!(p.observe(s(1), false), None);
        assert_eq!(p.observe(s(45), false), Some(Action::Freeze));
        assert_eq!(p.observe(ms(59_999), false), None);
        assert_eq!(p.observe(s(60), false), Some(Action::Fail(FailReason::Lag)));
        // Once failed, nothing more.
        assert_eq!(p.observe(s(0), false), None);
        assert_eq!(p.observe(s(90), true), None);
        // A jump straight past 2N ends it at once.
        let mut p = LagPolicy::new(RecordingMode::FailClosed, 5);
        assert_eq!(p.observe(s(11), false), Some(Action::Fail(FailReason::Lag)));
        // The first loss ends it, whatever the lag.
        let mut p = LagPolicy::new(RecordingMode::FailClosed, 30);
        assert_eq!(p.observe(s(0), true), Some(Action::Fail(FailReason::Lost)));
        let mut p = LagPolicy::new(RecordingMode::FailClosed, 30);
        assert_eq!(p.observe(s(31), false), Some(Action::Freeze));
        assert_eq!(p.observe(s(32), true), Some(Action::Fail(FailReason::Lost)));
        // best_effort never freezes or ends: it says when it falls behind and catches up.
        let mut p = LagPolicy::new(RecordingMode::BestEffort, 30);
        assert_eq!(p.observe(s(29), false), None);
        assert_eq!(p.observe(s(30), false), Some(Action::Behind));
        assert_eq!(p.observe(s(600), false), None);
        assert_eq!(p.observe(s(600), true), None);
        assert_eq!(p.observe(s(1), false), Some(Action::CaughtUp));
        assert_eq!(p.observe(s(1), true), None);
        // The end events' JSON.
        assert_eq!(
            End::OpenFailed(FailCode::AuthFailed).event(),
            json!({"event": "end", "reason": "open_failed", "code": "auth_failed"})
        );
        assert_eq!(
            End::Exit {
                status: None,
                signal: Some("KILL".into())
            }
            .event(),
            json!({"event": "end", "reason": "exit", "exit_signal": "KILL"})
        );
    }

    #[test]
    fn fail_closed_freezes_and_fails_a_stalled_recorder() {
        let dir = tempfile::tempdir().unwrap();
        let (path, file, mut setup) = recording(dir.path(), RecordingMode::FailClosed);
        setup.freeze_after_s = 1;
        let (hooks, edge, stopped) = capture_hooks();
        let (r, done) = Recorder::start(ID, file, setup, hooks).unwrap();
        r.stall(true);
        r.output(Instant::now(), b"held");
        until("input freezes", || r.frozen());
        // The recorder sets `frozen` and then sends the notice: wait for it.
        match edge.recv_timeout(Duration::from_secs(5)).unwrap() {
            FromAdapter::Notice(n) => {
                assert_eq!(
                    (n.kind.as_str(), n.allowed, n.count),
                    ("recording", false, 1)
                )
            }
            other => panic!("{other:?}"),
        }
        r.stall(false);
        until("input resumes", || !r.frozen());
        match edge.recv_timeout(Duration::from_secs(5)).unwrap() {
            FromAdapter::Notice(n) => assert!(n.allowed),
            other => panic!("{other:?}"),
        }
        until("the events are durable", || {
            status(&r)["pending_bytes"] == 0
        });
        r.stall(true);
        r.output(Instant::now(), b"held again");
        until("the session is stopped", || stopped.load(Ordering::SeqCst));
        assert!(matches!(edge.try_recv().unwrap(), FromAdapter::Notice(_)));
        match edge.try_recv().unwrap() {
            FromAdapter::Failed { code, message } => {
                assert_eq!(code, FailCode::RecordingFailed);
                assert!(
                    message.starts_with("the session's recording fell 2 s behind"),
                    "{message}"
                );
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(edge.try_recv().err(), Some(TryRecvError::Empty));
        assert!(r.frozen());
        done.recv_timeout(FINAL_WRITE + Duration::from_millis(500))
            .unwrap();
        let (records, v) = read(&path);
        assert!(!v.complete, "stalled: the end stays unwritten");
        let events: Vec<String> = records
            .iter()
            .filter(|(k, _)| *k == kind::EVENT)
            .map(|(_, p)| {
                serde_json::from_slice::<serde_json::Value>(p).unwrap()["event"].to_string()
            })
            .collect();
        assert_eq!(events, ["\"input_frozen\"", "\"input_resumed\""]);
    }

    /// The outage model's freeze (`ToAdapter::Lock`): the edge's lock freezes input whatever the
    /// recording's mode, says so once a change with a `locking` notice, records it, and leaves
    /// the recording's own freeze alone.
    #[test]
    fn the_edge_s_lock_freezes_input_and_says_so_once() {
        let dir = tempfile::tempdir().unwrap();
        let (path, file, setup) = recording(dir.path(), RecordingMode::BestEffort);
        let (hooks, edge, stopped) = capture_hooks();
        let (r, done) = Recorder::start(ID, file, setup, hooks).unwrap();
        assert!(!r.frozen());
        let notice = |allowed: bool| match edge.recv_timeout(Duration::from_secs(5)).unwrap() {
            FromAdapter::Notice(n) => assert_eq!(
                (
                    n.kind.as_str(),
                    n.allowed,
                    n.count,
                    n.detail,
                    n.controller_only
                ),
                ("locking", allowed, 1, None, false)
            ),
            other => panic!("{other:?}"),
        };
        r.lock(true);
        notice(false);
        assert!(r.frozen());
        // Told again: nothing more is said.
        r.lock(true);
        r.lock(false);
        notice(true);
        assert!(!r.frozen());
        r.lock(false);
        r.lock(true);
        notice(false);
        assert!(r.frozen());
        assert!(!stopped.load(Ordering::SeqCst), "a lock stops nothing");
        r.end(Instant::now(), &End::Closed);
        // After the end a lock is nothing.
        r.lock(false);
        done.recv_timeout(FINAL_WRITE + Duration::from_millis(500))
            .unwrap();
        assert!(
            edge.try_recv().is_err(),
            "a lock after the end said something"
        );
        let (records, v) = read(&path);
        assert!(v.complete);
        let events: Vec<(String, String)> = records
            .iter()
            .filter(|(k, _)| *k == kind::EVENT)
            .map(|(_, p)| serde_json::from_slice::<serde_json::Value>(p).unwrap())
            .filter(|e| e["event"] != "end")
            .map(|e| (e["event"].to_string(), e["reason"].to_string()))
            .collect();
        let locking = |event: &str| (format!("\"{event}\""), "\"locking\"".to_owned());
        assert_eq!(
            events,
            [
                locking("input_frozen"),
                locking("input_resumed"),
                locking("input_frozen")
            ]
        );
    }
}
