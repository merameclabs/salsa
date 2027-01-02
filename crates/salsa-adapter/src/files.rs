//! A person's files on a target: `ToAdapter::File`'s steps, over SFTP. On a terminal session it is
//! the session's own SSH connection, as its account; on a files connection (`connection`) an SSH
//! connection of its own, or the file server of a desktop's Salsa client.
//!
//! - **Each transfer** has a task and an SFTP session of its own, from its first step (`Get`,
//!   `Put` or `GetMany`) to its end, so a transfer never waits on another's. Looking at a folder
//!   (`List`, `Stat`, `MakeFolder`) takes one for as long as it lasts. A session that is free again
//!   is kept for the next for [`IDLE`], as opening one takes several round trips.
//! - **Nothing waits for the edge with a reply unread.** A transfer reads what the target sends as
//!   it comes, whatever the edge asks for meanwhile: a full queue of one channel would hold up the
//!   connection, and the terminal on it. What it holds is bounded by its window (`sftp::Window`),
//!   and by [`FILE_WINDOW`] pieces from the edge.
//! - **Downloads** (`get`) read a regular file, from any offset, ahead of the edge. `GetMany`
//!   (`walk`) reads folders with all they hold.
//! - **Uploads** (`put`) go to a temporary file beside the path, renamed over it at `Finish`.
//! - **The recording** gets a `file` event at each transfer's end: its direction, absolute path,
//!   bytes and outcome (`done`, `cancelled` or `failed`), never the content.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{Handle, Msg};
use salsa_ipc::{
    FILE_PIECE, FILE_WINDOW, FileAnswer, FileSource, FileStep, FromAdapter, HeldPut, JobError,
    JobErrorCode,
};
use sha2::{Digest, Sha256};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::{Semaphore, mpsc};
use tokio::time::Instant;

use crate::exec::{ChannelWire, error};
use crate::fs::{kind_of, sftp_error};
use crate::recorder::Recorder;
use crate::sftp::{self, Attrs, Pipes, Reading, Reply, Sftp, Window};
use crate::{Client, FailCode};

pub(crate) mod connection;
mod folder;
mod put;
#[cfg(test)]
mod tests;
mod walk;

/// A step as the edge sent it: its id, its transfer, the step.
pub(crate) type Step = (u64, u64, FileStep);

/// Where answers go.
type Out = std::sync::mpsc::Sender<FromAdapter>;

/// How long an SFTP session nobody uses is kept.
const IDLE: Duration = Duration::from_secs(30);
/// The most kept so: a target's sshd allows about ten channels on a connection.
const IDLE_MAX: usize = 2;
/// The most folders looked at at once; more wait.
const LOOKS: usize = 2;
/// How long one look may take, the largest folder on a distant target well within it: a target
/// that never answers doesn't keep the others waiting.
const LOOK_TIME: Duration = Duration::from_secs(90);
/// How long a session's last replies may take once its transfer has ended.
const SETTLE: Duration = Duration::from_secs(5);

/// Where a session's SFTP sessions come from.
pub(crate) enum Source {
    /// The `sftp` subsystem, on a channel of this connection.
    Ssh(Arc<Handle<Client>>),
    /// The file server of the Salsa client on the desktop's computer: a stream from the dialer.
    Client(tokio::sync::Mutex<crate::Dialer>),
}

/// An SFTP session's stream.
pub(crate) enum FileWire {
    Channel(russh::Channel<Msg>),
    Socket(Pipes<OwnedReadHalf, OwnedWriteHalf>),
}

impl sftp::Wire for FileWire {
    async fn send(&mut self, data: &[u8]) -> std::io::Result<()> {
        match self {
            Self::Channel(c) => ChannelWire(c).send(data).await,
            Self::Socket(s) => s.send(data).await,
        }
    }

    async fn recv(&mut self, buf: &mut Vec<u8>) -> std::io::Result<bool> {
        match self {
            Self::Channel(c) => ChannelWire(c).recv(buf).await,
            Self::Socket(s) => s.recv(buf).await,
        }
    }
}

impl FileWire {
    /// Ends the stream. A channel's: sftp-server exits at end-of-file, and then the target closes
    /// the channel.
    async fn end(self) {
        if let Self::Channel(mut channel) = self {
            let _ = channel.eof().await;
            let closed = tokio::time::timeout(crate::SHUTDOWN_TIMEOUT, async {
                while channel.wait().await.is_some() {}
            });
            if closed.await.is_err() {
                let _ = channel.close().await;
            }
        }
    }
}

impl Source {
    async fn open(&self) -> Result<Sftp<FileWire>, JobError> {
        let wire = match self {
            Self::Ssh(handle) => FileWire::Channel(subsystem(handle).await?),
            Self::Client(dialer) => {
                let (reader, writer) = dialer.lock().await.files().await?.into_split();
                FileWire::Socket(Pipes { reader, writer })
            }
        };
        Sftp::init(wire)
            .await
            .map_err(|e| sftp_error(e, "the SFTP session"))
    }
}

/// A channel with the `sftp` subsystem.
async fn subsystem(handle: &Handle<Client>) -> Result<russh::Channel<Msg>, JobError> {
    let unavailable = |m: String| error(JobErrorCode::TargetUnavailable, m);
    let mut channel = handle.channel_open_session().await.map_err(|e| match e {
        russh::Error::ChannelOpenFailure(_) => unavailable(
            "the target allows no more channels on this connection (its sshd's MaxSessions)".into(),
        ),
        e => unavailable(format!("the target refused a channel for files: {e}")),
    })?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .map_err(|e| unavailable(format!("requesting the sftp subsystem: {e}")))?;
    match crate::expect_success(&mut channel, "the sftp subsystem").await {
        Ok(()) => Ok(channel),
        Err((FailCode::Internal, _)) => {
            let _ = channel.close().await;
            Err(error(
                JobErrorCode::Unsupported,
                "the target's SSH server has no SFTP, which files move over",
            ))
        }
        Err((_, message)) => Err(unavailable(message)),
    }
}

/// What a session's transfers share.
struct Shared {
    source: Arc<Source>,
    out: Out,
    recorder: Option<Recorder>,
    /// SFTP sessions given back.
    back: mpsc::UnboundedSender<Sftp<FileWire>>,
    /// The uploads that are open, by transfer.
    held: Held,
    /// The folder looked at last, for its next pages.
    listed: Mutex<Option<folder::Listed>>,
    looks: Semaphore,
}

/// The uploads that are open, by transfer: what [`FileStep::Held`] answers.
type Held = Mutex<HashMap<u64, HeldPut>>;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs the session's transfers until the steps end or `stop` says the session is over: then the
/// transfers going are cancelled (an upload's temporary file removed), and it returns once they
/// have ended. Without a connection that moves files (a watch session's; a Proxmox
/// console's) each transfer is refused, with `source`'s words.
pub(crate) async fn serve(
    source: Result<Source, &'static str>,
    mut steps: mpsc::UnboundedReceiver<Step>,
    out: Out,
    recorder: Option<Recorder>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    let (back, mut given_back) = mpsc::unbounded_channel();
    let shared = source.map(|source| {
        Arc::new(Shared {
            source: Arc::new(source),
            out: out.clone(),
            recorder,
            back,
            held: Mutex::default(),
            listed: Mutex::default(),
            looks: Semaphore::new(LOOKS),
        })
    });
    let mut transfers: HashMap<u64, mpsc::UnboundedSender<(u64, FileStep)>> = HashMap::new();
    let mut tasks = tokio::task::JoinSet::new();
    // The sessions nobody uses, the longest unused first, and since when.
    let mut idle: VecDeque<(Sftp<FileWire>, Instant)> = VecDeque::new();
    loop {
        let oldest = idle.front().map(|(_, since)| *since + IDLE);
        let next = tokio::select! {
            next = steps.recv() => next,
            _ = stop.wait_for(|&s| s) => None,
            Some(s) = given_back.recv() => {
                idle.push_back((s, Instant::now()));
                if idle.len() > IDLE_MAX
                    && let Some((s, _)) = idle.pop_front()
                {
                    tasks.spawn(s.into_wire().end());
                }
                continue;
            }
            () = tokio::time::sleep_until(oldest.unwrap_or_else(Instant::now)), if oldest.is_some() => {
                if let Some((s, _)) = idle.pop_front() {
                    tasks.spawn(s.into_wire().end());
                }
                continue;
            }
            Some(_) = tasks.join_next(), if !tasks.is_empty() => continue,
        };
        let Some((id, transfer, step)) = next else {
            break;
        };
        let shared = match &shared {
            Ok(shared) => shared,
            Err(message) => {
                match step {
                    FileStep::Cancel if id == 0 => {}
                    FileStep::Cancel => answer(&out, id, Ok(FileAnswer::Cancelled)),
                    FileStep::Held => answer(&out, id, Ok(FileAnswer::Held(Vec::new()))),
                    _ => answer(&out, id, Err(error(JobErrorCode::Unsupported, *message))),
                }
                continue;
            }
        };
        transfers.retain(|_, tx| !tx.is_closed());
        match step {
            FileStep::Get { .. } | FileStep::Put { .. } | FileStep::GetMany { .. } => {
                if transfers.contains_key(&transfer) {
                    answer(&out, id, Err(out_of_order("a second start")));
                    continue;
                }
                let (tx, rx) = mpsc::unbounded_channel();
                transfers.insert(transfer, tx);
                let kept = idle.pop_back().map(|(s, _)| s);
                tasks.spawn(run(shared.clone(), kept, transfer, (id, step), rx));
            }
            FileStep::List { .. } | FileStep::Stat { .. } | FileStep::MakeFolder { .. } => {
                let kept = idle.pop_back().map(|(s, _)| s);
                tasks.spawn(look(shared.clone(), kept, id, step));
            }
            FileStep::Held => {
                let mut held: Vec<HeldPut> = lock(&shared.held).values().cloned().collect();
                held.sort_by_key(|h| h.transfer);
                answer(&out, id, Ok(FileAnswer::Held(held)));
            }
            // The transfer answers it once it has stopped; one that has ended, at once.
            FileStep::Cancel => {
                let sent = transfers
                    .remove(&transfer)
                    .is_some_and(|tx| tx.send((id, FileStep::Cancel)).is_ok());
                if !sent && id != 0 {
                    answer(&out, id, Ok(FileAnswer::Cancelled));
                }
            }
            step => match transfers.get(&transfer) {
                Some(tx) if tx.send((id, step)).is_ok() => {}
                _ => answer(&out, id, Err(ended())),
            },
        }
    }
    // Each transfer's steps end: it cancels itself.
    drop(transfers);
    while tasks.join_next().await.is_some() {}
}

fn answer(out: &Out, id: u64, answer: Result<FileAnswer, JobError>) {
    let _ = out.send(FromAdapter::File { id, answer });
}

fn ended() -> JobError {
    error(
        JobErrorCode::NotFound,
        "the transfer has ended on the target",
    )
}

fn out_of_order(what: &str) -> JobError {
    error(
        JobErrorCode::Internal,
        format!("{what} of a file transfer, out of order"),
    )
}

fn silent() -> JobError {
    error(
        JobErrorCode::TargetUnavailable,
        "the target didn't answer in time",
    )
}

fn precondition(message: impl Into<String>) -> JobError {
    error(JobErrorCode::PreconditionFailed, message)
}

/// Gives an SFTP session back for others to use, or ends its stream.
async fn give_back(shared: &Shared, mut s: Sftp<FileWire>) {
    match tokio::time::timeout(SETTLE, s.settle()).await {
        Ok(true) => {
            let _ = shared.back.send(s);
        }
        _ => s.into_wire().end().await,
    }
}

/// One look at the target's folders: `List`, `Stat` or `MakeFolder`.
async fn look(shared: Arc<Shared>, kept: Option<Sftp<FileWire>>, id: u64, step: FileStep) {
    let _turn = shared.looks.acquire().await;
    if let Some(page) = folder::next_page(&shared.listed, &step) {
        answer(&shared.out, id, Ok(page));
        if let Some(s) = kept {
            give_back(&shared, s).await;
        }
        return;
    }
    let opened = match kept {
        Some(s) => Ok(s),
        None => tokio::time::timeout(LOOK_TIME, shared.source.open())
            .await
            .unwrap_or_else(|_| Err(silent())),
    };
    match opened {
        Ok(mut s) => {
            let looked = folder::look(&mut s, &shared.listed, step);
            let looked = tokio::time::timeout(LOOK_TIME, looked).await;
            let in_time = looked.is_ok();
            let result = looked.unwrap_or_else(|_| Err(silent()));
            answer(&shared.out, id, result);
            if in_time {
                give_back(&shared, s).await;
            } else {
                s.into_wire().end().await;
            }
        }
        Err(e) => answer(&shared.out, id, Err(e)),
    }
}

/// One transfer: its SFTP session, its steps, and its end in the recording.
async fn run(
    shared: Arc<Shared>,
    kept: Option<Sftp<FileWire>>,
    number: u64,
    (id, first): (u64, FileStep),
    mut steps: mpsc::UnboundedReceiver<(u64, FileStep)>,
) {
    let direction = match first {
        FileStep::Put { .. } => "upload",
        _ => "download",
    };
    let mut t = Transfer::new(&shared.out, &mut steps, &shared.held, number);
    let opened = match kept {
        Some(s) => Ok(s),
        None => shared.source.open().await,
    };
    let (outcome, session) = match opened {
        Ok(mut s) => (t.first(&mut s, id, first).await, Some(s)),
        Err(e) => {
            answer(&shared.out, id, Err(e));
            (Outcome::Failed, None)
        }
    };
    lock(&shared.held).remove(&number);
    t.settle();
    let (path, bytes) = (t.path.take(), t.bytes);
    tracing::info!(
        direction,
        outcome = outcome.as_str(),
        bytes,
        recorded = shared.recorder.is_some() && path.is_some(),
        "file transfer ended"
    );
    if let (Some(r), Some(path)) = (&shared.recorder, &path) {
        r.event(
            std::time::Instant::now(),
            serde_json::json!({
                "event": "file", "direction": direction, "path": path, "bytes": bytes,
                "outcome": outcome.as_str(),
            }),
        );
    }
    if let Some(s) = session {
        give_back(&shared, s).await;
    }
}

/// A desktop's transfer's end in its recording, as an ssh session's.
pub(crate) fn mark(
    r: &Recorder,
    way: salsa_ipc::FileWay,
    upload: bool,
    path: &str,
    bytes: u64,
    outcome: &str,
) {
    r.event(
        std::time::Instant::now(),
        serde_json::json!({
            "event": "file", "direction": if upload { "upload" } else { "download" },
            "way": way.as_str(), "path": path, "bytes": bytes, "outcome": outcome,
        }),
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Done,
    Cancelled,
    Failed,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }
}

/// What a transfer waits for.
enum Event {
    Step(u64, FileStep),
    Reply(u32, Reply),
    Broken(sftp::Error),
}

struct Transfer<'a> {
    out: &'a Out,
    steps: &'a mut mpsc::UnboundedReceiver<(u64, FileStep)>,
    /// The steps that came and aren't answered yet, in order.
    queue: VecDeque<(u64, FileStep)>,
    held: &'a Held,
    number: u64,
    /// The absolute path, once opened: a `GetMany`'s is the first it was asked for.
    path: Option<String>,
    /// The bytes moved so far.
    bytes: u64,
    /// The id of the `Cancel` that stopped it, if one did and wants an answer.
    cancel: u64,
}

impl<'a> Transfer<'a> {
    fn new(
        out: &'a Out,
        steps: &'a mut mpsc::UnboundedReceiver<(u64, FileStep)>,
        held: &'a Held,
        number: u64,
    ) -> Self {
        Self {
            out,
            steps,
            queue: VecDeque::new(),
            held,
            number,
            path: None,
            bytes: 0,
            cancel: 0,
        }
    }

    async fn first<W: sftp::Wire>(&mut self, s: &mut Sftp<W>, id: u64, step: FileStep) -> Outcome {
        match step {
            FileStep::Get {
                from: FileSource::Path(path),
                offset,
                max,
            } => self.get(s, id, &path, offset, max).await,
            FileStep::Get { .. } => {
                let e = error(
                    JobErrorCode::NotFound,
                    "nothing was copied on this connection",
                );
                answer(self.out, id, Err(e));
                Outcome::Failed
            }
            FileStep::Put {
                path,
                size,
                if_exists,
                modified_at,
            } => {
                let held = HeldPut {
                    transfer: self.number,
                    asked: path,
                    path: String::new(),
                    size,
                    modified_at,
                    if_exists,
                    offset: 0,
                };
                self.put(s, id, held).await
            }
            FileStep::GetMany { paths } => self.get_many(s, id, paths).await,
            _ => {
                answer(self.out, id, Err(out_of_order("a first step")));
                Outcome::Failed
            }
        }
    }

    /// Once the file is closed and an upload's temporary file removed: answers the cancel that
    /// stopped it, and each step that came as it ended for another reason (a cancel too).
    fn settle(&mut self) {
        if self.cancel != 0 {
            answer(self.out, self.cancel, Ok(FileAnswer::Cancelled));
        }
        self.steps.close();
        while let Ok(step) = self.steps.try_recv() {
            self.queue.push_back(step);
        }
        for (id, step) in self.queue.drain(..) {
            match step {
                _ if id == 0 => {}
                FileStep::Cancel => answer(self.out, id, Ok(FileAnswer::Cancelled)),
                _ => answer(self.out, id, Err(ended())),
            }
        }
    }

    /// The next step, `Cancel` once the edge has gone; or the next reply of the target, when the
    /// transfer `waits` for one.
    async fn event<W: sftp::Wire>(&mut self, s: &mut Sftp<W>, waits: bool) -> Event {
        tokio::select! {
            biased;
            step = self.steps.recv() => {
                let (id, step) = step.unwrap_or((0, FileStep::Cancel));
                Event::Step(id, step)
            }
            reply = s.reply(), if waits => match reply {
                Ok((id, reply)) => Event::Reply(id, reply),
                Err(e) => Event::Broken(e),
            },
        }
    }

    /// Queues a step that came; or how the transfer ends by it: a `Cancel`, or more steps
    /// unanswered than the edge may have.
    fn queued(&mut self, id: u64, step: FileStep) -> Option<Outcome> {
        if step == FileStep::Cancel {
            self.cancel = id;
            return Some(Outcome::Cancelled);
        }
        // A `Finish` may follow a full window.
        if self.queue.len() > FILE_WINDOW {
            return Some(self.refuse(id, out_of_order("more steps than its window")));
        }
        self.queue.push_back((id, step));
        None
    }

    /// Ends the transfer for a step it can't take.
    fn refuse(&self, id: u64, e: JobError) -> Outcome {
        answer(self.out, id, Err(e));
        Outcome::Failed
    }

    /// Ends the transfer for `e`, which no step asked for: the first step unanswered, or else the
    /// next to come, is answered with it.
    async fn fail(&mut self, e: JobError) -> Outcome {
        let next = match self.queue.pop_front() {
            Some(next) => Some(next),
            None => self.steps.recv().await,
        };
        match next {
            Some((id, FileStep::Cancel)) => {
                self.cancel = id;
                Outcome::Cancelled
            }
            Some((id, _)) => self.refuse(id, e),
            None => Outcome::Cancelled,
        }
    }

    /// A download of one file: it ends at the size `Opened` says, however the file grows
    /// meanwhile.
    async fn get<W: sftp::Wire>(
        &mut self,
        s: &mut Sftp<W>,
        id: u64,
        path: &str,
        offset: u64,
        max: Option<u64>,
    ) -> Outcome {
        let (real, attrs, h) = match open(s, path, offset, max).await {
            Ok(o) => o,
            Err(e) => return self.refuse(id, e),
        };
        self.path = Some(real.clone());
        answer(
            self.out,
            id,
            Ok(FileAnswer::Opened {
                path: real.clone(),
                size: attrs.size,
                modified_at: attrs.mtime().map(i64::from),
                replaces: false,
            }),
        );
        let mut window = Window::default();
        let mut reading = Reading::new(h, offset, attrs.size.unwrap_or(u64::MAX));
        let mut hash = Sha256::new();
        let mut ended = false;
        let outcome = loop {
            let asks = reading.asks(s, &mut window, 0);
            if !asks.is_empty()
                && let Err(e) = s.send(asks).await
            {
                break self.fail(sftp_error(e, &real)).await;
            }
            match self.queue.front() {
                Some((id, FileStep::Read)) => {
                    if let Some(data) = reading.take(piece(&window)) {
                        hash.update(&data);
                        ended |= data.is_empty();
                        self.bytes += data.len() as u64;
                        answer(self.out, *id, Ok(FileAnswer::Data(data)));
                        self.queue.pop_front();
                        continue;
                    }
                }
                Some((id, FileStep::Finish)) => {
                    let whole = offset == 0 && (ended || attrs.size == Some(self.bytes));
                    let done = FileAnswer::Done {
                        path: real.clone(),
                        size: self.bytes,
                        sha256: whole.then(|| std::mem::take(&mut hash).finalize().into()),
                    };
                    answer(self.out, *id, Ok(done));
                    self.queue.pop_front();
                    break Outcome::Done;
                }
                Some((id, _)) => {
                    let id = *id;
                    self.queue.pop_front();
                    break self.refuse(id, out_of_order("a download's step"));
                }
                None => {}
            }
            match self.event(s, reading.waits()).await {
                Event::Step(id, step) => {
                    if let Some(outcome) = self.queued(id, step) {
                        break outcome;
                    }
                }
                Event::Reply(id, reply) => {
                    if let Err(e) = reading.heard(id, reply, &mut window) {
                        break self.fail(sftp_error(e, &real)).await;
                    }
                }
                Event::Broken(e) => break self.fail(sftp_error(e, &real)).await,
            }
        };
        let (h, pending) = reading.stop();
        s.forget(pending);
        let _ = s.let_go(h).await;
        outcome
    }
}

/// How much one `Read` is answered with: a whole piece, or less where so little may be on its way
/// that a piece would never be there at once.
fn piece(window: &Window) -> usize {
    FILE_PIECE.min(window.bytes() as usize / 2)
}

/// Opens the regular file `path`, of at most `max` bytes, to be read from `offset`: its absolute
/// path, its attributes and its handle.
async fn open<W: sftp::Wire>(
    s: &mut Sftp<W>,
    path: &str,
    offset: u64,
    max: Option<u64>,
) -> Result<(String, Attrs, sftp::Handle), JobError> {
    // STAT first: a FIFO would hang at OPEN (F3).
    let attrs = s
        .stat(path.as_bytes())
        .await
        .map_err(|e| sftp_error(e, path))?;
    if !attrs.is_regular() {
        return Err(precondition(format!(
            "{path} is {}, not a file",
            kind_of(&attrs)
        )));
    }
    if let (Some(size), Some(max)) = (attrs.size, max)
        && size > max
    {
        return Err(error(
            JobErrorCode::OutOfBounds,
            format!("{path} is {size} bytes, over the limit of {max}"),
        ));
    }
    if let Some(size) = attrs.size
        && offset > size
    {
        return Err(error(
            JobErrorCode::OutOfBounds,
            format!("offset {offset} is past the end of {path}, which is {size} bytes"),
        ));
    }
    let real = s
        .realpath(path.as_bytes())
        .await
        .map_err(|e| sftp_error(e, path))?;
    let h = s
        .open(&real, sftp::FXF_READ, &Attrs::default())
        .await
        .map_err(|e| sftp_error(e, path))?;
    Ok((String::from_utf8_lossy(&real).into_owned(), attrs, h))
}
