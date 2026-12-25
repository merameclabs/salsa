//! The engine thread: the session's authoritative terminal (`salsa_term`), its input, and
//! per-viewer diffs, acks and pacing.
//!
//! One thread owns the terminal (libghostty-vt's handles are `!Send`). It takes PTY output and
//! the edge's viewer messages from one channel, feeds the output as fast as it arrives, and sends
//! each attached viewer a diff against the screen it was last sent:
//!
//! - **Input first:** keys, pastes, mouse events and focus changes arrive on an [`InputLane`],
//!   apart from the channel, and are encoded here from the engine's live state. The lane is
//!   drained at the top of every loop iteration and before each feed piece of at most
//!   [`FEED_PIECE`] bytes, so no input waits behind more than one piece of output.
//! - **Bounded output queue:** the SSH reader queues at most [`PTY_BACKLOG`] bytes of output
//!   that the engine hasn't fed ([`Backlog`]), so what still comes after a Ctrl-C is bounded by
//!   that and the SSH window, however far a busy machine leaves the engine behind.
//! - **Burst end:** once the screen changes, after the PTY has been quiet for [`Pacing::quiet`],
//!   or [`Pacing::max_delay`] after the first unsent change, whichever comes first.
//! - **Streams:** a change that no input is near ([`Pacing::input_grace`]) and that comes
//!   within [`Pacing::stream_interval`] of the viewer's last diff waits until that interval
//!   after it: 20 diffs a second at most for output nobody is typing at, since each diff's
//!   headers on the wire (about 100 bytes) cost more than the line of text it carries. An echo, a command's
//!   output after its Enter, a resize or a new theme, and the first change after a quiet spell
//!   go as before.
//! - **Backpressure:** a viewer with [`Pacing::congested_unacked`] unacknowledged diffs, or
//!   [`Pacing::congested_bytes`] queued at the edge, waits at least clamp(SRTT/2, 20 ms, 250 ms)
//!   between diffs.
//! - **Catching up:** one diff scrolls at most 2 × rows lines into a client's scrollback. A
//!   viewer further behind, after a burst like `seq 1 300`, gets a run of diffs through the
//!   engine's history (`Terminal::catch_up`), paced as above, so that its scrollback misses no
//!   line. It skips to the newest lines instead when the history no longer holds them (a
//!   flood), when the edge reports it congested, or once the newest change has waited
//!   [`Pacing::catch_up_for`]: lines are skipped only under congestion, and the diff that skips
//!   them carries a gap.
//! - **Synchronized output:** while the program holds DEC mode 2026, for at most
//!   [`SYNC_TIMEOUT`], no viewer is due a diff. When it lets go, every viewer with changes is
//!   due at once.
//! - **Queries** are answered as the output is fed (`Terminal::feed`); the time from the PTY
//!   data's arrival to its reply is sampled for the stats endpoint.
//! - **Modes and the policy:** after every feed the engine reports changed [`Modes`] to the
//!   edge, and hands the policy's decisions to [`PolicyState`].
//! - **Echo acknowledgements**: the controller's browser numbers its keys
//!   and pastes (`seq`). The engine records when it wrote each numbered input, and the
//!   controller's diffs carry `echo_ack`, the highest seq written at least [`ECHO_ACK_DELAY`]
//!   before the diff's screen was taken (Mosh's rule), so the browser can judge its typeahead
//!   against that screen. One case needs no wait: a printable key, the only numbered input
//!   outstanding, whose character a diff's screen shows in the cell the cursor was in with the
//!   cursor one on ([`Echo`]). That diff carries the key's ack, since it is the screen the
//!   browser would confirm the key against, and no diff follows 50 ms later for the ack alone. The controller is due a diff when the next input's ack falls due,
//!   even if nothing visible changed (the diff then holds only the cursor), within the usual
//!   pacing. A diff that catches up through history carries the previous ack: its screen is
//!   older. Limitation: a target whose round trip from the gateway is over about 40 ms echoes
//!   after the ack, so the browser's shown predictions are refuted and roll back briefly.
//!
//! The thread waits on the channel with a timeout (`recv_timeout`, a futex with a timeout), so
//! timers are precise to tens of microseconds, with no timer per byte and no busy loop. Nothing
//! here ever waits on a viewer or on the SSH writer: diffs go to the IPC writer's unbounded
//! queue, and input and replies to the SSH writer's.

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use salsa_ipc::{FromAdapter, Query, ViewerDiff};
use salsa_term::{Appearance, KeyEvent, Modes, MouseEvent, Policy, Screen, Terminal};

use crate::policy::{self, PolicyState};
use crate::recorder::{End, Recorder};
use crate::redact::{Judge, Verdict};

/// Where a numbered key's echo would show: the key's character in the cell the cursor was in
/// when the key was written, the cursor one cell on. What the browser's typeahead predicts for
/// such a key, and so what it confirms when it judges the key against a screen.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Echo {
    seq: u64,
    x: u16,
    y: u16,
    text: String,
}

impl Echo {
    /// The echo to look for when `key`, numbered `seq`, is written with `screen` showing: none
    /// for a key that isn't one printable character pressed with no modifier but Shift, or with
    /// the cursor in its row's last cell.
    fn of(seq: u64, key: &KeyEvent, screen: Option<&Screen>) -> Option<Self> {
        let screen = screen?;
        let mut chars = key.key.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return None;
        };
        if c.is_control()
            || key.text.is_some()
            || key.mods & !KeyEvent::SHIFT != 0
            || key.action == salsa_term::KeyAction::Release
            || screen.cursor.x + 1 >= screen.cols
        {
            return None;
        }
        Some(Self {
            seq,
            x: screen.cursor.x,
            y: screen.cursor.y,
            text: key.key.clone(),
        })
    }

    /// Whether `screen` shows it.
    fn shown(&self, screen: &Screen) -> bool {
        screen.cursor.y == self.y
            && screen.cursor.x == self.x + 1
            && self.y < screen.rows
            && screen
                .row(self.y)
                .get(usize::from(self.x))
                .is_some_and(|cell| cell.text == self.text.as_str())
    }
}

/// Pacing parameters.
#[derive(Debug, Clone, Copy)]
pub struct Pacing {
    /// Send once the PTY has been quiet this long (1–2 ms).
    pub quiet: Duration,
    /// …or this long after the first unsent change.
    pub max_delay: Duration,
    /// A congested viewer waits at least clamp(SRTT/2, min_interval, max_interval).
    pub min_interval: Duration,
    pub max_interval: Duration,
    /// A viewer with this many unacknowledged diffs is congested…
    pub congested_unacked: usize,
    /// …and so is one with this many bytes queued at the edge.
    pub congested_bytes: u64,
    /// A viewer catches up through history only while the newest change has waited less than
    /// this, so that a slow link shows the latest state soon.
    pub catch_up_for: Duration,
    /// A stream of output with no input near it: a viewer sent a diff less than this ago waits
    /// until this after it, so a line every 20 ms goes two or three lines a diff.
    pub stream_interval: Duration,
    /// Input written this long before a change, or after it, sends its diff unpaced by
    /// `stream_interval`: an echo, or a command's output after its Enter.
    pub input_grace: Duration,
}

impl Default for Pacing {
    fn default() -> Self {
        Self {
            quiet: Duration::from_millis(1),
            max_delay: Duration::from_millis(8),
            min_interval: Duration::from_millis(20),
            max_interval: Duration::from_millis(250),
            congested_unacked: 2,
            congested_bytes: salsa_ipc::VIEWER_BACKPRESSURE_BYTES,
            catch_up_for: Duration::from_millis(250),
            stream_interval: Duration::from_millis(50),
            input_grace: Duration::from_millis(250),
        }
    }
}

/// The most unacknowledged screens kept per viewer, and their diffs' total size.
const KEEP_DIFFS: usize = 16;
const KEEP_BYTES: usize = 256 * 1024;

/// The largest piece of PTY output fed at once: input never waits behind more.
pub const FEED_PIECE: usize = 16 * 1024;

/// The most PTY output queued for the engine and not yet fed: what the SSH reader may read ahead
/// of it ([`Backlog`]).
pub const PTY_BACKLOG: usize = 256 * 1024;

/// What the SSH reader may still queue for the engine thread, in bytes: at most [`PTY_BACKLOG`]
/// of output read and not yet fed. A reader that would go over it waits, and stops reading, so the
/// SSH window, then sshd and the program, wait too, as a slow terminal makes a program wait on
/// its PTY. Without it the engine's queue grew as long as the engine was slower than the reader:
/// on a loaded machine (load 20 on 4 cores) by 2 to 3 s of `yes` output, and the shell's prompt
/// after Ctrl-C waited behind all of it.
#[derive(Debug)]
pub struct Backlog(tokio::sync::Semaphore);

impl Default for Backlog {
    fn default() -> Self {
        Self(tokio::sync::Semaphore::new(PTY_BACKLOG))
    }
}

impl Backlog {
    /// The bytes one piece of output of `len` bytes takes: a larger piece takes the whole backlog.
    fn cost(len: usize) -> u32 {
        // PTY_BACKLOG fits in a u32.
        len.min(PTY_BACKLOG) as u32
    }

    /// Waits until `len` more bytes of output may be queued, and takes them. False once the
    /// engine is gone ([`Backlog::close`]).
    pub async fn reserve(&self, len: usize) -> bool {
        match self.0.acquire_many(Self::cost(len)).await {
            Ok(permit) => {
                permit.forget();
                true
            }
            Err(_) => false,
        }
    }

    /// The engine fed a piece of `len` bytes that was reserved.
    pub fn fed(&self, len: usize) {
        self.0.add_permits(Self::cost(len) as usize);
    }

    /// The engine is gone: every wait ends, and nothing more is reserved.
    pub fn close(&self) {
        self.0.close();
    }
}

/// How long a program may hold synchronized output (DEC 2026).
pub const SYNC_TIMEOUT: Duration = Duration::from_secs(1);

/// The query latency samples kept for the stats endpoint.
const QUERY_SAMPLES: usize = 4096;

/// How long after the engine writes a numbered input its echo is judged (Mosh's 50 ms).
pub const ECHO_ACK_DELAY: Duration = Duration::from_millis(50);

/// Input from the session's controller. A key or paste may carry its input number (SWP
/// `Key.seq`, `Paste.seq`), which the controller's diffs acknowledge (`echo_ack`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Key { key: KeyEvent, seq: Option<u64> },
    Paste { text: String, seq: Option<u64> },
    Mouse(MouseEvent),
    Focus(bool),
}

/// Input waiting for the engine thread, apart from the channel so that it never queues behind
/// output. Whoever pushes wakes the engine with [`EngineMsg::Input`].
#[derive(Debug, Default)]
pub struct InputLane(Mutex<VecDeque<Input>>);

impl InputLane {
    pub fn push(&self, input: Input) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(input);
    }

    fn take(&self) -> VecDeque<Input> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// What the engine thread receives.
#[derive(Debug)]
pub enum EngineMsg {
    /// PTY output, and when the SSH reader received it.
    Pty(Vec<u8>, Instant),
    /// The input lane has something.
    Input,
    /// The controller resized the terminal (the PTY is resized separately).
    Resize {
        cols: u16,
        rows: u16,
    },
    /// The controller's appearance changed.
    Appearance(Appearance),
    AddViewer {
        viewer_id: String,
    },
    Resume {
        viewer_id: String,
        last_seq: u64,
    },
    Detach {
        viewer_id: String,
    },
    Remove {
        viewer_id: String,
    },
    Ack {
        viewer_id: String,
        seq: u64,
    },
    /// A watch session's lease holder (watching in depth): the viewer that gets `echo_ack` from
    /// now on, as a controller does; none while no viewer holds the lease. Ignored outside a
    /// watch session, whose controller is its opener's.
    Holder {
        viewer_id: Option<String>,
    },
    Backpressure {
        viewer_id: String,
        queued_bytes: u64,
    },
    Query {
        id: u64,
        query: Query,
    },
    /// The shell exited: send every pending diff now, then `Exited` behind them on the edge's
    /// queue, so the shell's last output reaches the viewers before the session ends.
    Exited {
        status: Option<u32>,
        signal: Option<String>,
    },
    /// The session is ending: the recording's last record, behind every output before it.
    End(End),
}

/// Where the engine's output goes.
pub struct Outputs {
    /// Messages for the edge (diffs, replies, modes, notices, the clipboard).
    pub edge: Box<dyn FnMut(FromAdapter)>,
    /// Bytes for the PTY: encoded input, and answers to queries.
    pub pty: Box<dyn FnMut(Vec<u8>)>,
}

/// A screen sent to a viewer and not yet acknowledged.
struct Kept {
    seq: u64,
    screen: Arc<Screen>,
    sent_at: Instant,
    bytes: usize,
}

struct Viewer {
    attached: bool,
    next_seq: u64,
    last_acked: u64,
    /// The screen at `last_acked`, if still known.
    acked: Option<Arc<Screen>>,
    kept: VecDeque<Kept>,
    /// What the client has once it applies every diff sent: the base of the next diff.
    base: Option<Arc<Screen>>,
    /// The epoch of `base`. A new epoch always starts with a full diff.
    base_epoch: u64,
    sent_version: u64,
    /// When the screen first changed after the last diff.
    first_unsent: Option<Instant>,
    last_send: Option<Instant>,
    srtt: Option<Duration>,
    queued_bytes: u64,
    /// Send at once, whatever the pacing: set by a join or a resume, at that time.
    forced: Option<Instant>,
    diffs: u64,
    bytes: u64,
}

impl Viewer {
    fn new(forced: Option<Instant>) -> Self {
        Self {
            attached: true,
            next_seq: 1,
            last_acked: 0,
            acked: None,
            kept: VecDeque::new(),
            base: None,
            base_epoch: 0,
            sent_version: 0,
            first_unsent: None,
            last_send: None,
            srtt: None,
            queued_bytes: 0,
            forced,
            diffs: 0,
            bytes: 0,
        }
    }

    fn congested(&self, p: &Pacing) -> bool {
        self.kept.len() >= p.congested_unacked || self.queued_bytes >= p.congested_bytes
    }

    /// The minimum interval between diffs while congested.
    fn interval(&self, p: &Pacing) -> Duration {
        let half = self.srtt.unwrap_or(Duration::ZERO) / 2;
        half.clamp(p.min_interval, p.max_interval)
    }
}

/// Synchronized output (DEC 2026).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sync {
    /// Diffs flow.
    Off,
    /// The program holds the screen, since this time.
    Held(Instant),
    /// The hold timed out; diffs flow until the mode turns off.
    TimedOut,
}

/// The session's terminal and its viewers.
pub struct Engine {
    term: Terminal,
    epoch: u64,
    /// Bumped by every change to the terminal.
    version: u64,
    last_change: Instant,
    pty_bytes: u64,
    snapshot: Option<(u64, Arc<Screen>)>,
    viewers: HashMap<String, Viewer>,
    pacing: Pacing,
    out: Outputs,
    lane: Arc<InputLane>,
    /// The modes last reported to the edge.
    modes: Modes,
    sync: Sync,
    /// Every viewer with changes is due at once (synchronized output ended).
    release: Option<Instant>,
    /// Microseconds from PTY data's arrival to its reply being queued, newest last.
    query_us: VecDeque<u32>,
    policy: PolicyState,
    /// The session's controller: the only viewer that gets `echo_ack`.
    controller: String,
    /// Numbered inputs written and not yet acknowledged: `(seq, written_at)`, oldest first.
    inputs: VecDeque<(u64, Instant)>,
    /// The highest seq acknowledged so far (0: none): its record is dropped.
    ack_floor: u64,
    /// When input last wrote bytes to the PTY, or the controller's resize or new colours
    /// changed the screen: what a person did, whose diff isn't paced as a stream.
    last_input: Option<Instant>,
    /// The `echo_ack` the controller's connection last got (0: none since it attached).
    ack_sent: u64,
    /// The one numbered key outstanding whose echo the engine knows where to look for
    /// ([`Echo`]): a diff whose screen shows it carries its ack at once.
    echo: Option<Echo>,
    /// The session's recorder, if it is recorded.
    recorder: Option<Recorder>,
    /// With `[recording] input`, the judge of what the controller types (`redact`).
    judge: Option<Judge>,
    /// The time recorded for the last input written (µs into the recording). Each input gets a
    /// later one, so time order is the order inputs were written: the judge records Enter when
    /// it is written, and text typed before it only once it is judged.
    input_t_us: u64,
    /// A watch session: it writes no answers to the program's queries,
    /// since the PTY carries a job's replayed output, and its controller is no viewer.
    watch: bool,
    /// What the SSH reader may still queue for this engine, if it is bounded.
    backlog: Option<Arc<Backlog>>,
}

impl Engine {
    /// A `cols × rows` terminal whose controller is `controller`, with the browser's
    /// appearance and the session's policy. Input arrives on `lane`.
    pub fn new(
        (cols, rows): (u16, u16),
        controller: String,
        appearance: Appearance,
        policy: Policy,
        pacing: Pacing,
        lane: Arc<InputLane>,
        out: Outputs,
    ) -> salsa_term::Result<Self> {
        let term = Terminal::with(
            cols,
            rows,
            salsa_term::DEFAULT_SCROLLBACK,
            appearance,
            policy,
        )?;
        let mut viewers = HashMap::new();
        // The controller's first diff waits for the first output.
        viewers.insert(controller.clone(), Viewer::new(None));
        Ok(Self {
            term,
            epoch: 1,
            version: 0,
            last_change: Instant::now(),
            pty_bytes: 0,
            snapshot: None,
            viewers,
            pacing,
            out,
            lane,
            backlog: None,
            modes: Modes::default(),
            sync: Sync::Off,
            release: None,
            query_us: VecDeque::new(),
            policy: PolicyState::default(),
            controller,
            inputs: VecDeque::new(),
            echo: None,
            ack_floor: 0,
            last_input: None,
            ack_sent: 0,
            recorder: None,
            judge: None,
            input_t_us: 0,
            watch: false,
        })
    }

    /// A watch session's engine: the answers to the queries in its output
    /// are never written to the PTY, so a replayed query can't type into the job; and the
    /// controller, a viewer id no connection has, is sent no diffs.
    pub fn watching(mut self) -> Self {
        self.watch = true;
        self.viewers.remove(&self.controller);
        self
    }

    /// Gives `backlog` ([`Backlog`]) back what each `Pty` message took once it is fed: every one
    /// the engine is sent must have been reserved there.
    pub fn with_backlog(mut self, backlog: Arc<Backlog>) -> Self {
        self.backlog = Some(backlog);
        self
    }

    /// Records the session: PTY output before it is fed, resizes, gaps,
    /// the end; and input is dropped while the recorder has it frozen.
    pub fn with_recorder(mut self, recorder: Option<Recorder>) -> Self {
        self.judge = recorder
            .as_ref()
            .filter(|r| r.records_input())
            .map(|_| Judge::default());
        self.recorder = recorder;
        self
    }

    /// Records what the judge decided about the controller's input.
    fn record_input(&self, verdicts: Vec<Verdict>) {
        let Some(r) = &self.recorder else {
            return;
        };
        for verdict in verdicts {
            match verdict {
                Verdict::Input { t_us, bytes } => r.push(t_us, salsa_rec::kind::INPUT, bytes),
                Verdict::Redacted { t_us, count } => r.push(
                    t_us,
                    salsa_rec::kind::REDACTED,
                    count.to_be_bytes().to_vec(),
                ),
            }
        }
    }

    pub fn handle(&mut self, msg: EngineMsg, now: Instant) {
        match msg {
            EngineMsg::Pty(data, at) => {
                // As the target sent it, before the terminal or the policy sees it.
                if let Some(r) = &self.recorder {
                    r.output(at, &data);
                }
                if let Some(judge) = &mut self.judge {
                    let verdicts = judge.output(now, &data);
                    self.record_input(verdicts);
                }
                for piece in data.chunks(FEED_PIECE) {
                    self.drain_input(now);
                    self.feed(piece, at, now);
                }
                if let Some(backlog) = &self.backlog {
                    backlog.fed(data.len());
                }
            }
            EngineMsg::Input => self.drain_input(now),
            EngineMsg::Resize { cols, rows } => {
                if (cols, rows) != (self.term.cols(), self.term.rows()) {
                    if let Err(e) = self.term.resize(cols, rows) {
                        tracing::warn!("resizing the terminal: {e}");
                        return;
                    }
                    self.epoch += 1;
                    self.changed(now);
                    self.last_input = Some(now);
                    if let Some(r) = &self.recorder {
                        let mut size = cols.to_be_bytes().to_vec();
                        size.extend_from_slice(&rows.to_be_bytes());
                        r.push(r.t_us(now), salsa_rec::kind::RESIZE, size);
                    }
                }
            }
            EngineMsg::Appearance(appearance) => {
                let colors = self.term.colors();
                if let Err(e) = self.term.set_appearance(appearance) {
                    tracing::warn!("applying the appearance: {e}");
                }
                // A new theme's default colours reach the viewers in a diff of their own, as a
                // program's OSC 10/11/12 would, though no cell changed.
                if self.term.colors() != colors {
                    self.changed(now);
                    self.last_input = Some(now);
                }
                self.write_responses(None);
                self.report_modes();
            }
            EngineMsg::AddViewer { viewer_id } => {
                self.viewers.insert(viewer_id, Viewer::new(Some(now)));
            }
            EngineMsg::Resume {
                viewer_id,
                last_seq,
            } => {
                let Some(v) = self.viewers.get_mut(&viewer_id) else {
                    return;
                };
                // The client has the screen at `last_seq`, if we still know it.
                let base = if last_seq == 0 {
                    None
                } else if last_seq == v.last_acked {
                    v.acked.clone()
                } else {
                    v.kept
                        .iter()
                        .find(|k| k.seq == last_seq)
                        .map(|k| k.screen.clone())
                };
                v.kept.clear();
                v.last_acked = last_seq;
                v.acked = base.clone();
                v.base = base;
                v.attached = true;
                v.queued_bytes = 0;
                v.forced = Some(now);
                // A resumed controller's next diff carries the current ack.
                if viewer_id == self.controller {
                    self.ack_sent = 0;
                }
            }
            EngineMsg::Holder { viewer_id } => {
                if self.watch {
                    // The new holder numbers its input afresh: nothing written for another is
                    // its to have acknowledged. The phantom controller's id is no viewer's.
                    let holder = viewer_id.unwrap_or_default();
                    if holder != self.controller {
                        self.controller = holder;
                        self.inputs.clear();
                        self.echo = None;
                        self.ack_floor = 0;
                        self.ack_sent = 0;
                    }
                }
            }
            EngineMsg::Detach { viewer_id } => {
                if let Some(v) = self.viewers.get_mut(&viewer_id) {
                    v.attached = false;
                    v.queued_bytes = 0;
                }
            }
            EngineMsg::Remove { viewer_id } => {
                self.viewers.remove(&viewer_id);
            }
            EngineMsg::Ack { viewer_id, seq } => {
                if let Some(v) = self.viewers.get_mut(&viewer_id) {
                    ack(v, seq, now);
                }
            }
            EngineMsg::Backpressure {
                viewer_id,
                queued_bytes,
            } => {
                if let Some(v) = self.viewers.get_mut(&viewer_id) {
                    v.queued_bytes = queued_bytes;
                }
            }
            EngineMsg::Query { id, query } => {
                let json = match query {
                    Query::Snapshot => self.snapshot_json(),
                    Query::Stats => self.stats_json(),
                    Query::Policy => self.policy.json(),
                    // The recorder answers these itself, never behind output in this queue.
                    Query::Recording | Query::StallSpool(_) => "null".into(),
                };
                (self.out.edge)(FromAdapter::Reply { id, json });
            }
            EngineMsg::Exited { status, signal } => {
                // Whatever the program holds, its last output goes out. Catching up can take
                // several diffs; stop when a round sends none.
                self.sync = Sync::Off;
                while self.send_pending(now, None) > 0 && self.next_due().is_some() {}
                for notice in self.policy.flush() {
                    self.send_notice(notice);
                }
                (self.out.edge)(FromAdapter::Exited { status, signal });
            }
            EngineMsg::End(end) => {
                // Text still waiting for its echo is redacted.
                if let Some(judge) = &mut self.judge {
                    let verdicts = judge.finish();
                    self.record_input(verdicts);
                }
                if let Some(r) = &self.recorder {
                    r.end(now, &end);
                }
            }
        }
    }

    /// Encodes and writes every input waiting on the lane, recording when each numbered one
    /// was written (even if it encodes to nothing).
    fn drain_input(&mut self, now: Instant) {
        let frozen = self.recorder.as_ref().is_some_and(Recorder::frozen);
        for input in self.lane.take() {
            if frozen {
                // `fail_closed` froze input: it is dropped, and never written later. Its number
                // still counts as handled, so the controller's typeahead is judged against a
                // screen without it.
                if let (Some(judge), Input::Key { key, .. }) = (&mut self.judge, &input) {
                    judge.dropped(key);
                }
                if let Input::Key { seq: Some(seq), .. } | Input::Paste { seq: Some(seq), .. } =
                    input
                {
                    self.inputs.push_back((seq, now));
                }
                continue;
            }
            let (data, seq) = match &input {
                Input::Key { key, seq } => (self.term.encode_key(key), *seq),
                Input::Paste { text, seq } => (self.term.encode_paste(text), *seq),
                Input::Mouse(mouse) => (self.term.encode_mouse(mouse), None),
                Input::Focus(focused) => (self.term.encode_focus(*focused), None),
            };
            if !data.is_empty() {
                if let (Some(judge), Some(r)) = (&mut self.judge, &self.recorder) {
                    let t_us = r.t_us(now).max(self.input_t_us + 1);
                    self.input_t_us = t_us;
                    let verdicts = match &input {
                        Input::Key { key, .. } => judge.key(now, t_us, data.clone(), key),
                        Input::Paste { text, .. } => judge.paste(now, t_us, data.clone(), text),
                        Input::Mouse(_) | Input::Focus(_) => {
                            judge.written(now, t_us, data.clone(), None)
                        }
                    };
                    self.record_input(verdicts);
                }
                (self.out.pty)(data);
                self.last_input = Some(now);
                // A printable key with no other numbered input before it unacknowledged: its
                // echo, if the program echoes, is the key's character in the cursor's cell.
                if let (Some(seq), Input::Key { key, .. }) = (seq, &input)
                    && self.inputs.iter().all(|(s, _)| *s <= self.ack_sent)
                {
                    self.echo = Echo::of(seq, key, self.current().as_deref());
                }
            }
            if let Some(seq) = seq {
                self.inputs.push_back((seq, now));
            }
        }
    }

    /// The highest input seq written at or before `t − ECHO_ACK_DELAY` (0: none).
    fn echo_ack(&self, t: Instant) -> u64 {
        let Some(cutoff) = t.checked_sub(ECHO_ACK_DELAY) else {
            return self.ack_floor;
        };
        self.inputs
            .iter()
            .take_while(|(_, at)| *at <= cutoff)
            .map(|(seq, _)| *seq)
            .fold(self.ack_floor, u64::max)
    }

    /// When the controller is next owed an ack: once the oldest input it hasn't had
    /// acknowledged is `ECHO_ACK_DELAY` old. (A resume forces a diff, which carries the ack.)
    fn ack_due(&self) -> Option<Instant> {
        self.inputs
            .iter()
            .find(|(seq, _)| *seq > self.ack_sent)
            .map(|(_, at)| *at + ECHO_ACK_DELAY)
    }

    /// Feeds one piece of PTY output that arrived at `at`.
    fn feed(&mut self, data: &[u8], at: Instant, now: Instant) {
        self.pty_bytes += data.len() as u64;
        if let Err(e) = self.term.feed(data) {
            tracing::warn!("the terminal engine: {e}");
        }
        self.write_responses(Some(at));
        if self.term.resized_back > 0 {
            tracing::warn!("the program resized the terminal; put it back to the session's size");
            self.term.resized_back = 0;
        }
        self.report_modes();
        self.policy_events(now);
        let held = self.term.sync_output();
        let started = self.term.take_sync_started();
        // A hold starts when the mode turns on (seen by the scanner, or read now), and a hold
        // that timed out restarts only when the program turns it on again.
        self.sync = match self.sync {
            Sync::Off if held => Sync::Held(now),
            Sync::TimedOut if held && started => Sync::Held(now),
            Sync::TimedOut if !held => Sync::Off,
            Sync::Held(_) if !held => {
                self.release = Some(now);
                Sync::Off
            }
            // Turned on and off within this feed: the frame is complete.
            Sync::Off if started => {
                self.release = Some(now);
                Sync::Off
            }
            sync => sync,
        };
        self.changed(now);
    }

    /// Writes the terminal's replies to the PTY; `at` is when the output they answer arrived.
    fn write_responses(&mut self, at: Option<Instant>) {
        let responses = self.term.take_responses();
        if responses.is_empty() || self.watch {
            return;
        }
        (self.out.pty)(responses);
        if let Some(at) = at {
            let us = Instant::now().saturating_duration_since(at).as_micros();
            if self.query_us.len() == QUERY_SAMPLES {
                self.query_us.pop_front();
            }
            self.query_us
                .push_back(u32::try_from(us).unwrap_or(u32::MAX));
        }
    }

    /// Tells the edge when the modes the browser's input depends on change.
    fn report_modes(&mut self) {
        let modes = self.term.modes();
        if modes != self.modes {
            self.modes = modes;
            (self.out.edge)(FromAdapter::Modes(salsa_ipc::Modes {
                mouse: modes.mouse,
                focus: modes.focus,
                alt_scroll: modes.alt_scroll,
                releases: modes.releases,
            }));
        }
    }

    /// Handles the policy's decisions: history, logs, notices, ZMODEM, the clipboard.
    fn policy_events(&mut self, now: Instant) {
        for event in self.term.take_policy_events() {
            if self.policy.record(event, now) {
                (self.out.pty)(policy::ZMODEM_CANCEL.to_vec());
            }
        }
        for text in self.term.take_clipboard() {
            (self.out.edge)(FromAdapter::Clipboard { text: text.into() });
        }
    }

    fn send_notice(&mut self, n: policy::Notice) {
        (self.out.edge)(FromAdapter::Notice(salsa_ipc::Notice {
            kind: n.kind.as_str().to_owned(),
            allowed: n.allowed,
            count: n.count,
            detail: Some(n.detail),
            // The text a program copied goes to the controller only, and so does its notice.
            controller_only: n.allowed && n.kind == salsa_term::Kind::ClipboardWrite,
        }));
    }

    fn changed(&mut self, now: Instant) {
        self.version += 1;
        self.last_change = now;
        for v in self.viewers.values_mut() {
            v.first_unsent.get_or_insert(now);
        }
    }

    /// When viewer `id` (`v`) is next due a diff, if it has anything to send: changes, or for
    /// the controller an ack.
    fn due(&self, id: &str, v: &Viewer) -> Option<Instant> {
        if !v.attached {
            return None;
        }
        let mut due = if let Some(forced) = v.forced {
            forced
        } else {
            let p = &self.pacing;
            let changes = (v.sent_version < self.version).then(|| {
                let burst_end = self.last_change + p.quiet;
                let mut due = match v.first_unsent {
                    Some(first) => burst_end.min(first + p.max_delay),
                    None => burst_end,
                };
                if let Some(release) = self.release {
                    due = due.min(release);
                }
                // A stream: a change since the last diff (not the rest of a catch-up), with no
                // input near it.
                if let (Some(last), Some(first)) = (v.last_send, v.first_unsent)
                    && first >= last
                    && !self
                        .last_input
                        .is_some_and(|input| input + p.input_grace >= first)
                {
                    due = due.max(last + p.stream_interval);
                }
                due
            });
            let ack = if id == self.controller {
                self.ack_due()
            } else {
                None
            };
            let mut due = changes.into_iter().chain(ack).min()?;
            if v.congested(p)
                && let Some(last) = v.last_send
            {
                due = due.max(last + v.interval(p));
            }
            due
        };
        // A held screen goes nowhere, not even to a joiner, until the hold times out.
        if let Sync::Held(since) = self.sync {
            due = due.max(since + SYNC_TIMEOUT);
        }
        Some(due)
    }

    /// The earliest time any viewer is due a diff, or a notice is due.
    pub fn next_due(&self) -> Option<Instant> {
        let diffs = self.viewers.iter().filter_map(|(id, v)| self.due(id, v));
        let echo = self.judge.as_ref().and_then(Judge::next_due);
        diffs.chain(self.policy.next_due()).chain(echo).min()
    }

    /// Sends every viewer that is due a diff by `now`, and every notice due.
    pub fn send_due(&mut self, now: Instant) {
        for notice in self.policy.due(now) {
            self.send_notice(notice);
        }
        if let Some(judge) = &mut self.judge {
            let verdicts = judge.tick(now);
            self.record_input(verdicts);
        }
        if let Sync::Held(since) = self.sync
            && now >= since + SYNC_TIMEOUT
        {
            self.sync = Sync::TimedOut;
        }
        self.send_pending(now, Some(now));
    }

    /// Sends every viewer that has something to send and is due by `by` (`None`: whenever due).
    /// Returns the number of diffs sent.
    fn send_pending(&mut self, now: Instant, by: Option<Instant>) -> usize {
        let due: Vec<String> = self
            .viewers
            .iter()
            .filter(|(id, v)| self.due(id, v).is_some_and(|d| by.is_none_or(|by| d <= by)))
            .map(|(id, _)| id.clone())
            .collect();
        let sent = due.iter().filter(|id| self.send(id, now)).count();
        if self.release.is_some()
            && self
                .viewers
                .values()
                .all(|v| !v.attached || v.sent_version >= self.version)
        {
            self.release = None;
        }
        sent
    }

    fn current(&mut self) -> Option<Arc<Screen>> {
        if let Some((version, screen)) = &self.snapshot
            && *version == self.version
        {
            return Some(screen.clone());
        }
        match self.term.snapshot() {
            Ok(screen) => {
                let screen = Arc::new(screen);
                self.snapshot = Some((self.version, screen.clone()));
                Some(screen)
            }
            Err(e) => {
                tracing::warn!("snapshotting the terminal: {e}");
                None
            }
        }
    }

    /// Sends viewer `id` a diff to the current screen, if anything visible changed. Returns
    /// whether it sent one.
    fn send(&mut self, id: &str, now: Instant) -> bool {
        let Some(cur) = self.current() else {
            return false;
        };
        let (epoch, version) = (self.epoch, self.version);
        let ack = if id == self.controller {
            self.echo_ack(now)
        } else {
            0
        };
        let ack_owed = ack > self.ack_sent;
        let Some(v) = self.viewers.get_mut(id) else {
            return false;
        };
        let base = v.base.as_ref().filter(|_| v.base_epoch == epoch);
        if v.forced.is_none() && !ack_owed && base.is_some_and(|b| **b == *cur) {
            // Nothing visible changed (a bell, say): nothing to send.
            v.sent_version = version;
            v.first_unsent = None;
            return false;
        }
        // A viewer too far behind for one diff to deliver every line catches up through history,
        // unless it is congested at the edge or has waited too long for the newest change.
        let p = &self.pacing;
        let catch_up = base
            .filter(|_| {
                v.queued_bytes < p.congested_bytes
                    && v.first_unsent
                        .is_some_and(|t| now.saturating_duration_since(t) < p.catch_up_for)
            })
            .and_then(|b| self.term.catch_up(b, &cur))
            .map(Arc::new);
        let behind = catch_up.is_some();
        let cur = catch_up.unwrap_or(cur);
        let encoded = salsa_term::encode_diff(base.map(|b| &**b), &cur, &self.term);
        let seq = v.next_seq;
        v.next_seq += 1;
        v.kept.push_back(Kept {
            seq,
            screen: cur.clone(),
            sent_at: now,
            bytes: encoded.data.len(),
        });
        while v.kept.len() > KEEP_DIFFS
            || (v.kept.len() > 1 && v.kept.iter().map(|k| k.bytes).sum::<usize>() > KEEP_BYTES)
        {
            v.kept.pop_front();
        }
        v.base = Some(cur.clone());
        v.base_epoch = epoch;
        if !behind {
            v.sent_version = version;
            v.first_unsent = None;
        }
        v.last_send = Some(now);
        v.forced = None;
        v.diffs += 1;
        v.bytes += encoded.data.len() as u64;
        // An echo this diff's screen shows is acknowledged with it: the browser judges the key
        // against the screen that has its echo, and no diff follows for the ack alone.
        let ack = match &self.echo {
            Some(echo)
                if !behind && id == self.controller && echo.seq > ack && echo.shown(&cur) =>
            {
                echo.seq
            }
            _ => ack,
        };
        // The controller's ack: the current one, or the previous one on a catch-up diff, whose
        // screen is older than now.
        let echo_ack = if ack == 0 {
            None
        } else if behind {
            (self.ack_sent > 0).then_some(self.ack_sent)
        } else {
            self.ack_sent = ack;
            self.ack_floor = ack;
            while self.inputs.front().is_some_and(|(seq, _)| *seq <= ack) {
                self.inputs.pop_front();
            }
            if self.echo.as_ref().is_some_and(|echo| echo.seq <= ack) {
                self.echo = None;
            }
            Some(ack)
        };
        // The lines a congested viewer skipped can't be rebuilt from the output: record them.
        if let (Some((first, count)), Some(r)) = (encoded.gap, &self.recorder) {
            let gap = serde_json::json!({"viewer": id, "first": first, "count": count});
            r.push(
                r.t_us(now),
                salsa_rec::kind::GAP,
                gap.to_string().into_bytes(),
            );
        }
        (self.out.edge)(FromAdapter::Diff(ViewerDiff {
            viewer_id: id.to_owned(),
            seq,
            epoch,
            cols: cur.cols,
            rows: cur.rows,
            data: encoded.data,
            full: encoded.full,
            gap: encoded.gap.map(|(first, count)| [first, count]),
            colors: encoded.colors,
            echo_ack,
        }));
        true
    }

    fn snapshot_json(&mut self) -> String {
        let epoch = self.epoch;
        let Some(s) = self.current() else {
            return "null".into();
        };
        serde_json::json!({
            "epoch": epoch,
            "cols": s.cols,
            "rows": s.rows,
            "cursor": {"x": s.cursor.x, "y": s.cursor.y, "visible": s.cursor.visible},
            "alt_screen": s.alt_screen,
            "lines": s.lines(),
        })
        .to_string()
    }

    fn stats_json(&self) -> String {
        let mut viewers: Vec<_> = self
            .viewers
            .iter()
            .map(|(id, v)| {
                serde_json::json!({
                    "viewer_id": id,
                    "diffs": v.diffs,
                    "bytes": v.bytes,
                    "last_acked": v.last_acked,
                })
            })
            .collect();
        viewers.sort_by(|a, b| a["viewer_id"].as_str().cmp(&b["viewer_id"].as_str()));
        let mut us: Vec<u32> = self.query_us.iter().copied().collect();
        us.sort_unstable();
        // Nearest rank.
        let rank = |p: usize| us[(us.len() * p).div_ceil(100).clamp(1, us.len()) - 1];
        let query_us = if us.is_empty() {
            serde_json::json!({"n": 0, "p50": 0, "p99": 0, "max": 0})
        } else {
            serde_json::json!({"n": us.len(), "p50": rank(50), "p99": rank(99), "max": us[us.len() - 1]})
        };
        serde_json::json!({
            "pty_bytes": self.pty_bytes,
            "viewers": viewers,
            "query_us": query_us,
            "pss_kb": salsa_sandbox::pss::pss_kb(),
        })
        .to_string()
    }
}

/// Viewer `v` applied diff `seq`: the screen it was sent becomes the resume point, and the time
/// since it was sent is an RTT sample.
fn ack(v: &mut Viewer, seq: u64, now: Instant) {
    if seq <= v.last_acked || seq >= v.next_seq {
        return;
    }
    v.last_acked = seq;
    v.acked = None;
    while let Some(k) = v.kept.front() {
        if k.seq > seq {
            break;
        }
        let k = v.kept.pop_front().expect("front exists");
        if k.seq == seq {
            let sample = now.saturating_duration_since(k.sent_at);
            v.srtt = Some(match v.srtt {
                // EWMA with gain 1/8.
                Some(srtt) => (srtt * 7 + sample) / 8,
                None => sample,
            });
            v.acked = Some(k.screen);
        }
    }
}

/// Runs the engine until every sender is gone.
pub fn run(mut engine: Engine, rx: Receiver<EngineMsg>) {
    // The burst-end timer ([`Pacing::quiet`]) is about a millisecond: the kernel's default 50 µs
    // of slack would delay every echo.
    if let Err(e) = nix::sys::prctl::set_timerslack(1) {
        tracing::debug!("setting the engine thread's timer slack: {e}");
    }
    loop {
        engine.drain_input(Instant::now());
        let received = match engine.next_due() {
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(due) => match due.checked_duration_since(Instant::now()) {
                Some(wait) if !wait.is_zero() => rx.recv_timeout(wait),
                _ => Err(RecvTimeoutError::Timeout),
            },
        };
        match received {
            Ok(msg) => engine.handle(msg, Instant::now()),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        engine.send_due(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// An engine with the default appearance and policy, `c` as its controller, and `out`.
    fn engine_with(out: Outputs) -> Engine {
        Engine::new(
            (80, 24),
            "c".into(),
            Appearance::default(),
            Policy::default(),
            Pacing::default(),
            Arc::new(InputLane::default()),
            out,
        )
        .unwrap()
    }

    /// An engine whose diffs land in the returned list, with `c` as its controller.
    fn engine() -> (Engine, Rc<RefCell<Vec<ViewerDiff>>>) {
        let diffs = Rc::new(RefCell::new(Vec::new()));
        let sink = diffs.clone();
        let out = Outputs {
            edge: Box::new(move |m| {
                if let FromAdapter::Diff(d) = m {
                    sink.borrow_mut().push(d);
                }
            }),
            pty: Box::new(|_| {}),
        };
        (engine_with(out), diffs)
    }

    /// [`engine`] without stream pacing, for the tests of the other rules: their output comes
    /// a few ms after the last diff, with no input, which is a stream (`term_stream_pacing`).
    fn engine_no_streams() -> (Engine, Rc<RefCell<Vec<ViewerDiff>>>) {
        let (mut e, diffs) = engine();
        e.pacing.stream_interval = Duration::ZERO;
        (e, diffs)
    }

    fn pty(e: &mut Engine, text: &str, now: Instant) {
        e.handle(EngineMsg::Pty(text.as_bytes().to_vec(), now), now);
        e.send_due(now);
    }

    fn count(diffs: &Rc<RefCell<Vec<ViewerDiff>>>) -> usize {
        diffs.borrow().len()
    }

    /// Acks the newest diff, as a fast client would.
    fn ack_latest(e: &mut Engine, diffs: &Rc<RefCell<Vec<ViewerDiff>>>, now: Instant) {
        if let Some(seq) = diffs.borrow().last().map(|d| d.seq) {
            e.handle(
                EngineMsg::Ack {
                    viewer_id: "c".into(),
                    seq,
                },
                now,
            );
        }
    }

    #[test]
    fn term_stream_pacing() {
        let (mut e, diffs) = engine();
        let t0 = Instant::now();
        pty(&mut e, "$ ", t0);
        e.send_due(t0 + MS);
        ack_latest(&mut e, &diffs, t0 + 2 * MS);
        assert_eq!(count(&diffs), 1);
        // Lines 20 ms apart with no input near: the next diff 50 ms after the last, both lines
        // in it.
        pty(&mut e, "one\r\n", t0 + 20 * MS);
        assert_eq!(e.next_due(), Some(t0 + 51 * MS));
        pty(&mut e, "two\r\n", t0 + 40 * MS);
        e.send_due(t0 + 50 * MS);
        assert_eq!(count(&diffs), 1, "a stream's diff went before its interval");
        e.send_due(t0 + 51 * MS);
        assert_eq!(count(&diffs), 2);
        ack_latest(&mut e, &diffs, t0 + 52 * MS);
        // After a quiet spell longer than the interval, a change goes at the burst's end.
        pty(&mut e, "three\r\n", t0 + 100 * MS);
        assert_eq!(e.next_due(), Some(t0 + 101 * MS));
        e.send_due(t0 + 101 * MS);
        ack_latest(&mut e, &diffs, t0 + 102 * MS);
        // A key, and its echo 1 ms after the last diff: at once.
        e.lane.push(Input::Key {
            key: KeyEvent::for_char('x'),
            seq: None,
        });
        e.handle(EngineMsg::Input, t0 + 101 * MS);
        pty(&mut e, "x", t0 + 102 * MS);
        assert_eq!(e.next_due(), Some(t0 + 103 * MS));
        e.send_due(t0 + 103 * MS);
        ack_latest(&mut e, &diffs, t0 + 104 * MS);
        // The command's output within the grace after it: unpaced too.
        pty(&mut e, "\r\nout", t0 + 110 * MS);
        assert_eq!(e.next_due(), Some(t0 + 111 * MS));
        e.send_due(t0 + 111 * MS);
        ack_latest(&mut e, &diffs, t0 + 112 * MS);
        // Past the grace, output is a stream again.
        pty(&mut e, "\r\nlater", t0 + 360 * MS);
        e.send_due(t0 + 361 * MS);
        pty(&mut e, "\r\nmore", t0 + 370 * MS);
        assert_eq!(e.next_due(), Some(t0 + 411 * MS));
        assert_eq!(count(&diffs), 6);
    }

    #[test]
    fn term_burst_end_pacing() {
        let (mut e, diffs) = engine_no_streams();
        let t0 = Instant::now();
        // One burst: a diff once the PTY has been quiet for 1 ms, not before.
        pty(&mut e, "hello", t0);
        assert_eq!(e.next_due(), Some(t0 + MS));
        e.send_due(t0 + Duration::from_micros(999));
        assert_eq!(count(&diffs), 0, "sent before the burst ended");
        e.send_due(t0 + MS);
        assert_eq!(count(&diffs), 1);
        assert!(diffs.borrow()[0].full, "the first diff is full");
        assert_eq!(e.next_due(), None, "nothing more to send");
        ack_latest(&mut e, &diffs, t0 + 2 * MS);

        // Many reads within a burst coalesce into one diff.
        let t1 = t0 + 10 * MS;
        for i in 0..10 {
            pty(&mut e, "x", t1 + i * MS / 10);
        }
        e.send_due(t1 + 3 * MS);
        assert_eq!(count(&diffs), 2, "one diff per burst, not per read");
        ack_latest(&mut e, &diffs, t1 + 4 * MS);

        // Output that never pauses for 1 ms: a diff 8 ms after the first unsent change.
        let t2 = t0 + 20 * MS;
        let mut sent_at = Vec::new();
        for i in 0..40 {
            let now = t2 + i * MS / 2;
            let before = count(&diffs);
            pty(&mut e, "y", now);
            if count(&diffs) > before {
                sent_at.push(i);
                ack_latest(&mut e, &diffs, now);
            }
        }
        // The next change after each diff starts the next 8 ms window.
        assert_eq!(sent_at, [16, 33], "diffs at the 8 ms cap");

        // The timer the engine thread actually waits on: 1 ms of quiet, measured.
        let (tx, rx) = std::sync::mpsc::channel();
        let (diff_tx, diff_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let out = Outputs {
                edge: Box::new(move |m| {
                    if let FromAdapter::Diff(d) = m {
                        let _ = diff_tx.send((Instant::now(), d.seq));
                    }
                }),
                pty: Box::new(|_| {}),
            };
            let mut e = engine_with(out);
            e.pacing.stream_interval = Duration::ZERO;
            run(e, rx);
        });
        let mut waits = Vec::new();
        for i in 0..21 {
            let start = Instant::now();
            tx.send(EngineMsg::Pty(
                format!("{i}\r\n").into_bytes(),
                Instant::now(),
            ))
            .unwrap();
            let (sent, seq) = diff_rx.recv_timeout(Duration::from_secs(1)).unwrap();
            waits.push(sent - start);
            tx.send(EngineMsg::Ack {
                viewer_id: "c".into(),
                seq,
            })
            .unwrap();
            std::thread::sleep(5 * MS);
        }
        drop(tx);
        thread.join().unwrap();
        waits.sort();
        let median = waits[waits.len() / 2];
        assert!(
            median >= MS && median < 3 * MS,
            "the quiet timer waited {median:?} (median); want 1 ms plus a little"
        );
    }

    #[test]
    fn term_appearance_theme_sends_its_colours() {
        // A new theme's default colours reach the viewer in a diff, with no output to carry them;
        // a new cell size alone sends nothing.
        let (mut e, diffs) = engine();
        let t0 = Instant::now();
        pty(&mut e, "hello", t0);
        e.send_due(t0 + MS);
        ack_latest(&mut e, &diffs, t0 + 2 * MS);
        assert_eq!(count(&diffs), 1);
        let mut appearance = Appearance {
            cell_px: [20, 40],
            ..Appearance::default()
        };
        e.handle(EngineMsg::Appearance(appearance), t0 + 3 * MS);
        e.send_due(t0 + 10 * MS);
        assert_eq!(count(&diffs), 1, "a cell size alone changes no colour");
        appearance.theme[0] = 0x10_2030;
        appearance.theme[1] = 0xf0_e0d0;
        e.handle(EngineMsg::Appearance(appearance), t0 + 11 * MS);
        e.send_due(t0 + 20 * MS);
        assert_eq!(count(&diffs), 2, "the new colours' diff");
        let d = diffs.borrow()[1].clone();
        assert_eq!(
            d.colors,
            Some([0x10_2030, 0xf0_e0d0, Appearance::default().theme[2]])
        );
    }

    #[test]
    fn term_backpressure_pacing() {
        let (mut e, diffs) = engine_no_streams();
        let t0 = Instant::now();
        let quiet = MS;
        // Two diffs, unacknowledged: the viewer is congested.
        pty(&mut e, "a", t0);
        e.send_due(t0 + quiet);
        pty(&mut e, "b", t0 + 2 * MS);
        e.send_due(t0 + 2 * MS + quiet);
        assert_eq!(count(&diffs), 2);
        let last_send = t0 + 2 * MS + quiet;

        // With no RTT sample yet, it waits at least 20 ms between diffs.
        pty(&mut e, "c", t0 + 4 * MS);
        assert_eq!(e.next_due(), Some(last_send + 20 * MS));
        e.send_due(last_send + 19 * MS);
        assert_eq!(
            count(&diffs),
            2,
            "a congested viewer was sent a diff too soon"
        );
        e.send_due(last_send + 20 * MS);
        assert_eq!(count(&diffs), 3);

        // The PTY is never throttled: everything fed is interpreted meanwhile.
        for i in 0..100 {
            let now = last_send + 21 * MS + i * MS / 100;
            e.handle(EngineMsg::Pty(b"zzzzzzzzzz".to_vec(), now), now);
        }
        let stats: serde_json::Value = serde_json::from_str(&e.stats_json()).unwrap();
        assert_eq!(stats["pty_bytes"], 3 + 1000);

        // Acks: SRTT 200 ms (an EWMA starting at the first sample) means SRTT/2 = 100 ms.
        let seqs: Vec<u64> = diffs.borrow().iter().map(|d| d.seq).collect();
        assert_eq!(seqs, [1, 2, 3]);
        let sent3 = last_send + 20 * MS;
        e.handle(
            EngineMsg::Ack {
                viewer_id: "c".into(),
                seq: 1,
            },
            t0 + quiet + 200 * MS,
        );
        e.handle(
            EngineMsg::Ack {
                viewer_id: "c".into(),
                seq: 2,
            },
            t0 + 2 * MS + quiet + 200 * MS,
        );
        // One unacked diff: not congested, so the change pending since the flood goes out.
        let t1 = sent3 + 300 * MS;
        pty(&mut e, "d", t1);
        assert_eq!(
            count(&diffs),
            4,
            "the pending change waited on an uncongested viewer"
        );
        // Two unacked (3 and 4): congested again, now SRTT/2 = 100 ms apart.
        pty(&mut e, "e", t1 + 10 * MS);
        assert_eq!(e.next_due(), Some(t1 + 100 * MS));

        // A slow link: SRTT of seconds clamps to 250 ms.
        let (mut e, diffs) = engine_no_streams();
        pty(&mut e, "a", t0);
        e.send_due(t0 + quiet);
        e.handle(
            EngineMsg::Ack {
                viewer_id: "c".into(),
                seq: 1,
            },
            t0 + quiet + 3000 * MS,
        );
        let t2 = t0 + 4000 * MS;
        pty(&mut e, "b", t2);
        e.send_due(t2 + quiet);
        pty(&mut e, "c", t2 + 2 * MS);
        e.send_due(t2 + 2 * MS + quiet);
        assert_eq!(count(&diffs), 3);
        pty(&mut e, "d", t2 + 4 * MS);
        assert_eq!(e.next_due(), Some(t2 + 2 * MS + quiet + 250 * MS));

        // 64 KiB queued at the edge is congestion too, without unacked diffs; draining ends it.
        let (mut e, diffs) = engine_no_streams();
        pty(&mut e, "a", t0);
        e.send_due(t0 + quiet);
        e.handle(
            EngineMsg::Ack {
                viewer_id: "c".into(),
                seq: 1,
            },
            t0 + 2 * MS,
        );
        e.handle(
            EngineMsg::Backpressure {
                viewer_id: "c".into(),
                queued_bytes: 70_000,
            },
            t0 + 3 * MS,
        );
        pty(&mut e, "b", t0 + 4 * MS);
        assert_eq!(e.next_due(), Some(t0 + quiet + 20 * MS));
        e.handle(
            EngineMsg::Backpressure {
                viewer_id: "c".into(),
                queued_bytes: 1000,
            },
            t0 + 5 * MS,
        );
        assert_eq!(e.next_due(), Some(t0 + 4 * MS + quiet));
        e.send_due(t0 + 4 * MS + quiet);
        assert_eq!(count(&diffs), 2);
    }

    /// Runs the engine's timers from `t` for `ms` milliseconds, acking every diff at once when
    /// `acks` is set, and returns the time reached.
    fn run_for(
        e: &mut Engine,
        diffs: &Rc<RefCell<Vec<ViewerDiff>>>,
        mut t: Instant,
        ms: u32,
        acks: bool,
    ) -> Instant {
        for _ in 0..ms * 10 {
            e.send_due(t);
            if acks {
                ack_latest(e, diffs, t);
            }
            t += MS / 10;
        }
        t
    }

    /// The client's scrollback and screen, oldest first, after applying every diff.
    fn client_lines(diffs: &Rc<RefCell<Vec<ViewerDiff>>>) -> Vec<String> {
        let mut client = Terminal::new(80, 24, salsa_term::DEFAULT_SCROLLBACK).unwrap();
        for d in diffs.borrow().iter() {
            client.feed(&d.data).unwrap();
        }
        let mut lines: Vec<String> = (1..=client.history_len())
            .rev()
            .map(|n| salsa_term::row_text(&client.history_line(n).unwrap()))
            .collect();
        lines.extend(client.snapshot().unwrap().lines());
        lines
    }

    fn seq_output(n: usize) -> String {
        (1..=n).map(|i| format!("{i}\r\n")).collect()
    }

    #[test]
    fn a_burst_beyond_the_scroll_cap_reaches_the_scrollback_whole() {
        // `seq 1 300` in one read, at 80×24: one diff could carry only 48 of the lines.
        let (mut e, diffs) = engine();
        let t0 = Instant::now();
        pty(&mut e, "$\r\n", t0);
        let t = run_for(&mut e, &diffs, t0, 5, true);
        pty(&mut e, &seq_output(300), t);
        run_for(&mut e, &diffs, t, 50, true);
        assert!(count(&diffs) > 2, "expected diffs through history");
        let numbers: Vec<String> = client_lines(&diffs)
            .into_iter()
            .filter(|l| !l.is_empty() && l != "$")
            .collect();
        let expected: Vec<String> = (1..=300).map(|i| i.to_string()).collect();
        assert_eq!(numbers, expected);

        // Congested at the edge: skip to the newest lines, as before.
        let (mut e, diffs) = engine();
        pty(&mut e, "$\r\n", t0);
        let t = run_for(&mut e, &diffs, t0, 5, true);
        e.handle(
            EngineMsg::Backpressure {
                viewer_id: "c".into(),
                queued_bytes: 70_000,
            },
            t,
        );
        pty(&mut e, &seq_output(300), t);
        run_for(&mut e, &diffs, t, 50, true);
        assert_eq!(count(&diffs), 2, "one diff for the burst");
        assert!(!client_lines(&diffs).contains(&"100".to_owned()));

        // Without acks, catching up is paced like any diff (two, then one per 20 ms), and gives
        // up once the newest change has waited `catch_up_for`: then the newest state goes out.
        let (mut e, diffs) = engine();
        e.pacing.catch_up_for = 50 * MS;
        // The burst comes 5 ms after the last diff, a stream: that pacing is its own test.
        e.pacing.stream_interval = Duration::ZERO;
        pty(&mut e, "$\r\n", t0);
        let t = run_for(&mut e, &diffs, t0, 5, true);
        let sent = count(&diffs);
        pty(&mut e, &seq_output(600), t);
        run_for(&mut e, &diffs, t, 300, false);
        let lines = client_lines(&diffs);
        assert!(lines.contains(&"192".to_owned()), "didn't catch up");
        assert!(!lines.contains(&"250".to_owned()), "kept catching up");
        assert!(
            lines.contains(&"600".to_owned()),
            "never sent the newest state"
        );
        assert_eq!(count(&diffs) - sent, 5, "diffs for one burst without acks");

        // The shell exits right after the burst: every line still goes out before `Exited`.
        let (mut e, diffs) = engine();
        pty(&mut e, "$\r\n", t0);
        let t = run_for(&mut e, &diffs, t0, 5, true);
        e.handle(EngineMsg::Pty(seq_output(300).into_bytes(), t), t);
        e.handle(
            EngineMsg::Exited {
                status: Some(0),
                signal: None,
            },
            t,
        );
        assert_eq!(e.next_due(), None);
        let numbers: Vec<String> = client_lines(&diffs)
            .into_iter()
            .filter(|l| !l.is_empty() && l != "$")
            .collect();
        assert_eq!(numbers, expected);
    }

    /// Inputs written at once get times a microsecond apart, in the order written. Enter is
    /// recorded when it is written, and the text typed before it only once its echo is seen, so
    /// the file holds Enter first: sorted by time (as exports are), the input reads as typed.
    #[test]
    fn inputs_written_at_once_are_timed_in_order() {
        use salsa_ipc::RecordingMode;

        use crate::recorder::tests::{ID, KEY, capture_hooks, recording};

        let dir = tempfile::tempdir().unwrap();
        let (path, file, mut setup) = recording(dir.path(), RecordingMode::BestEffort);
        setup.input = true;
        let (hooks, _edge, _stopped) = capture_hooks();
        let (recorder, done) = Recorder::start(ID, file, setup, hooks).unwrap();
        let lane = Arc::new(InputLane::default());
        let out = Outputs {
            edge: Box::new(|_| {}),
            pty: Box::new(|_| {}),
        };
        let mut e = Engine::new(
            (80, 24),
            "c".into(),
            Appearance::default(),
            Policy::default(),
            Pacing::default(),
            lane.clone(),
            out,
        )
        .unwrap()
        .with_recorder(Some(recorder.clone()));
        let t0 = Instant::now();
        for c in "ab\r".chars() {
            lane.push(Input::Key {
                key: KeyEvent::for_char(c),
                seq: None,
            });
        }
        e.handle(EngineMsg::Input, t0);
        e.handle(EngineMsg::Pty(b"ab\r\n".to_vec(), t0 + MS), t0 + MS);
        recorder.end(
            t0 + 2 * MS,
            &End::Exit {
                status: Some(0),
                signal: None,
            },
        );
        done.recv_timeout(Duration::from_secs(5)).unwrap();

        let mut inputs = Vec::new();
        salsa_rec::verify(
            &std::fs::read(path).unwrap(),
            ID,
            |_| Ok(salsa_rec::DataKey::from_bytes(&KEY).unwrap()),
            |r| {
                if r.kind == salsa_rec::kind::INPUT {
                    inputs.push((r.t_us, r.payload.to_vec()));
                }
            },
        )
        .unwrap();
        let written: Vec<&[u8]> = inputs.iter().map(|(_, b)| b.as_slice()).collect();
        assert_eq!(written, [b"\r".as_slice(), b"a", b"b"]);
        inputs.sort_by_key(|(t, _)| *t);
        let times: Vec<u64> = inputs.iter().map(|(t, _)| *t).collect();
        assert!(times.windows(2).all(|w| w[0] < w[1]), "{times:?}");
        let typed: Vec<u8> = inputs.into_iter().flat_map(|(_, b)| b).collect();
        assert_eq!(typed, b"ab\r");
    }

    /// The SSH reader queues at most `PTY_BACKLOG` bytes of output ahead of the engine: a
    /// reservation past it waits until the engine has fed what was queued, and every wait ends
    /// once the engine is gone.
    #[test]
    fn pty_output_queued_for_the_engine_is_bounded() {
        use futures_util::FutureExt;
        let (e, _) = engine();
        let backlog = Arc::new(Backlog::default());
        let mut e = e.with_backlog(backlog.clone());
        let now = Instant::now();
        // A piece larger than the whole backlog takes all of it.
        assert_eq!(backlog.reserve(PTY_BACKLOG + 1).now_or_never(), Some(true));
        let mut next = Box::pin(backlog.reserve(1));
        assert_eq!(next.as_mut().now_or_never(), None, "the queue is full");
        e.handle(EngineMsg::Pty(vec![b'y'; PTY_BACKLOG + 1], now), now);
        assert_eq!(
            next.as_mut().now_or_never(),
            Some(true),
            "fed, so room again"
        );
        assert_eq!(backlog.reserve(PTY_BACKLOG - 1).now_or_never(), Some(true));
        let mut more = Box::pin(backlog.reserve(1));
        assert_eq!(more.as_mut().now_or_never(), None, "the queue is full");
        backlog.close();
        assert_eq!(
            more.as_mut().now_or_never(),
            Some(false),
            "the engine is gone"
        );
    }
}
