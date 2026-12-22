//! The history replay: a terminal session's own adapter rebuilds the lines
//! a gap marker stands for, by replaying the session's recorded output in a terminal of its own.
//!
//! - **Its own thread** (`history`), never the engine's, and its own terminal, at the recording's
//!   header size and every recorded resize, dropped as soon as the request is answered. Nothing
//!   is allocated for history while no request runs.
//! - **Feeding:** output goes in pieces of at most [`PIECE_BYTES`] bytes and [`PIECE_MOVES`]
//!   line-moving bytes, so no piece scrolls more lines than the history holds. After each
//!   piece, every wanted line that has scrolled off since is read, as it was when it scrolled
//!   off.
//! - **Lines** are numbered as `Diff.gap` numbers them: lines scrolled off the primary screen
//!   since the session started.
//! - **One request at a time:** the edge sends `History`, then one `HistoryData` piece at a time,
//!   and this answers each with `More` or, once done, `Lines`.

use std::sync::mpsc::{Receiver, Sender};

use salsa_ipc::{FromAdapter, HistoryAnswer, ReplayStep, ToAdapter};

/// The most bytes fed at once.
pub const PIECE_BYTES: usize = 1024;
/// The most line-moving bytes (LF, VT, FF, ESC) fed at once.
pub const PIECE_MOVES: usize = 64;

/// One history request in progress: lines `[first, first + count)`.
pub struct Replay {
    first: u64,
    count: u32,
    term: salsa_term::Terminal,
    lines: Vec<Option<String>>,
}

impl Replay {
    /// A replay at the recording's header size.
    pub fn new(first: u64, count: u32, cols: u16, rows: u16) -> Result<Self, String> {
        let term = salsa_term::Terminal::new(cols, rows, salsa_term::DEFAULT_SCROLLBACK)
            .map_err(|e| format!("making the replay's terminal: {e}"))?;
        Ok(Self {
            first,
            count,
            term,
            lines: Vec::new(),
        })
    }

    fn end(&self) -> u64 {
        self.first.saturating_add(u64::from(self.count))
    }

    fn done(&self) -> bool {
        self.term.scrolled() >= self.end()
    }

    /// Replays `steps`; the answer once done, or at the `last` piece, and `More` otherwise.
    pub fn step(&mut self, steps: &[ReplayStep], last: bool) -> HistoryAnswer {
        for step in steps {
            if self.done() {
                break;
            }
            let fed = match step {
                ReplayStep::Output(data) => self.output(data),
                ReplayStep::Resize { cols, rows } => self
                    .term
                    .resize(*cols, *rows)
                    .map_err(|e| format!("resizing the replay's terminal: {e}")),
            };
            if let Err(e) = fed {
                return HistoryAnswer::Failed(e);
            }
        }
        if self.done() || last {
            HistoryAnswer::Lines {
                lines: std::mem::take(&mut self.lines),
                complete: self.done(),
            }
        } else {
            HistoryAnswer::More
        }
    }

    fn output(&mut self, mut data: &[u8]) -> Result<(), String> {
        while !data.is_empty() && !self.done() {
            let n = piece(data);
            self.term
                .feed(&data[..n])
                .map_err(|e| format!("replaying the output: {e}"))?;
            // What a replay's terminal answers or detects goes nowhere.
            let _ = self.term.take_responses();
            let _ = self.term.take_clipboard();
            let _ = self.term.take_policy_events();
            data = &data[n..];
            self.read();
        }
        Ok(())
    }

    /// Reads every wanted line that has scrolled off and isn't read yet.
    fn read(&mut self) {
        let scrolled = self.term.scrolled();
        loop {
            let line = self.first + self.lines.len() as u64;
            if line >= self.end() || line >= scrolled {
                return;
            }
            let text = usize::try_from(scrolled - line)
                .ok()
                .and_then(|n| self.term.history_line(n))
                .map(|cells| salsa_term::row_text(&cells));
            self.lines.push(text);
        }
    }
}

/// How many of `data`'s first bytes make the next piece: at most [`PIECE_BYTES`], and at most
/// [`PIECE_MOVES`] line-moving bytes.
fn piece(data: &[u8]) -> usize {
    let mut moves = 0;
    for (i, b) in data.iter().take(PIECE_BYTES).enumerate() {
        if matches!(b, b'\n' | 0x0b | 0x0c | 0x1b) {
            moves += 1;
            if moves == PIECE_MOVES {
                return i + 1;
            }
        }
    }
    data.len().min(PIECE_BYTES)
}

/// The `history` thread: answers the history requests the IPC reader hands it, one at a time.
pub fn run(rx: Receiver<ToAdapter>, out: Sender<FromAdapter>) {
    let mut current: Option<(u64, Replay)> = None;
    for message in rx {
        match message {
            ToAdapter::History {
                id,
                first,
                count,
                cols,
                rows,
            } => match Replay::new(first, count, cols, rows) {
                Ok(replay) => current = Some((id, replay)),
                Err(e) => {
                    current = None;
                    let answer = HistoryAnswer::Failed(e);
                    let _ = out.send(FromAdapter::History { id, answer });
                }
            },
            ToAdapter::HistoryData { id, steps, last } => {
                let answer = match &mut current {
                    Some((current_id, replay)) if *current_id == id => replay.step(&steps, last),
                    _ => HistoryAnswer::Failed(format!("no history request {id} is open")),
                };
                if !matches!(answer, HistoryAnswer::More) {
                    // Answered: its terminal goes.
                    current = None;
                }
                let _ = out.send(FromAdapter::History { id, answer });
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use salsa_ipc::RecordingMode;
    use salsa_term::{Appearance, Policy};

    use super::*;
    use crate::engine::{Engine, EngineMsg, InputLane, Outputs, Pacing};
    use crate::recorder::tests::{capture_hooks, recording};
    use crate::recorder::{End, FINAL_WRITE, Recorder};

    const MS: Duration = Duration::from_millis(1);

    /// A recorded engine of `size` whose controller is congested for a flood of `lines` numbered
    /// lines, fed in pieces of `chunk` bytes, after `$` on line 0 and, with `resize`, a resize:
    /// the gaps its diffs reported, and the recording's output and resizes in recorded order.
    fn flooded(
        size: (u16, u16),
        resize: Option<(u16, u16)>,
        lines: u32,
        chunk: usize,
    ) -> (Vec<[u64; 2]>, Vec<ReplayStep>) {
        let dir = tempfile::tempdir().unwrap();
        let (path, file, setup) = recording(dir.path(), RecordingMode::BestEffort);
        let (hooks, _edge, _stopped) = capture_hooks();
        let id = "s-0123456789abcdef01234567";
        let (recorder, done) = Recorder::start(id, file, setup, hooks).unwrap();
        let sent = Rc::new(RefCell::new(Vec::new()));
        let edge = sent.clone();
        let outputs = Outputs {
            edge: Box::new(move |m| edge.borrow_mut().push(m)),
            pty: Box::new(|_| {}),
        };
        let lane = Arc::new(InputLane::default());
        let mut e = Engine::new(
            size,
            "c".into(),
            Appearance::default(),
            Policy::default(),
            Pacing::default(),
            lane,
            outputs,
        )
        .unwrap()
        .with_recorder(Some(recorder.clone()));
        let diffs = |sent: &Rc<RefCell<Vec<FromAdapter>>>| -> Vec<salsa_ipc::ViewerDiff> {
            sent.borrow()
                .iter()
                .filter_map(|m| match m {
                    FromAdapter::Diff(d) => Some(d.clone()),
                    _ => None,
                })
                .collect()
        };
        let mut now = Instant::now();
        let ack = |e: &mut Engine, now: Instant| {
            if let Some(d) = diffs(&sent).last() {
                let msg = EngineMsg::Ack {
                    viewer_id: "c".into(),
                    seq: d.seq,
                };
                e.handle(msg, now);
            }
        };
        e.handle(EngineMsg::Pty(b"$\r\n".to_vec(), now), now);
        now += 2 * MS;
        e.send_due(now);
        ack(&mut e, now);
        if let Some((cols, rows)) = resize {
            now += MS;
            e.handle(EngineMsg::Resize { cols, rows }, now);
            now += 2 * MS;
            e.send_due(now);
            ack(&mut e, now);
        }
        // Congested at the edge: the flood's diff skips lines.
        now += MS;
        let backpressure = EngineMsg::Backpressure {
            viewer_id: "c".into(),
            queued_bytes: 70_000,
        };
        e.handle(backpressure, now);
        let flood: String = (1..=lines).map(|i| format!("{i}\r\n")).collect();
        for piece in flood.as_bytes().chunks(chunk) {
            now += MS;
            e.handle(EngineMsg::Pty(piece.to_vec(), now), now);
        }
        for _ in 0..60 {
            now += MS;
            e.send_due(now);
        }
        let gaps: Vec<[u64; 2]> = diffs(&sent).iter().filter_map(|d| d.gap).collect();
        drop(e);
        recorder.end(Instant::now(), &End::Closed);
        drop(recorder);
        done.recv_timeout(FINAL_WRITE + Duration::from_secs(1))
            .unwrap();
        let data = std::fs::read(&path).unwrap();
        let mut steps = Vec::new();
        salsa_rec::verify(
            &data,
            id,
            |_| Ok(salsa_rec::DataKey::from_bytes(&[5; 32]).unwrap()),
            |r| match r.kind {
                salsa_rec::kind::OUTPUT => steps.push(ReplayStep::Output(r.payload.to_vec())),
                salsa_rec::kind::RESIZE => steps.push(ReplayStep::Resize {
                    cols: u16::from_be_bytes([r.payload[0], r.payload[1]]),
                    rows: u16::from_be_bytes([r.payload[2], r.payload[3]]),
                }),
                _ => {}
            },
        )
        .unwrap();
        (gaps, steps)
    }

    /// The lines `[first, first + count)` replayed from `steps` at `size`, in two pieces.
    fn replayed(steps: &[ReplayStep], size: (u16, u16), first: u64, count: u32) -> HistoryAnswer {
        let mut replay = Replay::new(first, count, size.0, size.1).unwrap();
        let (a, b) = steps.split_at(1);
        match replay.step(a, false) {
            HistoryAnswer::More => replay.step(b, true),
            done => done,
        }
    }

    #[test]
    fn history_replay_rebuilds_skipped_lines() {
        // (the size, a resize before the gap, the flood's lines, the piece size): 80 and 300
        // columns, with a resize, and one piece longer than the history holds.
        type Case = ((u16, u16), Option<(u16, u16)>, u32, usize);
        let cases: [Case; 4] = [
            ((80, 24), None, 300, 4096),
            ((300, 24), None, 3000, 4096),
            ((80, 24), Some((100, 30)), 2000, 997),
            ((80, 24), None, 40_000, 1 << 20),
        ];
        for (size, resize, lines, chunk) in cases {
            let what =
                format!("{size:?}, resized to {resize:?}, {lines} lines in {chunk}-byte pieces");
            let (gaps, steps) = flooded(size, resize, lines, chunk);
            let [first, count] = *gaps.first().unwrap_or_else(|| panic!("{what}: no gap"));
            assert!(count > 0, "{what}");
            // Line L of the flood holds L: line 0 is `$`.
            let want: Vec<Option<String>> = (first..first + count)
                .map(|l| Some(l.to_string()))
                .collect();
            match replayed(&steps, size, first, count as u32) {
                HistoryAnswer::Lines { lines, complete } => {
                    assert!(complete, "{what}");
                    assert_eq!(lines, want, "{what}");
                }
                other => panic!("{what}: {other:?}"),
            }
            // Past the data: what there is, and not complete.
            let rows = u64::from(resize.unwrap_or(size).1);
            let scrolled = u64::from(lines) + 2 - rows;
            match replayed(&steps, size, scrolled - 2, 5) {
                HistoryAnswer::Lines { lines, complete } => {
                    assert!(!complete, "{what}");
                    assert_eq!(
                        lines,
                        [
                            Some((scrolled - 2).to_string()),
                            Some((scrolled - 1).to_string())
                        ],
                        "{what}"
                    );
                }
                other => panic!("{what}: {other:?}"),
            }
        }

        // Pieces stay within the bytes and line moves the history can take.
        assert_eq!(piece(&[b'\n'; 300]), PIECE_MOVES);
        assert_eq!(piece(&[b'x'; 5000]), PIECE_BYTES);
        assert_eq!(piece(b"ab\x1bc"), 4);
    }
}
