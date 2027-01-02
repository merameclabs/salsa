//! Uploads the other side pulls: files the page offers, whose bytes are asked for as the remote
//! reads them, at any offset and in any order.
//!
//! - **Each file has one buffer,** the bytes from a little behind the remote's reads to
//!   [`READ_AHEAD`] past them (less at first, for a remote that looks at a file's start alone),
//!   filled by the page's parts. Its parts are at most [`PART`], and at most [`MAX_BUFFERS`] files
//!   of a session keep what no read waits for, until they stand still ([`Recent`]): what the
//!   session holds is bounded, and the page keeps ahead of a remote that reads on.
//! - **A read elsewhere** moves the buffer there, once the reads that wait for what is on its way
//!   are answered: [`FilesMessage::Wanted`] tells the page where to go on, and a part sent for the
//!   old place is refused.
//! - **The page is told** how far to send with each part's answer, and by `Wanted` once it had
//!   nothing more to send.
//! - **A file is done** when its last byte was read and as many as it has; read again (a second
//!   paste), it goes again.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::BodyDataStream;
use futures_util::StreamExt;
use ring::digest::{Context, SHA256};
use salsa_ipc::{FILE_PIECE, FILE_WINDOW, FileBytes, JobError, JobErrorCode, LeftWhy, ToAdapter};
use salsa_proto::files::FilesMessage;

use super::push::{BODY_IDLE, Parts};
use super::session::SessionFiles;
use super::transfer::{Body, Stage, State, Transfer, Why, not_wanted, turn};
use crate::api::ApiError;

/// The largest part of a pulled upload.
pub(super) const PART: u64 = 1024 * 1024;
/// How far past the remote's reads the page sends.
const READ_AHEAD: u64 = 4 * 1024 * 1024;
/// How far behind them its bytes are kept, for a remote whose reads overlap.
const KEPT_BEHIND: u64 = 512 * 1024;
/// The most files of a session read lately whose bytes are kept.
const MAX_BUFFERS: usize = 8;
/// The most of a session's files with reads that wait.
const MAX_BUSY: usize = 16;
/// The most reads of a file that wait.
const MAX_ASKS: usize = 4 * FILE_WINDOW;

#[derive(Debug)]
pub(super) struct Pull {
    /// Its number in the lane.
    pub(super) offer: u64,
    /// By the files' indexes.
    buffers: Vec<Mutex<Buffer>>,
    /// A newer offer of the person's takes its place: it ends with that, and not for it.
    followed: AtomicBool,
    /// Something else is on the remote's clipboard.
    off_clipboard: AtomicBool,
}

/// Why files weren't pasted, and what to do.
fn words(why: LeftWhy, drive: bool) -> Why {
    let (code, said, other) = match why {
        LeftWhy::Folders => (
            "unsupported",
            "this desktop can't paste folders",
            Some("send a ZIP file of it"),
        ),
        LeftWhy::Names => (
            "unsupported",
            "the names of its folders are too long to paste there",
            Some("send a ZIP file of them"),
        ),
        LeftWhy::Size => (
            "unsupported",
            "this desktop can't paste files of 4 GB or more",
            None,
        ),
        LeftWhy::Replaced => (
            "failed",
            "something else was put on that computer's clipboard",
            Some("send it again"),
        ),
    };
    let drive = drive.then_some("open it in the Salsa drive there");
    let next: Vec<&str> = drive.into_iter().chain(other).collect();
    let next = match next.join(", or ") {
        next if next.is_empty() => next,
        next => format!(". {}{}", next[..1].to_uppercase(), &next[1..]),
    };
    Why::new(code, format!("{said}{next}"))
}

/// A session's offered files that hold bytes or reads, by transfer and index, the last one read
/// last.
#[derive(Debug, Default)]
pub(super) struct Recent(Mutex<Vec<(Arc<Transfer>, u32)>>);

impl Recent {
    fn list(&self) -> std::sync::MutexGuard<'_, Vec<(Arc<Transfer>, u32)>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// File `index` of `t` is read now: of those read before the last [`MAX_BUFFERS`], what no read
    /// waits for goes. False when too many have reads that wait.
    fn read(&self, t: &Arc<Transfer>, index: u32) -> bool {
        let mut list = self.list();
        let same = |(other, i): &(Arc<Transfer>, u32)| Arc::ptr_eq(other, t) && *i == index;
        if list.last().is_some_and(same) {
            return true;
        }
        list.retain(|e| !same(e));
        let mut over = (list.len() + 1).saturating_sub(MAX_BUFFERS);
        list.retain(|(t, i)| {
            let goes = over > 0 && t.let_go(*i);
            over -= usize::from(goes);
            !goes
        });
        let room = list.len() < MAX_BUSY;
        if room {
            list.push((t.clone(), index));
        }
        room
    }

    /// The bytes held.
    #[cfg(test)]
    pub(super) fn bytes(&self) -> usize {
        let held = |(t, i): &(Arc<Transfer>, u32)| {
            (t.pull().and_then(|p| p.buffer(*i))).map_or(0, |b| b.bytes.len())
        };
        self.list().iter().map(held).sum()
    }

    /// `t` stands still, or has ended: what no read of it waits for goes.
    pub(super) fn still(&self, t: &Arc<Transfer>) {
        self.list()
            .retain(|(other, i)| !Arc::ptr_eq(other, t) || !other.let_go(*i));
    }
}

/// The remote's read of a file.
#[derive(Debug, Clone, Copy)]
struct Ask {
    id: u64,
    offset: u64,
    len: u64,
}

impl Ask {
    fn end(&self) -> u64 {
        self.offset + self.len
    }
}

/// A file's bytes on their way.
struct Buffer {
    size: u64,
    /// The offset of `bytes`' first.
    base: u64,
    bytes: VecDeque<u8>,
    asks: VecDeque<Ask>,
    /// How far the remote has read, here.
    read: u64,
    /// How far the page may send, as it was last told.
    told: u64,
    /// Counts the moves: a part begun before the last is for the old place.
    place: u64,
    /// The bytes read since it began, those read twice too.
    served: u64,
    /// How many of them the transfer counts.
    counted: u64,
    /// Of the bytes from 0, while they came in order.
    sha256: Option<Context>,
    parts: Option<Arc<Parts>>,
}

/// Never the bytes, which are the person's file.
impl std::fmt::Debug for Buffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Buffer({} bytes at {} of {}, {} reads wait)",
            self.bytes.len(),
            self.base,
            self.size,
            self.asks.len()
        )
    }
}

/// What a change of a buffer asks for.
#[derive(Debug, Default)]
struct Out {
    answers: Vec<(u64, Vec<u8>)>,
    /// Send from here up to there.
    wanted: Option<(u64, u64)>,
}

/// The answer to read `id` that fails it.
pub(super) fn refusal(id: u64, why: &str) -> ToAdapter {
    ToAdapter::FileBytes {
        id,
        answer: Err(JobError {
            code: JobErrorCode::TargetUnavailable,
            message: why.to_owned(),
        }),
    }
}

impl Buffer {
    fn new(size: u64) -> Self {
        Self {
            size,
            base: 0,
            bytes: VecDeque::new(),
            asks: VecDeque::new(),
            read: 0,
            told: 0,
            place: 0,
            served: 0,
            counted: 0,
            sha256: Some(Context::new(&SHA256)),
            parts: None,
        }
    }

    /// The next byte wanted of the page.
    fn next(&self) -> u64 {
        self.base + self.bytes.len() as u64
    }

    /// Whether a read waits for bytes that come next anyway.
    fn near(&self, ask: &Ask) -> bool {
        ask.offset >= self.base && ask.offset <= self.next().max(self.read) + READ_AHEAD
    }

    /// How far the page may send.
    fn until(&self) -> u64 {
        let asked = (self.asks.iter().filter(|a| self.near(a)))
            .map(Ask::end)
            .max()
            .unwrap_or(0);
        if self.read == 0 && asked == 0 {
            return 0;
        }
        self.size
            .min(self.read.max(asked) + self.served.clamp(PART, READ_AHEAD))
            .max(self.next())
    }

    /// Answers the reads it can, moves where it must, and lets go of what was read.
    fn go_on(&mut self) -> Out {
        let mut out = Out::default();
        let (base, next) = (self.base, self.next());
        let mut waiting = VecDeque::new();
        for ask in std::mem::take(&mut self.asks) {
            if ask.offset >= base && ask.end() <= next {
                let from = (ask.offset - base) as usize;
                let bytes = self.bytes.range(from..from + ask.len as usize).copied();
                out.answers.push((ask.id, bytes.collect()));
                self.read = self.read.max(ask.end());
                self.served += ask.len;
            } else {
                waiting.push_back(ask);
            }
        }
        self.asks = waiting;
        if !self.asks.iter().any(|a| self.near(a))
            && let Some(ask) = self.asks.front()
        {
            // The reads before it are answered: on to the next place.
            let at = ask.offset;
            self.bytes.clear();
            self.base = at;
            self.read = at;
            self.place += 1;
            self.told = at;
            self.sha256 = (at == 0).then(|| Context::new(&SHA256));
        }
        let wanted = (self.asks.iter().filter(|a| self.near(a)))
            .map(|a| a.offset)
            .min()
            .unwrap_or(self.read);
        let keep = wanted.min(self.read).saturating_sub(KEPT_BEHIND);
        if keep > self.base {
            let gone = (keep - self.base).min(self.bytes.len() as u64);
            self.bytes.drain(..gone as usize);
            self.base += gone;
        }
        let (next, until) = (self.next(), self.until());
        let starved = self.asks.iter().any(|a| a.end() > next);
        if next >= self.told
            && until > self.told
            && (until - self.told >= PART || until == self.size || starved)
        {
            out.wanted = Some((next, until));
            self.told = until;
        }
        out
    }

    /// Takes the page's bytes at its next offset.
    fn take(&mut self, data: &[u8]) {
        self.bytes.extend(data);
        if let Some(sha256) = &mut self.sha256 {
            sha256.update(data);
        }
    }

    /// Whether the remote has read it all.
    fn done(&self) -> bool {
        self.asks.is_empty() && self.read == self.size && self.served >= self.size
    }

    /// Lets go of its bytes, unless a read waits: the page sends those ahead of the remote's reads
    /// again if it reads on.
    fn let_go(&mut self) -> bool {
        if !self.asks.is_empty() {
            return false;
        }
        if self.bytes.is_empty() && self.told <= self.read {
            return true;
        }
        if self.next() != self.read {
            self.sha256 = None;
        }
        self.bytes = VecDeque::new();
        self.base = self.read;
        self.told = self.read;
        self.place += 1;
        true
    }

    /// As new, for another read of the whole.
    fn reset(&mut self) {
        let (place, parts) = (self.place + 1, self.parts.take());
        *self = Self::new(self.size);
        (self.place, self.parts) = (place, parts);
    }
}

impl Pull {
    pub(super) fn new(offer: u64, sizes: impl Iterator<Item = u64>) -> Self {
        Self {
            offer,
            buffers: sizes.map(|s| Mutex::new(Buffer::new(s))).collect(),
            followed: AtomicBool::new(false),
            off_clipboard: AtomicBool::new(false),
        }
    }

    pub(super) fn follow(&self) {
        self.followed.store(true, Ordering::Relaxed);
    }

    /// The bytes of file `index` the remote has read.
    pub(super) fn read_of(&self, index: u32) -> u64 {
        self.buffer(index).map_or(0, |b| b.counted)
    }

    fn buffer(&self, index: u32) -> Option<std::sync::MutexGuard<'_, Buffer>> {
        let buffer = self.buffers.get(index as usize)?;
        Some(buffer.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

impl Transfer {
    fn pull(&self) -> Option<&Pull> {
        match &self.body {
            Body::Pull(pull) => Some(pull),
            _ => None,
        }
    }

    /// Lets go of what file `index` holds, and says so to who asks where it stands. False when a
    /// read of it waits.
    fn let_go(&self, index: u32) -> bool {
        let Some(mut b) = self.pull().and_then(|p| p.buffer(index)) else {
            return true;
        };
        if !b.let_go() {
            return false;
        }
        if let Some(parts) = &b.parts {
            parts.at.send_replace(b.next());
        }
        if let Some(f) = self.standing().files.get_mut(index as usize)
            && !f.stage.ended()
        {
            (f.offset, f.until) = (b.next(), b.told);
        }
        true
    }

    /// The remote reads `len` bytes of file `index` at `offset`.
    pub(super) async fn wanted(
        self: &Arc<Self>,
        files: &Arc<SessionFiles>,
        id: u64,
        (index, offset, len): (u32, u64, u32),
    ) -> Result<(), &'static str> {
        const NO_FILE: &str = "the offer has no such file";
        let pull = self.pull().ok_or(NO_FILE)?;
        let len = u64::from(len);
        if pull.buffers.len() <= index as usize {
            return Err(NO_FILE);
        }
        if !files.recent.read(self, index) {
            return Err("too many files are read at once");
        }
        {
            let mut b = pull.buffer(index).ok_or(NO_FILE)?;
            if len > FILE_PIECE as u64 || offset.checked_add(len).is_none_or(|end| end > b.size) {
                return Err("the read is past the file's end");
            }
            if b.asks.len() >= MAX_ASKS {
                return Err("too many reads of the file wait");
            }
            let mut s = self.standing();
            if self.stop.is_cancelled() {
                return Err("the file is no longer offered");
            }
            // Another read of a file that went whole, a second paste; or one from the drive, of a
            // file the clipboard couldn't have.
            if let Some(f) = s.files.get_mut(index as usize)
                && f.stage.ended()
            {
                (f.stage, f.offset, f.until, f.sha256) = (Stage::Waiting, 0, 0, None);
                f.error = None;
                s.bytes = s.bytes.saturating_sub(b.counted);
                s.state = State::Going;
                b.reset();
            }
            b.asks.push_back(Ask { id, offset, len });
        }
        self.pass_on(files, index).await;
        Ok(())
    }

    /// The remote can't paste `which` of its files, or (none named) any more of them: they failed,
    /// in words, and can be read from the drive still. One that is half read goes on while it is
    /// read.
    pub(super) fn not_pasted(&self, files: &SessionFiles, which: &[u32], why: LeftWhy) {
        let Some(pull) = self.pull() else { return };
        if why == LeftWhy::Replaced {
            if !pull.followed.load(Ordering::Relaxed) {
                pull.off_clipboard.store(true, Ordering::Relaxed);
                self.fail_unread(files, None, false, &words(why, files.has_drive()));
            }
            return;
        }
        let why = words(why, files.has_drive());
        let name = self.fail_unread(files, Some(which), false, &why);
        // (A transfer that is over says it itself.)
        if name.is_some() && !self.standing().state.ended() {
            files.push(FilesMessage::Notice {
                name,
                text: why.detail,
            });
        }
    }

    /// Nothing was read for a while: what was half read from a clipboard that has something else
    /// now won't be. Whether it was that.
    pub(super) fn off_clipboard(&self, files: &SessionFiles) -> bool {
        let off = |p: &Pull| p.off_clipboard.load(Ordering::Relaxed);
        let off = self.pull().is_some_and(off);
        if off {
            let why = words(LeftWhy::Replaced, files.has_drive());
            self.fail_unread(files, None, true, &why);
        }
        off
    }

    /// A read isn't waited for any more.
    pub(super) fn unwanted(&self, id: u64) {
        let Some(pull) = self.pull() else { return };
        for buffer in &pull.buffers {
            let mut b = buffer.lock().unwrap_or_else(|e| e.into_inner());
            b.asks.retain(|a| a.id != id);
        }
    }

    /// Fails every read that waits: the page, or the offer, is gone.
    pub(super) async fn refuse_asks(&self) {
        let Some(pull) = self.pull() else { return };
        let mut refused = Vec::new();
        for buffer in &pull.buffers {
            let mut b = buffer.lock().unwrap_or_else(|e| e.into_inner());
            refused.extend(b.asks.drain(..).map(|a| a.id));
        }
        for id in refused {
            let why = refusal(id, "the page that has the file is closed");
            self.lane.tell(why).await;
        }
    }

    /// Passes on what a buffer has: answers to the remote, where to go on to the page, and the
    /// file's end.
    async fn pass_on(self: &Arc<Self>, files: &Arc<SessionFiles>, index: u32) {
        let Some(pull) = self.pull() else { return };
        let (out, done) = {
            let Some(mut b) = pull.buffer(index) else {
                return;
            };
            let out = b.go_on();
            let done = b.done();
            let (next, until) = (b.next(), b.told);
            let count = b.served.min(b.size);
            let moved = count - b.counted;
            b.counted = count;
            if let Some(parts) = &b.parts {
                parts
                    .at
                    .send_if_modified(|at| std::mem::replace(at, next) != next);
            }
            let sha256 = match done {
                true => b.sha256.take().map(|c| salsa_ipc::hex(c.finish().as_ref())),
                false => None,
            };
            if done {
                b.bytes = VecDeque::new();
                b.base = b.size;
            }
            self.change(files, |s| {
                let f = &mut s.files[index as usize];
                if f.stage == Stage::Waiting {
                    f.stage = Stage::Going;
                }
                (f.offset, f.until) = (next, until);
                s.bytes += moved;
                if !out.answers.is_empty() || out.wanted.is_some() {
                    s.touch();
                }
            });
            (out, done.then_some(sha256))
        };
        for (id, data) in out.answers {
            let answer = Ok(FileBytes(data));
            self.lane.tell(ToAdapter::FileBytes { id, answer }).await;
        }
        if let Some((offset, until)) = out.wanted {
            files.push(FilesMessage::Wanted {
                transfer: self.id.clone(),
                file: u64::from(index),
                offset,
                until,
            });
        }
        if let Some(sha256) = done {
            self.file_ended(files, index, Stage::Done, (sha256, None));
        }
    }

    /// Takes a part of a pulled file, as its bytes come.
    pub(super) async fn part_pulled(
        self: &Arc<Self>,
        files: &Arc<SessionFiles>,
        (index, offset, len): (u32, u64, u64),
        body: &mut BodyDataStream,
    ) -> Result<(), ApiError> {
        let pull = self.pull().ok_or_else(|| not_wanted("that is no offer"))?;
        let parts = {
            let mut b = (pull.buffer(index)).ok_or_else(|| not_wanted("no such file"))?;
            let next = b.next();
            b.parts
                .get_or_insert_with(|| Arc::new(Parts::new(next)))
                .clone()
        };
        turn(&parts.at, &self.stop, offset, self.part_bytes).await?;
        let _turn = parts.turn.clone().lock_owned().await;
        let place = {
            let b = (pull.buffer(index)).ok_or_else(|| not_wanted("no such file"))?;
            if b.next() != offset || offset + len > b.told {
                return Err(not_wanted("the remote wants other bytes now"));
            }
            b.place
        };
        let mut got = 0u64;
        while got < len {
            let chunk = match tokio::time::timeout(BODY_IDLE, body.next()).await {
                Ok(Some(Ok(chunk))) => chunk,
                _ => return Err(ApiError::invalid("the part was broken off")),
            };
            got += chunk.len() as u64;
            if got > len {
                return Err(ApiError::invalid(
                    "the part is longer than its Content-Length",
                ));
            }
            {
                let mut b = (pull.buffer(index)).ok_or_else(|| not_wanted("no such file"))?;
                if b.place != place {
                    return Err(not_wanted("the remote wants other bytes now"));
                }
                b.take(&chunk);
            }
            self.pass_on(files, index).await;
        }
        // The answer says how far to go on.
        if let Some(mut b) = pull.buffer(index)
            && b.until() > b.told
        {
            b.told = b.until();
            self.standing().files[index as usize].until = b.told;
        }
        Ok(())
    }
}
