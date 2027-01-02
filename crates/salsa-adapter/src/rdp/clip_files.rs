//! Files on an rdp session's clipboard (MS-RDPECLIP's file streams), beside [`super::clip`]'s
//! text, HTML and images, on the same channel.
//!
//! - **Only as the target's `files` setting allows.** With neither direction the channel's
//!   capabilities say nothing of files, as before there were any. With a direction allowed and the
//!   clipboard off, the channel is there for files alone.
//! - **To the host:** an offer of the page's ([`super::offered`]) is a file list on the host's
//!   clipboard. A paste there reads each file by ranges, at 64-bit offsets, several at once and in
//!   any order, and each request is answered when its bytes have come from the page: at most
//!   [`ANSWERS`] bytes of answers are made or waiting to be written at a time. A read that can't be
//!   answered fails, and Explorer shows its error.
//! - **The host's locks:** a request under a lock reads the offer that was on the clipboard when
//!   the host locked it, whatever is there now.
//! - **From the host:** a copy of files there is told to the edge as it is listed
//!   ([`FromAdapter::FilesCopied`]), its names made legal and its count bounded; no byte of them is
//!   asked for until the person wants it ([`FileStep::Get`]). Then each of the edge's `Read`s is a
//!   range asked of the host, as many at once as it answers promptly ([`Window`]), from any offset.
//! - **A copy outlives the clipboard it was on** where the host has locks: a download goes on, and
//!   the lock is kept for it. Where it hasn't, a newer copy there ends the older one's downloads,
//!   since the host would answer from the newer one's files.
//! - **A download keeps the host's clipboard.** Windows fails every read of a copy, locked or not,
//!   once this client puts anything on the clipboard, files or text. So while a copy is read, and
//!   for [`BETWEEN`] after, the page is told that no files go that way, and an offer or a text that
//!   comes all the same waits for the end, with a notice.
//! - **A host without huge files** (`CB_HUGE_FILE_SUPPORT_ENABLED`) moves files below 4 GiB alone.
//!   IronRDP stops at 2 GiB there: [`ClipFiles::ask`] goes round that.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ironrdp_cliprdr::CliprdrClient;
use ironrdp_cliprdr::pdu::{
    ClipboardFileAttributes, ClipboardGeneralCapabilityFlags as Flags, ClipboardPdu,
    FileContentsFlags, FileContentsRequest, FileContentsResponse, FileDescriptor, LockDataId,
};
use ironrdp_svc::{ChannelFlags, SvcMessage, SvcProcessor as _};
use salsa_ipc::{
    CopiedFile, FILE_PIECE, FILE_WINDOW, FileAnswer, FileSource, FileStep, FileWay, FilesPolicy,
    FromAdapter, JobError, JobErrorCode, LeftWhy, MAX_FILES,
};
use sha2::{Digest as _, Sha256};

use super::clip::Did;
use super::offered::{self, Offers, Reader};

/// The largest message a file list of [`MAX_FILES`] makes: CLIPRDR's header, the count, and a
/// descriptor each.
pub const MAX_LIST_MESSAGE: usize = 8 + 4 + 592 * MAX_FILES;
/// The most bytes of answers to the host at once: reads that wait for the page, and what waits to
/// be written. One read may be as long as it.
pub const ANSWERS: usize = offered::MAX_READ as usize;
/// The most requests of the host's that wait for a place among them: one more fails at once.
const MAX_REQUESTS: usize = 1024;
/// The most of the host's locks that hold an offer. One more releases the oldest.
const MAX_LOCKS: usize = 16;
/// The most copies of the host's kept, each with its lock: a further one isn't asked for.
const MAX_COPIES: usize = 16;
/// How long a lock on a copy the host has replaced is kept with nothing read under it.
const LOCK_IDLE: Duration = Duration::from_secs(120);
/// A download nobody reads from for now has its lock used this often, so that it is kept.
const LOCK_USE: Duration = Duration::from_secs(45);
/// How long the host has to answer a request for a file's bytes.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);
/// How often the timers are looked at while there is something to time.
const TICK: Duration = Duration::from_secs(5);
/// A host that hasn't opened its clipboard channel by now doesn't.
const READY_BY: Duration = Duration::from_secs(10);
/// How long after a download's end its copy counts as read still: the next of its files follows
/// within that.
const BETWEEN: Duration = Duration::from_secs(3);
/// How long a paste of what is off the host's clipboard may read nothing and still count as one.
const PASTE_IDLE: Duration = Duration::from_secs(60);
/// Files from this size on need the host's huge-file support.
const HUGE: u64 = 1 << 32;
/// From here on IronRDP refuses a range on a host without it.
const IRONRDP_HUGE: u64 = 1 << 31;
/// 1601 to 1970, in seconds: a FILETIME's epoch, and Unix's.
const EPOCH: i64 = 11_644_473_600;

/// What the host copied, as it listed it.
#[derive(Debug)]
struct Copied {
    /// What the edge knows it by.
    offer: u64,
    /// The lock it is read under, where the host has locks.
    lock: Option<u32>,
    /// By the index the edge knows each by.
    files: Vec<Listed>,
    /// It is what the host's clipboard has now.
    current: bool,
    /// When something was last read under its lock.
    used: Instant,
}

#[derive(Debug)]
struct Listed {
    /// The host's index for it.
    index: i32,
    file: CopiedFile,
}

/// A download of one copied file: the edge's transfer.
struct Download {
    copied: u64,
    lock: Option<u32>,
    index: i32,
    path: String,
    modified_at: Option<i64>,
    size: Option<u64>,
    /// A `Get` that waits for the file's size: its id, its offset and its most.
    opening: Option<(u64, u64, Option<u64>)>,
    /// Where the next `Read`'s piece starts.
    next: u64,
    /// The edge's `Read`s, in order.
    pieces: VecDeque<Piece>,
    /// Of the bytes given, when they start at the file's first.
    hash: Option<Sha256>,
    given: u64,
}

/// A piece the edge has room for.
struct Piece {
    id: u64,
    offset: u64,
    len: usize,
    data: Vec<u8>,
    /// The rest of it is asked for.
    asked: bool,
}

/// How a download ended, for the recording.
#[derive(Debug, PartialEq, Eq)]
pub struct Ending {
    pub path: String,
    pub bytes: u64,
    pub outcome: &'static str,
}

/// Where in a file, and how many bytes.
type Range = (u64, usize);

/// A request to the host that isn't answered yet.
#[derive(Debug, Clone, Copy)]
struct Asked {
    transfer: u64,
    /// A piece's offset and how much was asked for; `None` for the file's size.
    range: Option<Range>,
    at: Instant,
}

/// A request of the host's for an offered file's bytes.
#[derive(Debug, Clone, Copy)]
struct Request {
    stream: u32,
    offer: u64,
    file: u32,
    offset: u64,
    len: u32,
}

/// One being read.
#[derive(Debug)]
struct Answering {
    token: u64,
    stream: u32,
    len: usize,
    result: Option<Result<Vec<u8>, ()>>,
}

/// How many requests to have at the host at once. The host sends its answers on the connection its
/// pictures come on, so no more than it answers promptly: one more after each quick answer, half
/// after a slow one.
#[derive(Debug)]
struct Window {
    size: usize,
    halved: Option<Instant>,
}

impl Window {
    const QUICK: Duration = Duration::from_millis(100);
    const SLOW: Duration = Duration::from_millis(300);

    fn answered(&mut self, asked: Instant, now: Instant) {
        let took = now.saturating_duration_since(asked);
        if took <= Self::QUICK {
            self.size = (self.size + 1).min(FILE_WINDOW);
        } else if took >= Self::SLOW && self.halved.is_none_or(|at| at <= asked) {
            self.size = (self.size / 2).max(1);
            self.halved = Some(now);
        }
    }
}

/// The clipboard's files.
pub struct ClipFiles {
    policy: FilesPolicy,
    /// What the host's capabilities and this client's have in common, once the host said.
    caps: Option<Flags>,
    /// The channel is open.
    ready: bool,
    /// What the edge was last told of both directions.
    told: Option<(bool, bool)>,
    started: Instant,

    /// The offer on the host's clipboard, or to be there once the channel is open.
    current: Option<u64>,
    /// The offer that waits for the downloads to end.
    waits: Option<u64>,
    /// When a download last took a step, until [`BETWEEN`] after the last one's end.
    read_at: Option<Instant>,
    /// What each offer's file list named: the offer's index of each entry, `None` for a folder
    /// that the offer only implies.
    lists: HashMap<u64, Arc<[Option<u32>]>>,
    /// The offers the host has locked that are off its clipboard: since when it read nothing of
    /// each, `None` once the edge heard that it is over.
    lost: HashMap<u64, Option<Instant>>,
    /// The host's locks, oldest first, and the offer each is on.
    locks: VecDeque<(u32, Option<u64>)>,
    requests: VecDeque<Request>,
    answering: VecDeque<Answering>,
    next_token: u64,

    copies: Vec<Copied>,
    next_copy: u64,
    downloads: HashMap<u64, Download>,
    asked: HashMap<u32, Asked>,
    next_stream: u32,
    window: Window,
    ends: Vec<Ending>,
    ticked: Instant,
}

impl std::fmt::Debug for ClipFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClipFiles")
            .field("policy", &self.policy)
            .field("current", &self.current)
            .field("copies", &self.copies.len())
            .field("downloads", &self.downloads.len())
            .finish_non_exhaustive()
    }
}

fn error(code: JobErrorCode, message: impl Into<String>) -> JobError {
    JobError {
        code,
        message: message.into(),
    }
}

fn gone() -> JobError {
    error(
        JobErrorCode::NotFound,
        "the files are no longer on the remote computer's clipboard",
    )
}

fn message(pdu: ClipboardPdu<'static>) -> SvcMessage {
    SvcMessage::from(pdu).with_flags(ChannelFlags::SHOW_PROTOCOL)
}

impl ClipFiles {
    pub fn new(policy: FilesPolicy) -> Self {
        let now = Instant::now();
        Self {
            policy,
            caps: None,
            ready: false,
            told: None,
            started: now,
            current: None,
            waits: None,
            read_at: None,
            lists: HashMap::new(),
            lost: HashMap::new(),
            locks: VecDeque::new(),
            requests: VecDeque::new(),
            answering: VecDeque::new(),
            next_token: 1,
            copies: Vec::new(),
            next_copy: 1,
            downloads: HashMap::new(),
            asked: HashMap::new(),
            next_stream: 1,
            window: Window {
                size: 2,
                halved: None,
            },
            ends: Vec::new(),
            ticked: now,
        }
    }

    /// A direction is allowed.
    pub fn any(&self) -> bool {
        self.policy.upload || self.policy.download
    }

    /// The capabilities the channel announces for files: none when no direction is allowed.
    pub fn capabilities(&self) -> Flags {
        if !self.any() {
            return Flags::empty();
        }
        Flags::STREAM_FILECLIP_ENABLED
            | Flags::FILECLIP_NO_FILE_PATHS
            | Flags::CAN_LOCK_CLIPDATA
            | Flags::HUGE_FILE_SUPPORT_ENABLED
    }

    /// The channel's processor. Its locks are kept while they are used, however long a download
    /// takes.
    pub fn processor(
        &self,
        backend: Box<dyn ironrdp_cliprdr::backend::CliprdrBackend>,
    ) -> CliprdrClient {
        CliprdrClient::with_all_config(backend, LOCK_IDLE, Duration::MAX, ANSWER_TIMEOUT)
    }

    /// A new connection ([`super::clip::Clip::reconnected`]): what the old host was doing ends.
    /// The page's offer goes on the new clipboard once its channel is open.
    pub fn reconnected(&mut self, offers: &mut Offers<Reader>, now: Instant) -> Did {
        let mut did = Did::default();
        offers.forget(|reader| matches!(reader, Reader::Clip(_)), now);
        self.caps = None;
        self.ready = false;
        self.started = now;
        self.locks.clear();
        self.requests.clear();
        self.answering.clear();
        self.asked.clear();
        for transfer in self.downloads.keys().copied().collect::<Vec<_>>() {
            let lost = error(
                JobErrorCode::TargetUnavailable,
                "the remote computer's connection was lost",
            );
            self.fail(transfer, &lost, &mut did);
        }
        for copied in std::mem::take(&mut self.copies) {
            if copied.current {
                did.edge.push(FromAdapter::FilesGone {
                    offer: copied.offer,
                });
            }
        }
        self.read_at = None;
        self.current = self.waits.take().or(self.current);
        self.tidy_lists(&mut did);
        self.tell(&mut did);
        did
    }

    fn has(&self, flag: Flags) -> bool {
        self.caps.is_some_and(|caps| caps.contains(flag))
    }

    /// The host's capabilities, as negotiated.
    pub fn negotiated(&mut self, caps: Flags) {
        self.caps = Some(caps);
    }

    /// The channel is open: what was offered before goes on the clipboard.
    pub fn opened(
        &mut self,
        cliprdr: &mut CliprdrClient,
        offers: &Offers<Reader>,
        did: &mut Did,
    ) -> bool {
        self.ready = true;
        self.tell(did);
        match self.current {
            Some(offer) => self.advertise(cliprdr, offers, offer, did),
            None => false,
        }
    }

    /// Tells the edge which directions the host takes, when that changed.
    fn tell(&mut self, did: &mut Did) {
        if !self.any() {
            return;
        }
        let takes = self.ready && self.has(Flags::STREAM_FILECLIP_ENABLED);
        let upload = takes && self.policy.upload && !self.reading();
        let ways = (upload, takes && self.policy.download);
        if self.told == Some(ways) {
            return;
        }
        self.told = Some(ways);
        let why = match ways {
            _ if takes => None,
            (false, false) if self.ready => Some("host_refuses"),
            (false, false) => Some("connecting"),
            _ => None,
        };
        did.edge.push(FromAdapter::FilesReady {
            way: FileWay::Clipboard,
            upload: ways.0,
            download: ways.1,
            why: why.map(str::to_owned),
        });
    }

    /// A copy of the host's is read, or was within [`BETWEEN`].
    pub fn reading(&self) -> bool {
        self.read_at.is_some()
    }

    /// Whether the downloads have just been over for [`BETWEEN`]: what waited may go.
    pub fn over(&mut self, did: &mut Did, now: Instant) -> bool {
        let over = self.read_at.is_some_and(|at| now >= at + BETWEEN);
        if !over || !self.downloads.is_empty() {
            return false;
        }
        self.read_at = None;
        self.tell(did);
        true
    }

    /// The offer that waited for that.
    pub fn waited(&mut self) -> Option<u64> {
        self.waits.take()
    }

    /// Text, HTML or an image waits for the downloads in an offer's place.
    pub fn outwaited(&mut self, did: &mut Did) {
        if let Some(offer) = self.waits.take() {
            did.edge.push(replaced(offer));
        }
    }

    // --- To the host -----------------------------------------------------------------------------

    /// The page's `offer` is for the clipboard: a list of its files goes there, now or when the
    /// channel opens. Whether one went.
    pub fn offer(
        &mut self,
        cliprdr: Option<&mut CliprdrClient>,
        offers: &Offers<Reader>,
        offer: u64,
        did: &mut Did,
    ) -> bool {
        if !self.policy.upload {
            return false;
        }
        if self.reading() {
            self.waits = Some(offer);
            did.edge.push(waits_notice("these files go"));
            return false;
        }
        self.current = Some(offer);
        self.tidy_lists(did);
        match cliprdr {
            Some(cliprdr) if cliprdr.is_ready() => self.advertise(cliprdr, offers, offer, did),
            _ => false,
        }
    }

    /// Text, HTML or an image takes the offer's place on the host's clipboard.
    /// The copies there are gone with that: not on it, and no longer read.
    pub fn replaced(&mut self, did: &mut Did) {
        self.superseded_by_list(did);
        self.current = None;
        self.outwaited(did);
        self.tidy_lists(did);
    }

    /// Whether the offer that ended, `offer`, is on the host's clipboard, which then has to be
    /// emptied.
    pub fn ended(&mut self, offer: u64) -> bool {
        self.waits.take_if(|waits| *waits == offer);
        let current = self.current == Some(offer);
        if current {
            self.current = None;
        }
        // (The edge ended it: nothing of it is news there.)
        self.lists.remove(&offer);
        self.lost.remove(&offer);
        current && self.ready
    }

    /// Lists are kept for the offer on the clipboard, and the ones the host has locked: of another
    /// the host can paste nothing any more, and the edge hears so.
    fn tidy_lists(&mut self, did: &mut Did) {
        let (current, locks) = (self.current, &self.locks);
        self.lists.retain(|offer, _| {
            let kept = current == Some(*offer) || locks.iter().any(|l| l.1 == Some(*offer));
            // (None: told already.)
            if !kept && self.lost.remove(offer) != Some(None) {
                did.edge.push(replaced(*offer));
            }
            kept
        });
    }

    /// A host may lock what it never pastes, or forget to let go of it: what is off its clipboard
    /// and wasn't read for [`PASTE_IDLE`] is over too. A read of it still has its answer.
    fn tidy_lost(&mut self, did: &mut Did, now: Instant) {
        for offer in self.lists.keys().filter(|o| self.current != Some(**o)) {
            let idle = self.lost.entry(*offer).or_insert(Some(now));
            if idle.take_if(|since| now >= *since + PASTE_IDLE).is_some() {
                did.edge.push(replaced(*offer));
            }
        }
    }

    /// Whether the host pastes folders. xrdp skips them, and what is in them, without a word; it is
    /// known by having neither locks nor huge files, which every Windows has that is still in use.
    fn takes_folders(&self) -> bool {
        self.has(Flags::CAN_LOCK_CLIPDATA) || self.has(Flags::HUGE_FILE_SUPPORT_ENABLED)
    }

    fn advertise(
        &mut self,
        cliprdr: &mut CliprdrClient,
        offers: &Offers<Reader>,
        offer: u64,
        did: &mut Did,
    ) -> bool {
        let Some(files) = offers.offers().iter().find(|o| o.id == offer) else {
            return false;
        };
        if !self.has(Flags::STREAM_FILECLIP_ENABLED) {
            return false;
        }
        let huge = self.has(Flags::HUGE_FILE_SUPPORT_ENABLED);
        let mut entries: Vec<Option<u32>> = Vec::new();
        let mut descriptors = Vec::new();
        let mut folders = std::collections::HashSet::new();
        let mut left: [(LeftWhy, Vec<u32>); 3] =
            [LeftWhy::Folders, LeftWhy::Names, LeftWhy::Size].map(|why| (why, Vec::new()));
        for (i, file) in (0u32..).zip(files.files.iter()) {
            let Some(path) = &file.there else {
                left[1].1.push(i);
                continue;
            };
            if !self.takes_folders() && (file.folder || path.contains('\\')) {
                left[0].1.push(i);
                continue;
            }
            if file.size >= HUGE && !huge {
                left[2].1.push(i);
                continue;
            }
            // Each folder before what is in it, those the offer only implies too.
            let parents = path.match_indices('\\').map(|(at, _)| &path[..at]);
            for folder in parents.chain(file.folder.then_some(&path[..])) {
                if folders.insert(folder.to_owned()) {
                    entries.push(None);
                    descriptors.push(
                        FileDescriptor::new(folder)
                            .with_attributes(ClipboardFileAttributes::DIRECTORY),
                    );
                }
            }
            if file.folder {
                continue;
            }
            let mut descriptor = FileDescriptor::new(&path[..])
                .with_attributes(ClipboardFileAttributes::NORMAL)
                .with_file_size(file.size);
            if let Some(time) = file.modified_at.and_then(filetime) {
                descriptor = descriptor.with_last_write_time(time);
            }
            entries.push(Some(i));
            descriptors.push(descriptor);
        }
        for (why, files) in left {
            if !files.is_empty() {
                did.edge.push(FromAdapter::OfferLeft { offer, files, why });
            }
        }
        if descriptors.is_empty() {
            return false;
        }
        let made = match cliprdr.initiate_file_copy(descriptors) {
            Ok(made) => Vec::from(made),
            Err(e) => {
                tracing::debug!(error = %e, "the clipboard's file list");
                return false;
            }
        };
        self.lists.insert(offer, entries.into());
        did.server.extend(made);
        // The host's copies can't be read from here on; IronRDP released their locks.
        for copied in std::mem::take(&mut self.copies) {
            if copied.current {
                did.edge.push(FromAdapter::FilesGone {
                    offer: copied.offer,
                });
            }
        }
        true
    }

    /// The host locked what is on its clipboard.
    pub fn locked(&mut self, cliprdr: &mut CliprdrClient, id: u32) {
        self.locks.retain(|l| l.0 != id);
        self.locks.push_back((id, self.current));
        while self.locks.len() > MAX_LOCKS {
            let Some((oldest, _)) = self.locks.pop_front() else {
                break;
            };
            // IronRDP keeps a copy of the file list for each lock: released as the host would.
            let unlock = ClipboardPdu::UnlockData(LockDataId(oldest));
            if let Ok(bytes) = ironrdp_core::encode_vec(&unlock) {
                let _ = cliprdr.process(&bytes);
            }
        }
    }

    pub fn unlocked(&mut self, id: u32, did: &mut Did) {
        self.locks.retain(|l| l.0 != id);
        self.tidy_lists(did);
    }

    /// The host asks for a file's size or bytes: answered now, or when the page sent them.
    pub fn requested(
        &mut self,
        cliprdr: &CliprdrClient,
        offers: &Offers<Reader>,
        r: &FileContentsRequest,
        did: &mut Did,
    ) {
        let locked = r.data_id.and_then(|id| {
            let lock = self.locks.iter().find(|l| l.0 == id)?;
            lock.1
        });
        let found = locked.or(self.current).and_then(|offer| {
            let index = usize::try_from(r.index).ok()?;
            let file = (*self.lists.get(&offer)?.get(index)?)?;
            Some((offer, file, offers.file(offer, file)?.size))
        });
        let Some((offer, file, size)) = found.filter(|_| self.policy.upload) else {
            return respond(cliprdr, FileContentsResponse::new_error(r.stream_id), did);
        };
        self.lost.remove(&offer);
        if r.flags.contains(FileContentsFlags::SIZE) {
            let size = FileContentsResponse::new_size_response(r.stream_id, size);
            return respond(cliprdr, size, did);
        }
        if self.requests.len() >= MAX_REQUESTS {
            return respond(cliprdr, FileContentsResponse::new_error(r.stream_id), did);
        }
        self.requests.push_back(Request {
            stream: r.stream_id,
            offer,
            file,
            offset: r.position,
            len: r.requested_size,
        });
    }

    /// Starts the host's requests there is room for: `backlog` bytes wait to be written to it.
    pub fn start(&mut self, offers: &mut Offers<Reader>, backlog: usize, now: Instant) {
        while let Some(next) = self.requests.front() {
            let len = next.len.min(offered::MAX_READ) as usize;
            let busy = backlog + self.answering.iter().map(|a| a.len).sum::<usize>();
            if busy > 0 && busy + len > ANSWERS {
                return;
            }
            let Some(r) = self.requests.pop_front() else {
                return;
            };
            let token = self.next_token;
            self.next_token += 1;
            self.answering.push_back(Answering {
                token,
                stream: r.stream,
                len,
                result: None,
            });
            offers.read(Reader::Clip(token), r.offer, r.file, r.offset, r.len, now);
        }
    }

    /// A read of an offer ended: the host's answer.
    pub fn read(
        &mut self,
        cliprdr: Option<&mut CliprdrClient>,
        token: u64,
        result: Result<Vec<u8>, ()>,
        did: &mut Did,
    ) {
        if let Some(a) = self.answering.iter_mut().find(|a| a.token == token) {
            a.len = result.as_ref().map_or(0, Vec::len);
            a.result = Some(result);
        }
        let Some(cliprdr) = cliprdr else {
            return;
        };
        // A host may use one stream id for several requests: their answers go in their order.
        let mut behind = std::collections::HashSet::new();
        self.answering.retain_mut(|a| {
            let Some(result) = a.result.take_if(|_| !behind.contains(&a.stream)) else {
                behind.insert(a.stream);
                return true;
            };
            let response = match result {
                Ok(data) => FileContentsResponse::new_data_response(a.stream, data),
                Err(()) => FileContentsResponse::new_error(a.stream),
            };
            respond(cliprdr, response, did);
            false
        });
    }

    // --- From the host ---------------------------------------------------------------------------

    /// Whether a list of files on the host's clipboard is to be asked for.
    pub fn takes_copies(&self) -> bool {
        self.policy.download
            && self.has(Flags::STREAM_FILECLIP_ENABLED)
            && self.copies.len() < MAX_COPIES
    }

    /// The host's clipboard changed: what was copied there before isn't on it.
    pub fn superseded(&mut self, did: &mut Did) {
        let mut ended = Vec::new();
        for copied in &mut self.copies {
            if std::mem::take(&mut copied.current) {
                did.edge.push(FromAdapter::FilesGone {
                    offer: copied.offer,
                });
            }
            // With no lock the host would answer from the new clipboard's files.
            if copied.lock.is_none() {
                ended.push(copied.offer);
            }
        }
        for offer in ended {
            self.drop_copy(offer, did);
        }
        self.current = None;
        self.tidy_lists(did);
    }

    /// The host's list of the files copied there, and the lock on them.
    pub fn copied(
        &mut self,
        list: Vec<FileDescriptor>,
        lock: Option<u32>,
        did: &mut Did,
        now: Instant,
    ) {
        // The same clipboard's list again takes the place of the one before.
        self.superseded_by_list(did);
        let total = list.len();
        let is_folder = |f: &FileDescriptor| {
            f.attributes
                .is_some_and(|a| a.contains(ClipboardFileAttributes::DIRECTORY))
        };
        let paths: Vec<(String, bool)> = list
            .iter()
            .take(MAX_FILES)
            .map(|f| {
                let name = f.name.replace('/', "_");
                let path = match &f.relative_path {
                    Some(parent) => format!("{}/{name}", parent.replace('\\', "/")),
                    None => name,
                };
                (path, is_folder(f))
            })
            .collect();
        let names = offered::there(paths.iter().map(|(path, folder)| (&path[..], *folder)));
        let files: Vec<Listed> = (0i32..)
            .zip(list)
            .zip(names)
            .filter_map(|((index, f), name)| {
                let folder = is_folder(&f);
                let file = CopiedFile {
                    path: name?.replace('\\', "/"),
                    folder,
                    size: f.file_size.filter(|_| !folder),
                    modified_at: f.last_write_time.and_then(unix),
                };
                Some(Listed { index, file })
            })
            .collect();
        if files.is_empty() {
            return;
        }
        let offer = self.next_copy;
        self.next_copy += 1;
        did.edge.push(FromAdapter::FilesCopied {
            offer,
            way: FileWay::Clipboard,
            files: files.iter().map(|l| l.file.clone()).collect(),
            left_out: u32::try_from(total - files.len()).unwrap_or(u32::MAX),
        });
        self.copies.push(Copied {
            offer,
            lock,
            files,
            current: true,
            used: now,
        });
    }

    fn superseded_by_list(&mut self, did: &mut Did) {
        let current = self.copies.iter_mut().filter(|c| c.current);
        for copied in current {
            copied.current = false;
            did.edge.push(FromAdapter::FilesGone {
                offer: copied.offer,
            });
        }
    }

    /// More files than are carried were copied there.
    pub fn too_many() -> FromAdapter {
        FromAdapter::FileNotice {
            path: String::new(),
            message: format!(
                "More than {MAX_FILES} files were copied on the remote computer. Copy fewer, or a ZIP file of them"
            ),
        }
    }

    /// IronRDP let go of these locks: this client's, for copies the host has replaced.
    pub fn released(&mut self, ids: &[u32], did: &mut Did) {
        let gone: Vec<u64> = self
            .copies
            .iter()
            .filter(|c| c.lock.is_some_and(|id| ids.contains(&id)))
            .map(|c| c.offer)
            .collect();
        for offer in gone {
            if self.copies.iter().any(|c| c.offer == offer && c.current) {
                did.edge.push(FromAdapter::FilesGone { offer });
            }
            self.drop_copy(offer, did);
        }
    }

    /// The edge reads nothing more of `offer`.
    pub fn copied_end(&mut self, offer: u64, did: &mut Did) {
        if self.copies.iter().any(|c| c.offer == offer && !c.current) {
            self.drop_copy(offer, did);
        }
    }

    /// Copy `offer` can be read no more: its downloads fail.
    fn drop_copy(&mut self, offer: u64, did: &mut Did) {
        let reading = self.downloads.iter().filter(|(_, d)| d.copied == offer);
        for transfer in reading.map(|(t, _)| *t).collect::<Vec<_>>() {
            self.fail(transfer, &gone(), did);
        }
        self.copies.retain(|c| c.offer != offer);
    }

    /// The downloads that ended since the last call.
    pub fn ends(&mut self) -> Vec<Ending> {
        std::mem::take(&mut self.ends)
    }

    /// Download `transfer` ends.
    fn end(&mut self, transfer: u64, outcome: &'static str) -> Option<Download> {
        let d = self.downloads.remove(&transfer)?;
        self.asked.retain(|_, a| a.transfer != transfer);
        self.ends.push(Ending {
            path: d.path.clone(),
            bytes: d.given,
            outcome,
        });
        Some(d)
    }

    fn fail(&mut self, transfer: u64, e: &JobError, did: &mut Did) {
        let Some(d) = self.end(transfer, "failed") else {
            return;
        };
        let ids = d.opening.iter().map(|o| o.0);
        for id in ids.chain(d.pieces.iter().map(|p| p.id)) {
            did.edge.push(FromAdapter::File {
                id,
                answer: Err(e.clone()),
            });
        }
    }

    /// Whether `step` of `transfer` is for the clipboard.
    pub fn is_ours(&self, transfer: u64, step: &FileStep) -> bool {
        match step {
            FileStep::Get {
                from: FileSource::Copied { offer, .. },
                ..
            } => *offer < self.next_copy,
            _ => self.downloads.contains_key(&transfer),
        }
    }

    /// A step of a download.
    pub fn step(
        &mut self,
        cliprdr: Option<&mut CliprdrClient>,
        (id, transfer): (u64, u64),
        step: FileStep,
        did: &mut Did,
        now: Instant,
    ) {
        let read = !self.downloads.is_empty();
        let answer = match step {
            FileStep::Get {
                from: FileSource::Copied { offer, file },
                offset,
                max,
            } => match self.get(transfer, (offer, file), (id, offset, max), now) {
                Ok(()) => self.open(transfer),
                Err(e) => Some(Err(e)),
            },
            FileStep::Read => self.more(transfer, id),
            FileStep::Finish => match self.end(transfer, "done") {
                Some(d) => {
                    let whole = d.size == Some(d.given);
                    Some(Ok(FileAnswer::Done {
                        path: d.path,
                        size: d.given,
                        sha256: d.hash.filter(|_| whole).map(|h| h.finalize().into()),
                    }))
                }
                None => Some(Err(ended())),
            },
            FileStep::Cancel => {
                self.end(transfer, "cancelled");
                (id != 0).then_some(Ok(FileAnswer::Cancelled))
            }
            _ => Some(Err(error(
                JobErrorCode::Unsupported,
                "the remote clipboard's files can only be read",
            ))),
        };
        if read || !self.downloads.is_empty() {
            self.read_at = Some(now);
            self.tell(did);
        }
        if let Some(answer) = answer {
            did.edge.push(FromAdapter::File { id, answer });
        }
        if let Some(cliprdr) = cliprdr {
            self.pull(cliprdr, did, now);
        }
    }

    fn get(
        &mut self,
        transfer: u64,
        (offer, file): (u64, u32),
        opening: (u64, u64, Option<u64>),
        now: Instant,
    ) -> Result<(), JobError> {
        let copied = self.copies.iter_mut().find(|c| c.offer == offer);
        let copied = copied.ok_or_else(gone)?;
        let listed = usize::try_from(file).ok().and_then(|i| copied.files.get(i));
        let listed = listed.filter(|l| !l.file.folder).ok_or_else(gone)?;
        copied.used = now;
        self.asked.retain(|_, a| a.transfer != transfer);
        self.downloads.insert(
            transfer,
            Download {
                copied: offer,
                lock: copied.lock,
                index: listed.index,
                path: listed.file.path.clone(),
                modified_at: listed.file.modified_at,
                size: listed.file.size,
                opening: Some(opening),
                next: opening.1,
                pieces: VecDeque::new(),
                hash: (opening.1 == 0).then(Sha256::new),
                given: 0,
            },
        );
        Ok(())
    }

    /// Answers a `Get` whose file's size is known.
    fn open(&mut self, transfer: u64) -> Option<Result<FileAnswer, JobError>> {
        let huge = self.has(Flags::HUGE_FILE_SUPPORT_ENABLED);
        let d = self.downloads.get_mut(&transfer)?;
        let size = d.size?;
        let (_, offset, max) = d.opening.take()?;
        let refused = if max.is_some_and(|max| size > max) {
            let max = max.unwrap_or_default();
            let words = format!("{} is {size} bytes, over the limit of {max}", d.path);
            Some(error(JobErrorCode::OutOfBounds, words))
        } else if offset > size {
            let words = format!("{} is {size} bytes, and ends before {offset}", d.path);
            Some(error(JobErrorCode::OutOfBounds, words))
        } else if size >= HUGE && !huge {
            let words = "the remote clipboard gives files below 4 GB alone";
            Some(error(JobErrorCode::Unsupported, words))
        } else {
            None
        };
        if let Some(e) = refused {
            self.downloads.remove(&transfer);
            return Some(Err(e));
        }
        Some(Ok(FileAnswer::Opened {
            path: d.path.clone(),
            size: Some(size),
            modified_at: d.modified_at,
            replaces: false,
        }))
    }

    /// Room for one more piece: answered now only when it can't be read.
    fn more(&mut self, transfer: u64, id: u64) -> Option<Result<FileAnswer, JobError>> {
        let Some(d) = self.downloads.get_mut(&transfer) else {
            return Some(Err(ended()));
        };
        if d.pieces.len() >= FILE_WINDOW {
            return Some(Err(error(
                JobErrorCode::Internal,
                "more reads at once than the window allows",
            )));
        }
        let left = d.size.unwrap_or_default().saturating_sub(d.next);
        let len = left.min(FILE_PIECE as u64) as usize;
        d.pieces.push_back(Piece {
            id,
            offset: d.next,
            len,
            data: Vec::new(),
            asked: false,
        });
        d.next += len as u64;
        None
    }

    /// Gives the edge the pieces that are whole, in order, and asks the host for the others, the
    /// window's count at once.
    fn pull(&mut self, cliprdr: &mut CliprdrClient, did: &mut Did, now: Instant) {
        for d in self.downloads.values_mut() {
            while let Some(p) = d.pieces.pop_front_if(|p| p.data.len() == p.len) {
                if let Some(hash) = &mut d.hash {
                    hash.update(&p.data);
                }
                d.given += p.data.len() as u64;
                did.edge.push(FromAdapter::File {
                    id: p.id,
                    answer: Ok(FileAnswer::Data(p.data)),
                });
            }
        }
        // The pieces nearest to being given first, whichever download's.
        let mut asks: Vec<(usize, u64, Option<Range>)> = Vec::new();
        for (&transfer, d) in &mut self.downloads {
            if d.size.is_none() && !self.asked.values().any(|a| a.transfer == transfer) {
                asks.push((0, transfer, None));
            }
            for (i, p) in d.pieces.iter().enumerate() {
                let have = p.data.len();
                // One past the file's end is empty, and waits for the pieces before it alone.
                if p.asked || have == p.len {
                    continue;
                }
                asks.push((i, transfer, Some((p.offset + have as u64, p.len - have))));
            }
        }
        asks.sort_unstable();
        for (_, transfer, range) in asks {
            if self.asked.len() >= self.window.size {
                return;
            }
            if !self.ask(cliprdr, transfer, range, did, now) {
                let refused = "the remote computer's clipboard gives no more of this file";
                self.fail(
                    transfer,
                    &error(JobErrorCode::TargetUnavailable, refused),
                    did,
                );
            }
        }
    }

    /// Asks the host for a range of a download's file, or for its size.
    fn ask(
        &mut self,
        cliprdr: &mut CliprdrClient,
        transfer: u64,
        range: Option<Range>,
        did: &mut Did,
        now: Instant,
    ) -> bool {
        // Failed by an ask before, in the same round.
        let Some(d) = self.downloads.get_mut(&transfer) else {
            return true;
        };
        let stream_id = self.next_stream;
        self.next_stream = self.next_stream.wrapping_add(1);
        let (position, len) = range.unwrap_or((0, 8));
        let request = FileContentsRequest {
            stream_id,
            index: d.index,
            flags: match range {
                Some(_) => FileContentsFlags::RANGE,
                None => FileContentsFlags::SIZE,
            },
            position,
            requested_size: len as u32,
            data_id: d.lock,
        };
        // Without huge files the protocol's offsets go to 4 GiB, and IronRDP's to 2 GiB: it is
        // given one it takes, so that it knows the answer, and the host the real one.
        let huge = self
            .caps
            .is_some_and(|caps| caps.contains(Flags::HUGE_FILE_SUPPORT_ENABLED));
        let made = if position >= IRONRDP_HUGE && !huge {
            let known = FileContentsRequest {
                position: position - IRONRDP_HUGE,
                ..request.clone()
            };
            cliprdr
                .request_file_contents(known)
                .map(|_| vec![message(ClipboardPdu::FileContentsRequest(request))])
        } else {
            cliprdr.request_file_contents(request).map(Vec::from)
        };
        match made {
            Ok(messages) => did.server.extend(messages),
            Err(e) => {
                tracing::debug!(error = %e, "a request for a copied file's bytes");
                return false;
            }
        }
        if let Some((offset, _)) = range
            && let Some(p) = d
                .pieces
                .iter_mut()
                .find(|p| p.offset + p.data.len() as u64 == offset && !p.asked)
        {
            p.asked = true;
        }
        self.asked.insert(
            stream_id,
            Asked {
                transfer,
                range,
                at: now,
            },
        );
        if let Some(copied) = self.copies.iter_mut().find(|c| c.offer == d.copied) {
            copied.used = now;
        }
        true
    }

    /// The host's answer to request `stream`: `None` for a failed one.
    pub fn answered(
        &mut self,
        cliprdr: &mut CliprdrClient,
        stream: u32,
        data: Option<Vec<u8>>,
        did: &mut Did,
        now: Instant,
    ) {
        // One to a request of a download that ended, or that only used a lock.
        let Some(asked) = self.asked.remove(&stream) else {
            return;
        };
        let transfer = asked.transfer;
        let Some(d) = self.downloads.get_mut(&transfer) else {
            return;
        };
        let refused = match (asked.range, data) {
            (_, None) => Some(error(
                JobErrorCode::TargetUnavailable,
                format!("the remote computer didn't give {}", d.path),
            )),
            (None, Some(data)) => match <[u8; 8]>::try_from(&data[..]) {
                Ok(size) => {
                    d.size = Some(u64::from_le_bytes(size));
                    None
                }
                Err(_) => Some(error(
                    JobErrorCode::TargetUnavailable,
                    format!("the remote computer didn't say how long {} is", d.path),
                )),
            },
            // The host may give less than was asked for, and the rest when asked again; nothing
            // at all is a file that got shorter.
            (Some((_, most)), Some(data)) if data.is_empty() || data.len() > most => Some(error(
                JobErrorCode::PreconditionFailed,
                format!("{} changed while it was read", d.path),
            )),
            (Some((offset, _)), Some(data)) => {
                self.window.answered(asked.at, now);
                let piece = d
                    .pieces
                    .iter_mut()
                    .find(|p| p.asked && p.offset + p.data.len() as u64 == offset);
                if let Some(p) = piece {
                    if p.data.is_empty() {
                        p.data = data;
                    } else {
                        p.data.extend_from_slice(&data);
                    }
                    p.asked = p.data.len() == p.len;
                }
                None
            }
        };
        if let Some(e) = refused {
            self.fail(transfer, &e, did);
        } else if asked.range.is_none() {
            let id = d.opening.map(|o| o.0);
            if let Some((id, answer)) = id.zip(self.open(transfer)) {
                did.edge.push(FromAdapter::File { id, answer });
            }
        }
        self.pull(cliprdr, did, now);
    }

    // --- Timers ----------------------------------------------------------------------------------

    /// When [`Self::tick`] has something to do, if ever.
    pub fn deadline(&self) -> Option<Instant> {
        if !self.any() {
            return None;
        }
        let opening = self.told.is_none().then(|| self.started + READY_BY);
        let timing = !self.asked.is_empty()
            || self.copies.iter().any(|c| !c.current)
            || (self.lists.keys())
                .any(|o| self.current != Some(*o) && self.lost.get(o) != Some(&None));
        let ticking = timing.then(|| self.ticked + TICK);
        let read = self.read_at.filter(|_| self.downloads.is_empty());
        let free = read.map(|at| at + BETWEEN);
        opening.into_iter().chain(ticking).chain(free).min()
    }

    /// The timers: a host that opens no channel, one that stopped answering, and the locks.
    pub fn tick(&mut self, cliprdr: Option<&mut CliprdrClient>, did: &mut Did, now: Instant) {
        if self.told.is_none() && now >= self.started + READY_BY {
            self.told = Some((false, false));
            did.edge.push(FromAdapter::FilesReady {
                way: FileWay::Clipboard,
                upload: false,
                download: false,
                why: Some("host_refuses".to_owned()),
            });
        }
        if now < self.ticked + TICK {
            return;
        }
        self.ticked = now;
        self.tidy_lost(did, now);
        let Some(cliprdr) = cliprdr.filter(|c| c.is_ready()) else {
            return;
        };
        // A download that waits for its reader (paused, or a slow link) uses its lock: a file's
        // size, whose answer nobody waits for.
        for copied in &mut self.copies {
            let (Some(_), false) = (copied.lock, copied.current) else {
                continue;
            };
            let Some(d) = self.downloads.values().find(|d| d.copied == copied.offer) else {
                continue;
            };
            if now < copied.used + LOCK_USE {
                continue;
            }
            copied.used = now;
            let stream_id = self.next_stream;
            self.next_stream = self.next_stream.wrapping_add(1);
            did.queue(
                cliprdr.request_file_contents(FileContentsRequest {
                    stream_id,
                    index: d.index,
                    flags: FileContentsFlags::SIZE,
                    position: 0,
                    requested_size: 8,
                    data_id: copied.lock,
                }),
                "a lock's use",
            );
        }
        did.queue(cliprdr.drive_timeouts(), "the clipboard's locks");
    }
}

/// What the person hears when `what` has to wait for a download.
pub fn waits_notice(what: &str) -> FromAdapter {
    FromAdapter::FileNotice {
        path: String::new(),
        message: format!(
            "Files are being downloaded from the remote clipboard, so {what} on it once that is \
             over. Cancel the download to put something else there now"
        ),
    }
}

/// Something else took `offer`'s place on the host's clipboard.
fn replaced(offer: u64) -> FromAdapter {
    FromAdapter::OfferLeft {
        offer,
        files: Vec::new(),
        why: LeftWhy::Replaced,
    }
}

fn ended() -> JobError {
    error(JobErrorCode::NotFound, "the transfer has ended")
}

fn respond(cliprdr: &CliprdrClient, response: FileContentsResponse<'static>, did: &mut Did) {
    did.queue(
        cliprdr.submit_file_contents(response),
        "the clipboard's file answer",
    );
}

/// Unix seconds as a FILETIME: 100 ns since 1601.
fn filetime(unix: i64) -> Option<u64> {
    let seconds = u64::try_from(unix.checked_add(EPOCH)?).ok()?;
    seconds.checked_mul(10_000_000)
}

fn unix(filetime: u64) -> Option<i64> {
    let seconds = i64::try_from(filetime / 10_000_000).ok()?;
    (filetime != 0).then(|| seconds - EPOCH)
}

#[cfg(test)]
#[path = "clip_files_tests.rs"]
mod tests;
