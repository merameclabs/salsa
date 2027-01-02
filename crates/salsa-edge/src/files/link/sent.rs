//! What the remote sends: files whose bytes wait in its requests until the person's browser
//! takes them. A page that runs a script sends them in parts, from wherever they are wanted
//! ([`Sent::wants`]), so that a download that breaks off goes on; a command, and a page without
//! one, sends each file in one request, which can't go back.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::body::Bytes;
use ring::digest::{Context, SHA256};
use salsa_ipc::{
    CopiedFile, FILE_PIECE, FileAnswer, FileSource, FileStep, FileWay, FromAdapter, JobError,
    JobErrorCode,
};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use super::{AHEAD, Link, MAX_SENDS, NOT_TAKEN, SEND_EVERY, SENDS_AT_ONCE, SILENT};
use crate::api::{ApiError, Code};

/// Files sent together, one offer to the person.
#[derive(Debug)]
pub(super) struct Sent {
    pub(super) offer: u64,
    files: Vec<CopiedFile>,
    /// Whether the remote can send any part again.
    rewinds: bool,
    says: mpsc::UnboundedSender<FromAdapter>,
    flow: Mutex<Flow>,
    moved: watch::Sender<()>,
}

/// Where the bytes stand.
struct Flow {
    file: u32,
    /// The next byte wanted of the remote.
    next: u64,
    /// Counts the parts, and the moves: a part begun before the last is for the old place.
    place: u64,
    ahead: VecDeque<Bytes>,
    held: usize,
    /// The person's download that reads, by its number.
    reading: Option<u64>,
    /// Its `Read`s that wait, by their steps' numbers.
    reads: VecDeque<u64>,
    /// Since when none does.
    untaken: Instant,
    /// When the remote last said anything, and its requests that wait or send.
    heard: Instant,
    here: usize,
    /// The remote has sent all of a file whose size it didn't say.
    whole: bool,
    /// Of what was read, from the file's first byte on.
    sha256: Option<Context>,
    done: Vec<bool>,
    end: Option<(Instant, Result<(), String>)>,
}

/// Never the bytes.
impl std::fmt::Debug for Flow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Flow(file {} at {}, {} held)",
            self.file, self.next, self.held
        )
    }
}

/// Why a piece wasn't taken.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum NotTaken {
    /// Other bytes are wanted now.
    Moved,
    /// The send is over.
    Ended,
}

fn no(code: JobErrorCode, message: &str) -> JobError {
    JobError {
        code,
        message: message.into(),
    }
}

/// A request of the remote's about a send, while it is there.
pub(super) struct Here<'a>(&'a Sent);

impl Drop for Here<'_> {
    fn drop(&mut self) {
        let mut f = self.0.flow();
        f.here -= 1;
        f.heard = Instant::now();
    }
}

impl Sent {
    fn flow(&self) -> MutexGuard<'_, Flow> {
        self.flow.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn size(&self, file: u32) -> Option<u64> {
        self.files.get(file as usize).and_then(|f| f.size)
    }

    /// Changes where the bytes stand: answers the download's reads that it can, and wakes the
    /// remote's requests.
    fn change<T>(&self, f: impl FnOnce(&mut Flow) -> T) -> T {
        let mut flow = self.flow();
        let out = f(&mut flow);
        while !flow.reads.is_empty() {
            let Some(answer) = self.piece(&mut flow) else {
                break;
            };
            if let Some(id) = flow.reads.pop_front() {
                let _ = self.says.send(FromAdapter::File { id, answer });
            }
        }
        drop(flow);
        self.moved.send_replace(());
        out
    }

    /// The download's next piece, empty at the file's end; `None` while it has to wait.
    fn piece(&self, f: &mut Flow) -> Option<Result<FileAnswer, JobError>> {
        if f.reading.is_none() {
            return Some(Err(no(JobErrorCode::NotFound, "the download ended")));
        }
        if let Some(mut first) = f.ahead.pop_front() {
            let data = first.split_to(first.len().min(FILE_PIECE));
            if !first.is_empty() {
                f.ahead.push_front(first);
            }
            f.held -= data.len();
            if let Some(sha256) = &mut f.sha256 {
                sha256.update(&data);
            }
            return Some(Ok(FileAnswer::Data(data.to_vec())));
        }
        if let Some((_, Err(why))) = &f.end {
            return Some(Err(no(JobErrorCode::TargetUnavailable, why)));
        }
        (f.whole || self.size(f.file) == Some(f.next)).then(|| Ok(FileAnswer::Data(Vec::new())))
    }

    pub(super) fn here(&self) -> Here<'_> {
        let mut f = self.flow();
        f.here += 1;
        f.heard = Instant::now();
        Here(self)
    }

    /// Why it ends without more ado, if it does.
    pub(super) fn ran_out(&self) -> Option<&'static str> {
        let f = self.flow();
        if f.end.is_some() {
            None
        } else if f.reading.is_none() && f.untaken.elapsed() >= NOT_TAKEN {
            Some("the person didn't take it in time")
        } else if f.here == 0 && f.heard.elapsed() >= SILENT {
            Some("the remote computer stopped sending")
        } else {
            None
        }
    }

    pub(super) fn ended_for(&self) -> Option<Duration> {
        self.flow().end.as_ref().map(|(at, _)| at.elapsed())
    }

    pub(super) fn ended(&self) -> Option<Result<(), String>> {
        self.flow().end.as_ref().map(|(_, how)| how.clone())
    }

    /// Waits until `f` answers, looking again at each move.
    async fn until<T>(&self, mut f: impl FnMut(&mut Flow) -> Option<T>) -> T {
        let mut moved = self.moved.subscribe();
        loop {
            if let Some(out) = f(&mut self.flow()) {
                return out;
            }
            // The sender is in `self`.
            let _ = moved.changed().await;
        }
    }

    /// Waits until it is over.
    pub(super) async fn over(&self) -> Result<(), String> {
        self.until(|f| f.end.as_ref().map(|(_, how)| how.clone()))
            .await
    }

    /// What the remote does next: where to send from, or how it ended.
    fn wants_now(&self, f: &Flow) -> Value {
        match &f.end {
            Some((_, Ok(()))) => json!({"state": "done"}),
            Some((_, Err(why))) => json!({"state": "ended", "why": why}),
            None if f.reading.is_some() && self.size(f.file).is_some_and(|s| f.next < s) => {
                json!({"state": "send", "file": f.file, "offset": f.next})
            }
            None => json!({"state": "waiting"}),
        }
    }

    /// As [`Self::wants_now`], once it isn't to wait, at most `wait`.
    pub(super) async fn wants(&self, wait: Duration) -> Value {
        let found = self.until(|f| {
            let now = self.wants_now(f);
            (now["state"] != "waiting").then_some(now)
        });
        match tokio::time::timeout(wait, found).await {
            Ok(now) => now,
            Err(_) => json!({"state": "waiting"}),
        }
    }

    /// Begins a part of `file` at `offset`: its place, unless other bytes are wanted. A part
    /// before it that is still on its way, over a connection its sender gave up, ends.
    pub(super) fn part(&self, file: u32, offset: u64) -> Option<u64> {
        self.change(|f| {
            if f.end.is_some() || (f.file, f.next) != (file, offset) {
                return None;
            }
            f.place += 1;
            Some(f.place)
        })
    }

    /// Takes the remote's next bytes, once the person's browser reads and there is room.
    pub(super) async fn put(&self, place: u64, data: Bytes) -> Result<(), NotTaken> {
        self.until(|f| {
            if f.end.is_some() {
                return Some(Err(NotTaken::Ended));
            }
            let end = f.next + data.len() as u64;
            if f.place != place || self.size(f.file).is_some_and(|size| end > size) {
                return Some(Err(NotTaken::Moved));
            }
            if f.reading.is_none() || f.held >= AHEAD {
                return None;
            }
            Some(Ok(()))
        })
        .await?;
        // Its place is its own: no other part adds to the flow while it holds.
        self.change(|f| {
            if f.place != place || f.end.is_some() {
                return Err(NotTaken::Moved);
            }
            f.next += data.len() as u64;
            f.held += data.len();
            f.ahead.push_back(data);
            f.heard = Instant::now();
            Ok(())
        })
    }

    /// The remote has no more of a file it sent in one request: false when that isn't all of it.
    pub(super) fn all(&self) -> bool {
        self.change(|f| {
            let all = self.size(f.file).is_none_or(|size| size == f.next);
            f.whole |= all;
            all
        })
    }

    /// The person's download `transfer` reads `file` from `offset`.
    fn get(&self, transfer: u64, file: u32, offset: u64) -> Result<FileAnswer, JobError> {
        let about = (self.files.get(file as usize).filter(|f| !f.folder))
            .ok_or_else(|| no(JobErrorCode::NotFound, "there is no such file"))?;
        self.change(|f| {
            if f.end.is_some() {
                return Err(no(JobErrorCode::NotFound, "the file is no longer sent"));
            }
            if about.size.is_some_and(|size| offset > size) {
                return Err(no(JobErrorCode::OutOfBounds, "the file ends before that"));
            }
            if (f.file, f.next - f.held as u64) != (file, offset) {
                if !self.rewinds {
                    return Err(no(
                        JobErrorCode::PreconditionFailed,
                        "the remote computer can't send that part again: have it send the file \
                         anew",
                    ));
                }
                f.place += 1;
                (f.file, f.next, f.held) = (file, offset, 0);
                f.ahead.clear();
                f.sha256 = None;
            }
            if offset == 0 {
                f.sha256 = Some(Context::new(&SHA256));
            }
            for id in std::mem::take(&mut f.reads) {
                let answer = Err(no(
                    JobErrorCode::NotFound,
                    "another download reads the file",
                ));
                let _ = self.says.send(FromAdapter::File { id, answer });
            }
            f.reading = Some(transfer);
            Ok(())
        })?;
        Ok(FileAnswer::Opened {
            path: about.path.clone(),
            size: about.size,
            modified_at: about.modified_at,
            replaces: false,
        })
    }

    /// The download wants its next piece.
    fn read(&self, transfer: u64, id: u64) {
        self.change(|f| {
            if f.reading == Some(transfer) {
                f.reads.push_back(id);
            } else {
                let answer = Err(no(JobErrorCode::NotFound, "the download ended"));
                let _ = self.says.send(FromAdapter::File { id, answer });
            }
        });
    }

    /// The download has all of its file. Whether that was the last.
    fn finish(&self, transfer: u64) -> Result<(FileAnswer, bool), JobError> {
        let mut f = self.flow();
        let at = f.next - f.held as u64;
        let whole = f.held == 0 && (f.whole || self.size(f.file) == Some(at));
        if f.reading != Some(transfer) || !whole {
            return Err(no(JobErrorCode::PreconditionFailed, "the file isn't whole"));
        }
        f.reading = None;
        f.untaken = Instant::now();
        let file = f.file as usize;
        f.done[file] = true;
        let sha256 = (f.sha256.take()).and_then(|c| c.finish().as_ref().try_into().ok());
        let last = f.done.iter().all(|d| *d);
        let done = FileAnswer::Done {
            path: self.files[file].path.clone(),
            size: at,
            sha256,
        };
        Ok((done, last))
    }

    /// The download stopped; another may go on.
    fn stop(&self, transfer: u64) {
        self.change(|f| {
            if f.reading == Some(transfer) {
                f.reading = None;
                f.untaken = Instant::now();
            }
        });
    }
}

impl Link {
    /// Waits for a new send's turn: each is a message to the person's page.
    async fn paced(&self) {
        let begins = {
            let mut inner = self.inner();
            let now = Instant::now();
            let turn = inner.paced.map_or(now, |at| at.max(now));
            inner.paced = Some(turn + SEND_EVERY);
            turn
        };
        // The first ones of a while needn't wait.
        let ahead = SEND_EVERY * (SENDS_AT_ONCE - 1);
        if let Some(at) = begins.checked_sub(ahead) {
            tokio::time::sleep_until(at).await;
        }
    }

    /// Offers the person `files` the remote sends, whose names are made safe here.
    pub(super) async fn send(
        &self,
        mut files: Vec<CopiedFile>,
        rewinds: bool,
    ) -> Result<Arc<Sent>, ApiError> {
        for f in &mut files {
            f.path = super::super::zip::safe_path(&f.path);
            if f.path.is_empty() {
                f.path = "unnamed".into();
            }
        }
        self.paced().await;
        let now = Instant::now();
        let sent = {
            let mut inner = self.inner();
            if inner.sends.values().filter(|s| s.ended().is_none()).count() >= MAX_SENDS {
                return Err(ApiError::new(
                    Code::Busy,
                    "too many files wait to be taken: send these once they are",
                ));
            }
            let offer = inner.next_send;
            inner.next_send += 1;
            let first = files.iter().position(|f| !f.folder).unwrap_or_default();
            let sent = Arc::new(Sent {
                offer,
                flow: Mutex::new(Flow {
                    file: first as u32,
                    next: 0,
                    place: 0,
                    ahead: VecDeque::new(),
                    held: 0,
                    reading: None,
                    reads: VecDeque::new(),
                    untaken: now,
                    heard: now,
                    here: 0,
                    whole: false,
                    sha256: None,
                    done: files.iter().map(|f| f.folder).collect(),
                    end: None,
                }),
                says: self.says.clone(),
                moved: watch::Sender::new(()),
                files,
                rewinds,
            });
            inner.sends.insert(offer, sent.clone());
            // Of those that ended, the last are kept to be asked about.
            let ended = (inner.sends.iter()).filter(|(_, s)| s.ended().is_some());
            let ended: Vec<u64> = ended.map(|(n, _)| *n).collect();
            for old in ended.iter().rev().skip(MAX_SENDS) {
                inner.sends.remove(old);
            }
            sent
        };
        self.say(FromAdapter::FilesCopied {
            offer: sent.offer,
            way: FileWay::Link,
            files: sent.files.clone(),
            left_out: 0,
        });
        Ok(sent)
    }

    /// A send of this link's, by its number.
    pub(super) fn sent(&self, offer: u64) -> Option<Arc<Sent>> {
        self.inner().sends.get(&offer).cloned()
    }

    /// Ends a send, once.
    pub(super) fn end(&self, sent: &Sent, how: Result<(), String>) {
        let first = sent.change(|f| {
            let first = f.end.is_none();
            if first {
                f.end = Some((Instant::now(), how));
            }
            first
        });
        if !first {
            return;
        }
        self.say(FromAdapter::FilesGone { offer: sent.offer });
    }

    /// A step of a download of what the remote sends.
    pub(super) fn step(self: &Arc<Self>, id: u64, transfer: u64, step: FileStep) {
        let answer = |answer| self.say(FromAdapter::File { id, answer });
        if let FileStep::Get { from, offset, .. } = step {
            let FileSource::Copied { offer, file } = from else {
                return answer(Err(no(
                    JobErrorCode::Unsupported,
                    "this way has no folders",
                )));
            };
            let Some(sent) = self.sent(offer) else {
                return answer(Err(no(
                    JobErrorCode::NotFound,
                    "the file is no longer sent",
                )));
            };
            let opened = sent.get(transfer, file, offset);
            if opened.is_ok() {
                self.inner().gets.insert(transfer, sent);
            }
            return answer(opened);
        }
        let Some(sent) = self.inner().gets.get(&transfer).cloned() else {
            return answer(match step {
                FileStep::Cancel => Ok(FileAnswer::Cancelled),
                _ => Err(no(JobErrorCode::NotFound, "there is no such download")),
            });
        };
        match step {
            FileStep::Read => sent.read(transfer, id),
            FileStep::Finish => {
                let done = sent.finish(transfer);
                if done.is_ok() {
                    self.inner().gets.remove(&transfer);
                }
                let last = matches!(done, Ok((_, true)));
                answer(done.map(|(done, _)| done));
                if last {
                    self.end(&sent, Ok(()));
                }
            }
            FileStep::Cancel => {
                self.inner().gets.remove(&transfer);
                sent.stop(transfer);
                answer(Ok(FileAnswer::Cancelled));
            }
            _ => answer(Err(no(
                JobErrorCode::Unsupported,
                "a link has no such step",
            ))),
        }
    }
}
