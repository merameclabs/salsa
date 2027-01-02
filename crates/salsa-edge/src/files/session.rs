//! A session's files: what its page and its target move between them, whatever way they go.
//!
//! - **One table a session,** in the node that runs it, for a person's own session. It holds no
//!   byte of a file but the pieces on their way.
//! - **The ways** differ in what is behind them, a [`Lane`]: the session's own adapter (a
//!   terminal's folders; an rdp session's clipboard and drive), a files connection's
//!   ([`crate::files_via`]), or a task of the edge's that plays an adapter
//!   ([`SessionFiles::attach`]: a way needs nothing else here). Three kinds of transfer serve them
//!   all: an upload the page pushes ([`super::push`]), one the other side pulls
//!   ([`super::pull`]), and a download ([`super::download`]).
//! - **Its task** ([`SessionFiles::start`]) takes what the adapter says about files, which passes
//!   neither the hub nor its queues, and looks every [`TICK`] at what stands still: a transfer
//!   nothing moves in is `paused` after [`PAUSED_AFTER`], and cancelled [`KEPT`] later; one that
//!   ended is forgotten after as long.
//! - **The end.** The session's end fails what is going (`ended`), the server's shutdown too
//!   (`shutdown`), each upload's unfinished file removed from the target. An edge that dies or
//!   hands over ends nothing: the adapter keeps its open uploads, and the next edge goes on with
//!   the one a page starts again ([`SessionFiles::held`]). Downloads and offers go with the edge.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use salsa_control::audit::Event;
use salsa_ipc::{
    CopiedFile, FileAnswer, FileStep, FileWay, FromAdapter, HeldPut, IfExists, ToAdapter,
};
use salsa_proto::files::{self, FilesMessage};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::lane::Lane;
use super::transfer::{Body, Stage, State, Transfer, Why};
use super::{Direction, MAX_TRANSFERS};
use crate::api::{ApiError, Code};
use crate::session::FileEnds;

/// How long a refused login to the folders' ssh target is said before it is tried again.
const LOGIN_REFUSED_FOR: Duration = Duration::from_secs(30);
/// How often a table with something in it is looked at.
const TICK: Duration = Duration::from_secs(5);
/// How long a transfer stands still before it is `paused`.
pub(super) const PAUSED_AFTER: Duration = Duration::from_secs(60);
/// How long a paused transfer waits for its page, and how long an ended one stays listed.
const KEPT: Duration = Duration::from_secs(3600);
/// How long a session with no page goes on for a transfer that stands still.
const HOLDS_FOR: Duration = Duration::from_secs(600);
/// How long the page may be away before the remote's reads of its files fail.
const PAGE_AWAY: Duration = Duration::from_secs(30);
/// How long a part or a download waits for a place among the files going.
pub(super) const ROOM_WAIT: Duration = Duration::from_secs(30);
/// The most transfers a session lists.
const MAX_LISTED: usize = 200;
/// The most copies of one way a session lists: as many files as its drive keeps for a page that
/// takes none.
const MAX_COPIES: usize = 4096;
/// The most files a request to the `[dlp]` webhook names.
const DLP_NAMES: usize = 1000;

/// What the edge gives each session's files.
#[derive(Debug, Clone)]
pub(crate) struct Setup {
    pub(crate) audit: Arc<crate::audit::Audit>,
    /// Where the target's `files` setting is read again while files move.
    pub(crate) db: crate::db::Db,
    /// The server's shutdown, which waits for `tracker`.
    pub(crate) shutdown: CancellationToken,
    pub(crate) tracker: tokio_util::task::TaskTracker,
    /// `[files]`.
    pub(crate) limits: salsa_config::config::Files,
}

/// Whose session it is, and on what.
#[derive(Debug, Clone)]
pub(crate) struct Whose {
    /// The person's principal id: the audit entries' actor.
    pub(crate) actor: String,
    pub(crate) session: String,
    /// An embed session's user, whom its audit entries name.
    pub(crate) user: Option<String>,
    pub(crate) target: String,
    pub(crate) kind: Kind,
}

/// What kind of session it is, which says what ways it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Terminal,
    Rdp,
    Vnc,
}

impl Kind {
    pub(crate) fn of(desktop: bool, rdp: bool) -> Self {
        match (desktop, rdp) {
            (false, _) => Self::Terminal,
            (true, true) => Self::Rdp,
            (true, false) => Self::Vnc,
        }
    }
}

/// Files copied on the target, or written to the session's drive.
#[derive(Debug, Clone)]
pub(super) struct Copied {
    pub(super) id: String,
    pub(super) way: FileWay,
    pub(super) offer: u64,
    pub(super) files: Arc<Vec<CopiedFile>>,
    pub(super) left_out: u32,
    /// A download had it whole.
    taken: bool,
}

/// What a way's host last said of it.
#[derive(Debug, Clone)]
pub(super) struct Ready {
    pub(super) upload: bool,
    pub(super) download: bool,
    pub(super) why: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct Table {
    /// Oldest first.
    pub(super) transfers: Vec<Arc<Transfer>>,
    /// Oldest first.
    pub(super) copies: Vec<Copied>,
    /// Copies no longer listed, whose side hasn't heard yet that nothing more of them is read.
    let_go: Vec<(Arc<Lane>, u64)>,
    pub(super) ready: HashMap<FileWay, Ready>,
    /// The lanes of the ways with something of their own behind them.
    lanes: HashMap<FileWay, Arc<Lane>>,
    /// Since when no connection of the page's is attached.
    page_away: Option<Instant>,
    /// When the ssh target the folders are reached over last refused the login.
    login_refused: Option<Instant>,
}

/// The uploads an earlier edge left open in the adapter.
#[derive(Debug)]
struct Held {
    asked: bool,
    puts: Vec<HeldPut>,
}

#[derive(Debug)]
pub(crate) struct SessionFiles {
    pub(super) setup: Setup,
    pub(crate) whose: Whose,
    /// The session's own adapter.
    pub(crate) own: Arc<Lane>,
    pub(super) table: Mutex<Table>,
    pub(super) recent: super::pull::Recent,
    /// Places for the files going at once.
    room: Arc<Semaphore>,
    /// To the page, through the hub.
    pushes: mpsc::UnboundedSender<FilesMessage>,
    /// The link way, once the person used it.
    pub(super) link: std::sync::OnceLock<Arc<super::link::Link>>,
    /// Held while a connection for the `folder` way is opened, or let go ([`crate::files_via`]).
    pub(crate) opening: tokio::sync::Mutex<()>,
    /// `None` for a session this edge opened.
    held: Option<tokio::sync::Mutex<Held>>,
}

/// A copied file's size, a folder's being nothing.
pub(super) fn size_or_folder(f: &CopiedFile) -> Option<u64> {
    f.size.or(f.folder.then_some(0))
}

impl SessionFiles {
    /// The files of a session that opens (or, `adopted`, goes on from an earlier edge), and the
    /// messages for its page. Its task runs until the session ends, which the messages' reader
    /// shows by going.
    pub(crate) fn start(
        setup: Setup,
        whose: Whose,
        ends: FileEnds,
        adopted: bool,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<FilesMessage>) {
        let (pushes, messages) = mpsc::unbounded_channel();
        // Past every number an earlier edge gave: a thousand transfers a millisecond.
        let first = if adopted {
            salsa_control::store::now_ms().max(1) * 1000
        } else {
            1
        };
        let files = Arc::new(Self {
            setup,
            whose,
            own: Lane::new(ends.to, first),
            table: Mutex::default(),
            recent: super::pull::Recent::default(),
            room: Arc::new(Semaphore::new(MAX_TRANSFERS)),
            pushes,
            link: std::sync::OnceLock::new(),
            opening: tokio::sync::Mutex::default(),
            held: adopted.then(|| {
                tokio::sync::Mutex::new(Held {
                    asked: false,
                    puts: Vec::new(),
                })
            }),
        });
        let task = files.clone().run(ends.from);
        files.setup.tracker.spawn(task);
        (files, messages)
    }

    /// Nothing awaited here may wait for an answer of the session's own adapter, which this loop
    /// hands on.
    async fn run(self: Arc<Self>, mut from: mpsc::UnboundedReceiver<FromAdapter>) {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut unclaimed = self.held.as_ref().map(|_| Instant::now() + KEPT);
        let why = loop {
            tokio::select! {
                biased;
                () = self.setup.shutdown.cancelled() => break Why::shutdown(),
                () = self.pushes.closed() => break Why::ended(),
                message = from.recv() => match message {
                    Some(message) => self.message(None, message).await,
                    None => break Why::ended(),
                },
                _ = tick.tick() => {
                    self.tick().await;
                    if unclaimed.is_some_and(|at| at <= Instant::now()) {
                        unclaimed = None;
                        let files = self.clone();
                        self.setup.tracker.spawn(async move { files.drop_held().await });
                    }
                }
            }
        };
        // The cancels go out while what answers them still runs: at the server's shutdown, those of
        // the requests it ends too, until the session stops.
        let end = async {
            self.end_all(&why).await;
            if self.setup.shutdown.is_cancelled() {
                self.pushes.closed().await;
            }
        };
        tokio::pin!(end);
        let mut adapter = true;
        loop {
            tokio::select! {
                () = &mut end => break,
                message = from.recv(), if adapter => match message {
                    Some(FromAdapter::File { id, answer }) => self.own.answered(id, answer),
                    Some(_) => {}
                    None => {
                        self.own.close();
                        adapter = false;
                    }
                },
            }
        }
        self.own.close();
    }

    pub(super) fn table(&self) -> std::sync::MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Tells the page: what the target's side chose of it made to fit first, as a page drops its
    /// connection at a message it can't read.
    pub(super) fn push(&self, message: FilesMessage) {
        let name = message.name();
        match message.fitted() {
            Some(message) => {
                let _ = self.pushes.send(message);
            }
            None => tracing::warn!(
                message = name,
                "a files message that fits no page isn't sent"
            ),
        }
    }

    /// Gives `way` something of its own behind it: whatever plays an adapter at the other end of
    /// `ends`. It reads [`ToAdapter::FileOffer`], `FileOfferEnd`, `FileBytes` and `File` (the steps
    /// of a [`salsa_ipc::FileSource::Copied`] download), and sends [`FromAdapter::FilesReady`],
    /// `FileWanted`, `FilesCopied` and the steps' answers, as [`salsa_ipc`] says of an rdp
    /// session's adapter. The way ends when it drops its ends.
    pub(crate) fn attach(self: &Arc<Self>, way: FileWay, mut ends: FileEnds) -> Arc<Lane> {
        let lane = Lane::new(ends.to, 1);
        self.table().lanes.insert(way, lane.clone());
        let attached = lane.clone();
        let files = self.clone();
        self.setup.tracker.spawn(async move {
            loop {
                tokio::select! {
                    () = files.pushes.closed() => break,
                    () = files.setup.shutdown.cancelled() => break,
                    message = ends.from.recv() => match message {
                        Some(FromAdapter::File { id, answer }) => lane.answered(id, answer),
                        Some(message) => files.message(Some(&lane), message).await,
                        None => break,
                    },
                }
            }
            lane.close();
            let mut table = files.table();
            if table.lanes.get(&way).is_some_and(|l| Arc::ptr_eq(l, &lane)) {
                table.lanes.remove(&way);
                table.ready.remove(&way);
            }
        });
        attached
    }

    /// What was attached for `way`, while it lasts.
    pub(crate) fn attached(&self, way: FileWay) -> Option<Arc<Lane>> {
        let lane = self.table().lanes.get(&way).cloned();
        lane.filter(|lane| !lane.is_closed())
    }

    /// Once the session has ended, or the server stops.
    pub(crate) async fn ended(&self) {
        tokio::select! {
            () = self.pushes.closed() => {}
            () = self.setup.shutdown.cancelled() => {}
        }
    }

    /// Whether the ssh target the folders are reached over refused the login a moment ago. It may
    /// have been put right since, so this is said for a while alone.
    pub(crate) fn login_refused(&self) -> bool {
        let at = self.table().login_refused;
        at.is_some_and(|at| at.elapsed() < LOGIN_REFUSED_FOR)
    }

    /// The login to that target was `refused`, or taken.
    pub(crate) fn logged_in(&self, refused: bool) {
        let before = self.login_refused();
        self.table().login_refused = refused.then(Instant::now);
        if before != refused {
            self.push(FilesMessage::Changed);
        }
    }

    /// The target's SSH server has no SFTP.
    pub(super) fn no_folder(&self) {
        let ready = Ready {
            upload: false,
            download: false,
            why: Some("no_sftp".into()),
        };
        if (self.table().ready.insert(FileWay::Folder, ready)).is_none() {
            self.push(FilesMessage::Changed);
        }
    }

    /// What is behind `way`: what was attached, else the session's own adapter.
    pub(super) fn lane(&self, way: FileWay) -> Arc<Lane> {
        let table = self.table();
        table.lanes.get(&way).unwrap_or(&self.own).clone()
    }

    /// What `lane` (the session's own adapter without one) says about files.
    async fn message(self: &Arc<Self>, lane: Option<&Arc<Lane>>, message: FromAdapter) {
        let lane = lane.unwrap_or(&self.own);
        match message {
            FromAdapter::File { id, answer } => lane.answered(id, answer),
            FromAdapter::FilesReady {
                way,
                upload,
                download,
                why,
            } => {
                let ready = Ready {
                    upload,
                    download,
                    why,
                };
                self.table().ready.insert(way, ready);
                self.push(FilesMessage::Changed);
            }
            FromAdapter::FileWanted {
                id,
                offer,
                file,
                offset,
                len,
            } => self.wanted(lane, id, offer, (file, offset, len)).await,
            FromAdapter::FileUnwanted { id } => {
                for t in self.pulls(lane) {
                    t.unwanted(id);
                }
            }
            FromAdapter::FilesCopied {
                offer,
                way,
                files,
                left_out,
            } => self.copied((offer, way), files, left_out).await,
            FromAdapter::FilesGone { offer } => {
                let gone = {
                    let mut table = self.table();
                    let at = (table.copies.iter()).position(|c| {
                        c.offer == offer && Arc::ptr_eq(lane, &self.lane_in(&table, c.way))
                    });
                    at.map(|at| table.copies.remove(at).id)
                };
                if let Some(offer) = gone {
                    self.push(FilesMessage::Gone { offer });
                }
                self.let_go(lane, offer).await;
            }
            FromAdapter::FileNotice { path, message } => self.push(FilesMessage::Notice {
                name: Some(path),
                text: message,
            }),
            FromAdapter::OfferLeft { offer, files, why } => {
                let found = (self.pulls(lane).into_iter())
                    .find(|t| matches!(&t.body, Body::Pull(p) if p.offer == offer));
                if let Some(t) = found {
                    t.not_pasted(self, &files, why);
                }
            }
            _ => {}
        }
    }

    fn lane_in(&self, table: &Table, way: FileWay) -> Arc<Lane> {
        table.lanes.get(&way).unwrap_or(&self.own).clone()
    }

    async fn copied(
        &self,
        (offer, way): (u64, FileWay),
        mut files: Vec<CopiedFile>,
        left_out: u32,
    ) {
        if files.is_empty() {
            return;
        }
        for f in &mut files {
            f.size = files::size(f.size);
        }
        let id = format!("{}-{offer}", way.as_str());
        // The files, or of folders alone those.
        let count = match files.iter().filter(|f| !f.folder).count() as u64 + u64::from(left_out) {
            0 => files.len() as u64,
            n => n,
        };
        let message = FilesMessage::Copied {
            offer: id.clone(),
            way: way.as_str().into(),
            count,
            // The first that have one.
            names: (files.iter())
                .filter_map(|f| files::line(&f.path))
                .take(files::MAX_NAMES)
                .collect(),
            bytes: (left_out == 0)
                .then(|| files::size_of_all(files.iter().map(size_or_folder)))
                .flatten(),
        };
        let copied = Copied {
            id: id.clone(),
            way,
            offer,
            files: Arc::new(files),
            left_out,
            taken: false,
        };
        let (again, oldest, refused) = {
            let mut table = self.table();
            match table.copies.iter_mut().find(|c| c.id == id) {
                // Renamed there, or its size is known now.
                Some(c) => {
                    *c = copied;
                    (true, None, None)
                }
                None => {
                    // What nobody took is somebody's file: the new one is refused, never an old one
                    // dropped.
                    let full = table.copies.iter().filter(|c| c.way == way).count() >= MAX_COPIES;
                    let oldest = (full.then(|| {
                        let taken = |c: &Copied| c.way == way && c.taken;
                        table.copies.iter().position(taken)
                    }))
                    .flatten()
                    .map(|at| table.copies.remove(at));
                    if full && oldest.is_none() {
                        (false, None, Some(copied.files[0].path.clone()))
                    } else {
                        table.copies.push(copied);
                        (false, oldest, None)
                    }
                }
            }
        };
        if let Some(name) = refused {
            let text = "too many files wait to be downloaded here".into();
            let name = Some(name);
            self.push(FilesMessage::Notice { name, text });
            self.let_go(&self.lane(way), offer).await;
            return;
        }
        self.push(if again {
            FilesMessage::Changed
        } else {
            message
        });
        if let Some(oldest) = oldest {
            let lane = self.lane(oldest.way);
            self.push(FilesMessage::Gone { offer: oldest.id });
            self.let_go(&lane, oldest.offer).await;
        }
    }

    /// Transfer `t` is done: if it was of a copy, that one may make place for others.
    pub(super) fn taken(&self, t: &Transfer) {
        if let Some(offer) = t.copied() {
            let mut table = self.table();
            for c in &mut table.copies {
                c.taken |= c.offer == offer && c.way == t.way;
            }
        }
    }

    /// The person doesn't want the copy `id`: it is listed no more, and its side hears that
    /// nothing more of it is read.
    pub(super) async fn dismiss(&self, id: &str) -> Result<(), ApiError> {
        let found = {
            let mut table = self.table();
            let at = table.copies.iter().position(|c| c.id == id);
            at.map(|at| table.copies.remove(at))
        };
        let copied = found.ok_or_else(|| {
            ApiError::new(Code::NotFound, "those files are no longer there to copy")
        })?;
        self.push(FilesMessage::Gone { offer: copied.id });
        self.let_go(&self.lane(copied.way), copied.offer).await;
        Ok(())
    }

    /// Nobody can start a download of `lane`'s copy `offer` any more: its side hears so at once, or
    /// once the downloads of it that go have ended.
    async fn let_go(&self, lane: &Arc<Lane>, offer: u64) {
        self.table().let_go.push((lane.clone(), offer));
        self.end_copies().await;
    }

    async fn end_copies(&self) {
        let over = {
            let mut table = self.table();
            let Table {
                transfers, let_go, ..
            } = &mut *table;
            let read = |lane: &Arc<Lane>, offer: u64| {
                transfers.iter().any(|t| {
                    t.copied() == Some(offer)
                        && Arc::ptr_eq(&t.lane, lane)
                        && !t.standing().state.ended()
                })
            };
            let (read, over): (Vec<_>, Vec<_>) =
                (let_go.drain(..)).partition(|(lane, offer)| read(lane, *offer));
            *let_go = read;
            over
        };
        for (lane, offer) in over {
            lane.tell(ToAdapter::CopiedEnd { offer }).await;
        }
    }

    /// Whether the remote has the person's offers in its Salsa drive too.
    pub(super) fn has_drive(&self) -> bool {
        let table = self.table();
        (table.ready.get(&FileWay::Drive)).is_some_and(|r| r.upload && r.why.is_none())
    }

    /// The offers `lane`'s side may read.
    fn pulls(&self, lane: &Arc<Lane>) -> Vec<Arc<Transfer>> {
        (self.table().transfers.iter())
            .filter(|t| matches!(t.body, Body::Pull(_)) && Arc::ptr_eq(&t.lane, lane))
            .cloned()
            .collect()
    }

    async fn wanted(self: &Arc<Self>, lane: &Arc<Lane>, id: u64, offer: u64, ask: (u32, u64, u32)) {
        let away = (self.table().page_away).is_some_and(|since| since.elapsed() >= PAGE_AWAY);
        let transfer = (self.pulls(lane).into_iter())
            .find(|t| matches!(&t.body, Body::Pull(p) if p.offer == offer));
        let refused = match transfer {
            _ if away => "the page that has the file is closed",
            Some(t) => match t.wanted(self, id, ask).await {
                Ok(()) => return,
                Err(why) => why,
            },
            None => "the file is no longer offered",
        };
        lane.tell(super::pull::refusal(id, refused)).await;
    }

    /// Whether the page is attached, as the hub sees it.
    pub(crate) fn page(&self, attached: bool) {
        let mut table = self.table();
        if attached {
            table.page_away = None;
        } else if table.page_away.is_none() {
            table.page_away = Some(Instant::now());
        }
    }

    /// Whether a session with no page goes on for its files: one moved lately, and isn't at its
    /// end. One the page never began, or stands still for [`HOLDS_FOR`], holds nothing.
    pub(crate) fn holds_session(&self) -> bool {
        let table = self.table();
        table.transfers.iter().any(|t| {
            let s = t.standing();
            // Of an offer, only a file the remote has read a part of is lost with the session.
            let held = match t.body {
                Body::Pull(_) => s.files.iter().any(|f| f.stage == Stage::Going),
                _ => true,
            };
            held && matches!(s.state, State::Going | State::Paused)
                && s.touched.elapsed() < HOLDS_FOR
        })
    }

    async fn tick(self: &Arc<Self>) {
        let transfers = self.table().transfers.clone();
        let away = (self.table().page_away).is_some_and(|since| since.elapsed() >= PAGE_AWAY);
        let mut forgotten = Vec::new();
        for t in &transfers {
            if away {
                t.refuse_asks().await;
            }
            let (state, still) = {
                let s = t.standing();
                (s.state, s.touched.elapsed())
            };
            let offer = matches!(t.body, Body::Pull(_));
            if offer && still >= PAUSED_AFTER {
                self.recent.still(t);
            }
            match state {
                _ if t.lane.is_closed() && !state.ended() => {
                    self.end_apart(t, State::Failed, Why::unavailable());
                }
                State::Going | State::Paused if still >= PAUSED_AFTER && t.off_clipboard(self) => {}
                // An offer waits for the remote as long as its page does.
                State::Waiting if offer => {}
                State::Waiting | State::Going if still >= PAUSED_AFTER => t.pause(self),
                State::Paused if still >= KEPT => {
                    self.end_apart(t, State::Cancelled, Why::left());
                }
                // What was pasted may be pasted again.
                State::Done if offer => {}
                // So may what the clipboard couldn't have, from the drive, until it is withdrawn.
                State::Failed if offer && !t.stop.is_cancelled() => {}
                s if s.ended() && still >= KEPT => forgotten.push(t.id.clone()),
                _ => {}
            }
        }
        if !forgotten.is_empty() {
            self.table()
                .transfers
                .retain(|t| !forgotten.contains(&t.id));
        }
        self.end_copies().await;
        let moving = |t: &Arc<Transfer>| t.standing().touched.elapsed() < PAUSED_AFTER;
        if transfers.iter().any(moving) {
            let files = self.clone();
            (self.setup.tracker).spawn(async move { files.setting(transfers).await });
        }
    }

    /// Ends what the target's `files` setting, or that of the ssh target its folders are reached
    /// over, no longer allows.
    async fn setting(self: Arc<Self>, transfers: Vec<Arc<Transfer>>) {
        let name = self.whose.target.clone();
        let read = self.setup.db.run(move |s| {
            let Some(target) = s.target(&name)? else {
                return Ok(None);
            };
            let via = crate::files_via::named(s, &target)?;
            Ok(Some((target, via)))
        });
        let (target, via) = match read.await {
            Ok(Some(read)) => read,
            // A target that is gone ends the session.
            Ok(None) => return,
            Err(e) => {
                tracing::warn!(session = self.whose.session, error = %e, "a target's files setting not read");
                return;
            }
        };
        for t in &transfers {
            let why = super::forbidden(&target, via.as_ref(), t.way, t.direction);
            let Some(why) = why else {
                continue;
            };
            if t.standing().state.ended() {
                // What is done may be being read again.
                t.cut.cancel();
                continue;
            }
            self.end(t, State::Failed, &Why::new("policy_refused", why))
                .await;
        }
    }

    /// [`Self::end`], in a task of its own.
    fn end_apart(self: &Arc<Self>, transfer: &Arc<Transfer>, state: State, why: Why) {
        let (files, transfer) = (self.clone(), transfer.clone());
        (self.setup.tracker).spawn(async move { files.end(&transfer, state, &why).await });
    }

    /// Ends `transfer` (a finished file of it stays done): its open uploads are removed from the
    /// target, and its offer is withdrawn.
    pub(super) async fn end(self: &Arc<Self>, transfer: &Arc<Transfer>, state: State, why: &Why) {
        let open = transfer.end(self, state, why);
        for number in open {
            transfer.lane.cancel(number).await;
        }
        let finished = tokio::time::timeout(super::CANCEL_WAIT, transfer.finishes());
        if finished.await.is_err() {
            for number in transfer.give_up(self) {
                transfer.lane.cancel(number).await;
            }
        }
        if let Body::Pull(pull) = &transfer.body {
            transfer.refuse_asks().await;
            transfer
                .lane
                .tell(ToAdapter::FileOfferEnd { offer: pull.offer })
                .await;
            self.recent.still(transfer);
        }
    }

    async fn end_all(self: &Arc<Self>, why: &Why) {
        let transfers = self.table().transfers.clone();
        let going = (transfers.iter())
            .filter(|t| !t.standing().state.ended())
            .map(|t| {
                // An offer nobody read fails nothing.
                let state = match t.standing().state {
                    State::Waiting => State::Cancelled,
                    _ => State::Failed,
                };
                self.end(t, state, why)
            });
        futures_util::future::join_all(going).await;
    }

    /// A transfer by its id.
    pub(super) fn transfer(&self, id: &str) -> Result<Arc<Transfer>, ApiError> {
        (self.table().transfers.iter())
            .find(|t| t.id == id)
            .cloned()
            .ok_or_else(|| ApiError::new(Code::NotFound, "no transfer of this session has that id"))
    }

    /// Lists a new transfer, and forgets the oldest ended one past [`MAX_LISTED`].
    pub(super) fn list(&self, transfer: &Arc<Transfer>) -> Result<(), ApiError> {
        let mut table = self.table();
        if table.transfers.len() >= MAX_LISTED {
            let ended = table
                .transfers
                .iter()
                .position(|t| t.standing().state.ended());
            let Some(at) = ended else {
                return Err(ApiError::new(
                    Code::Busy,
                    format!("this session has {MAX_LISTED} transfers already; cancel one"),
                ));
            };
            table.transfers.remove(at);
        }
        table.transfers.push(transfer.clone());
        Ok(())
    }

    pub(super) fn forget(&self, id: &str) {
        self.table().transfers.retain(|t| t.id != id);
    }

    /// A place among the files going at once, if one is free.
    pub(super) fn try_room(&self) -> Option<OwnedSemaphorePermit> {
        self.room.clone().try_acquire_owned().ok()
    }

    /// A place among the files going at once: waits for one [`ROOM_WAIT`].
    pub(super) async fn room(&self) -> Result<OwnedSemaphorePermit, ApiError> {
        match tokio::time::timeout(ROOM_WAIT, self.room.clone().acquire_owned()).await {
            Ok(Ok(permit)) => Ok(permit),
            _ => Err(ApiError::new(
                Code::Busy,
                format!("{MAX_TRANSFERS} files are moving in this session already"),
            )),
        }
    }

    /// The upload an earlier edge left open in the session's adapter for `asked`, taken out: of the
    /// same size, changed at the same time, with the same wish for a name that is taken. One whose
    /// page didn't say when it changed may be another version: it starts anew.
    pub(super) async fn held(
        &self,
        asked: &str,
        what: (u64, Option<i64>, IfExists),
    ) -> Option<HeldPut> {
        what.1?;
        let mut held = self.held.as_ref()?.lock().await;
        self.ask_held(&mut held).await;
        let at = (held.puts.iter())
            .position(|p| p.asked == asked && (p.size, p.modified_at, p.if_exists) == what)?;
        Some(held.puts.remove(at))
    }

    async fn ask_held(&self, held: &mut Held) {
        if !std::mem::replace(&mut held.asked, true)
            && let Ok(FileAnswer::Held(puts)) = self.own.step(0, FileStep::Held).await
        {
            held.puts = puts;
        }
    }

    /// Cancels the uploads an earlier edge left open that no page went on with.
    async fn drop_held(&self) {
        let Some(held) = &self.held else { return };
        let puts = {
            let mut held = held.lock().await;
            self.ask_held(&mut held).await;
            std::mem::take(&mut held.puts)
        };
        for put in puts {
            self.own.cancel(put.transfer).await;
            self.audit(
                (Direction::Upload, None),
                super::Ending {
                    path: put.path,
                    bytes: put.offset,
                    outcome: "cancelled",
                    reason: None,
                    sha256: None,
                },
            );
        }
    }

    /// A file's `file.transferred`; the old operations name no way.
    pub(super) fn audit(&self, (direction, way): (Direction, Option<FileWay>), end: super::Ending) {
        self.setup.audit.append(
            &self.whose.actor,
            &self.whose.session,
            Event::FileTransferred {
                direction: direction.as_str(),
                way: way.map(FileWay::as_str),
                path: end.path,
                bytes: end.bytes,
                outcome: end.outcome,
                reason: end.reason,
                sha256: end.sha256,
                user: self.whose.user.clone(),
            },
        );
    }

    /// The `file` mark in a desktop's recording, for a file its own adapter's steps didn't move.
    pub(super) fn mark(&self, t: &Transfer, path: &str, bytes: u64, stage: Stage) {
        if matches!(t.body, Body::Pull(_)) || !Arc::ptr_eq(&t.lane, &self.own) {
            let mark = ToAdapter::FileMark {
                way: t.way,
                upload: t.direction == Direction::Upload,
                path: path.to_owned(),
                bytes,
                outcome: stage.as_str().into(),
            };
            let own = self.own.clone();
            tokio::spawn(async move { own.tell(mark).await });
        }
    }

    /// Asks the `[dlp]` webhook about a desktop's transfer of `files`, by name and size, never
    /// content: an answer but yes, or none, refuses it.
    pub(super) async fn ask_dlp(
        &self,
        direction: Direction,
        way: FileWay,
        files: &[(String, Option<u64>)],
    ) -> Result<(), ApiError> {
        let Some(dlp) = self.setup.audit.clipboard().dlp else {
            return Ok(());
        };
        if self.whose.kind == Kind::Terminal {
            return Ok(());
        }
        let listed: Vec<_> = (files.iter().take(DLP_NAMES))
            .map(|(name, size)| serde_json::json!({"name": name, "bytes": size}))
            .collect();
        let body = serde_json::json!({
            "version": 1,
            "kind": "files",
            "direction": match direction {
                Direction::Upload => "to_remote",
                Direction::Download => "from_remote",
            },
            "way": way.as_str(),
            "session": self.whose.session,
            "target": self.whose.target,
            "person": self.whose.actor,
            "count": files.len(),
            "files": listed,
        });
        let decision = dlp
            .decide(&serde_json::to_vec(&body).expect("JSON serializes"))
            .await;
        if decision.allows() {
            return Ok(());
        }
        tracing::warn!(
            session = self.whose.session,
            ?decision,
            "the DLP webhook didn't allow a file transfer"
        );
        Err(ApiError::new(
            Code::Forbidden,
            "your organisation's data policy doesn't allow this transfer",
        ))
    }
}

#[cfg(test)]
impl SessionFiles {
    /// A session's files whose adapter the test plays: what it is sent, what it says, and what
    /// goes to the page.
    pub(crate) fn played(setup: Setup, whose: Whose, adopted: bool) -> (Arc<Self>, Played) {
        let (to, adapter) = mpsc::channel(64);
        let (says, from) = mpsc::unbounded_channel();
        let (files, page) = Self::start(setup, whose, FileEnds { to, from }, adopted);
        let played = Played {
            adapter,
            says,
            page,
        };
        (files, played)
    }

    /// The bytes its offers hold for the remote's reads.
    pub(crate) fn offered_bytes(&self) -> usize {
        self.recent.bytes()
    }

    /// How many more files may go now.
    pub(crate) fn places(&self) -> usize {
        self.room.available_permits()
    }

    /// Takes every place: the next transfer is refused until they are dropped.
    pub(crate) fn hold_all(&self) -> OwnedSemaphorePermit {
        self.room
            .clone()
            .try_acquire_many_owned(MAX_TRANSFERS as u32)
            .unwrap()
    }
}

#[cfg(test)]
pub(crate) struct Played {
    pub(crate) adapter: mpsc::Receiver<ToAdapter>,
    pub(crate) says: mpsc::UnboundedSender<FromAdapter>,
    pub(crate) page: mpsc::UnboundedReceiver<FilesMessage>,
}
