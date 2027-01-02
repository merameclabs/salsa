//! The RDP drive: a drive named Salsa on the remote computer (`\\tsclient\Salsa`), through RDPDR's
//! file system redirection (MS-RDPEFS) and `ironrdp-rdpdr`. It is backed by no disk.
//!
//! - **What it lists:** the files and folders the person offered in this session, read-only, and
//!   what the remote wrote to it. A read of an offered file is asked of the page
//!   ([`super::offered`]) and answered when its bytes come; nothing else waits for it.
//! - **What is written to it** goes to the page as a download ([`super::drive_file`] holds the
//!   window in between). A file is shown to the person once its last writer closed it, a moment
//!   later so that a program's own renames are over, or while it is written when it is longer
//!   than is held. A write past the window waits for the person's reader, for at most
//!   [`TAKE_TIMEOUT`]; then it fails there, so that no program hangs for good. Windows' writes
//!   overtake each other, and one may be a whole file ([`super::drive_large`]): what can't go in
//!   yet waits, up to [`MAX_WAITING_BYTES`] of all files together.
//! - **What works:** copies (Explorer, `copy`, `robocopy`, PowerShell, `cp`), saving from a
//!   program, also by a temporary file renamed over the old one, folders, renames and deletes of
//!   what the remote made. While a file is held whole (up to [`super::drive_file::WINDOW`]) it
//!   can be written in any order, written again (a new version goes to the person) and read back.
//! - **What is refused**, with an error there and a notice in the page: writing again what the
//!   person already took of a longer file, and a file left off before its end. Changing,
//!   renaming or deleting what the person offered is refused there alone ("access denied").
//!   Named streams, security descriptors and FSCTLs don't exist here.
//! - **The host's bytes are not trusted:** every table here has a bound, a PDU that can't be read
//!   fails its own request ([`DriveChannel`]), and no name or length is used unchecked.
//! - **No other device** is announced: no printer, port or smart card. With sound and no drive the
//!   session keeps the no-op backend it had ([`super::connect::connector`]).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ops::Bound;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ironrdp_core::{AsAny, impl_as_any};
use ironrdp_pdu::gcc::ChannelName;
use ironrdp_pdu::{PduError, PduResult};
use ironrdp_rdpdr::pdu::RdpdrPdu;
use ironrdp_rdpdr::pdu::efs::{
    Boolean, Characteristics, ClientDriveLockControlResponse,
    ClientDriveNotifyChangeDirectoryResponse, ClientDriveQueryDirectoryResponse,
    ClientDriveQueryInformationResponse, ClientDriveQueryVolumeInformationResponse,
    ClientDriveSetInformationResponse, CreateDisposition, CreateOptions, DesiredAccess,
    DeviceCloseResponse, DeviceControlRequest, DeviceControlResponse, DeviceCreateRequest,
    DeviceCreateResponse, DeviceFlushBuffersResponse, DeviceIoRequest, DeviceIoResponse,
    DeviceReadRequest, DeviceReadResponse, DeviceWriteRequest, DeviceWriteResponse,
    FileAttributeTagInformation, FileAttributes, FileBasicInformation,
    FileBothDirectoryInformation, FileDirectoryInformation, FileFsAttributeInformation,
    FileFsDeviceInformation, FileFsFullSizeInformation, FileFsSizeInformation,
    FileFsVolumeInformation, FileFullDirectoryInformation, FileInformationClass,
    FileInformationClassLevel, FileNamesInformation, FileStandardInformation,
    FileStreamInformation, FileSystemAttributes, FileSystemInformationClass,
    FileSystemInformationClassLevel, Information, NtStatus, ServerDeviceAnnounceResponse,
    ServerDriveIoRequest, ServerDriveQueryDirectoryRequest, ServerDriveSetInformationRequest,
};
use ironrdp_rdpdr::pdu::esc::{ScardCall, ScardIoCtlCode};
use ironrdp_rdpdr::{Rdpdr, RdpdrBackend};
use ironrdp_svc::{CompressionCondition, SvcClientProcessor, SvcMessage, SvcProcessor};
use salsa_ipc::{
    CopiedFile, FILE_PIECE, FileAnswer, FileSource, FileStep, FileWay, FilesPolicy, FromAdapter,
    JobError, JobErrorCode, OfferedFile,
};
use sha2::{Digest as _, Sha256};

use super::clip_files::Ending;
use super::drive_file::{Fit, Held, MAX_WRITE, WINDOW};
use super::drive_large::{End, Large, Part};
use super::drive_names::{MAX_DEPTH, MAX_PATH, is_scratch, key, matches, parts, units};
use crate::recorder::lock;

/// The drive's name, as the host shows it: MS-RDPEFS takes seven characters.
pub const NAME: &str = "Salsa";
/// Its device id, the only one.
const DEVICE: u32 = 1;
/// The first offer id of what is written to the drive: the clipboard's are below it
/// ([`super::offered`]).
pub const FIRST_OFFER: u64 = 1 << 48;

/// After its last writer closed it, how long a file waits before the person is told of it:
/// programs rename or delete what they just wrote.
const SETTLE: Duration = Duration::from_secs(1);
/// A file still being written is shown from this much, before its writer has to wait.
const SHOW: u64 = WINDOW * 3 / 4;
/// How long a write waits for the person to take the bytes before it.
pub const TAKE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// How long the host may leave the drive unopened, once somebody is signed in there, before the
/// page is told that it refuses it.
pub const READY_TIMEOUT: Duration = Duration::from_secs(30);

/// The most held of all written files together, beside those the person is reading now.
const HELD_MAX: u64 = 4 * WINDOW;
/// The most files and folders in the drive.
const MAX_NODES: usize = 32_768;
/// The most written files at once, and opens.
const MAX_WRITTEN: usize = 4096;
const MAX_HANDLES: usize = 2048;
/// The most requests that wait at once, and the bytes of the writes among them: Windows has eight
/// writes of 1 MiB out for a file, and copies eight files at a time (`robocopy /MT`).
const MAX_WAITING: usize = 512;
const MAX_WAITING_BYTES: usize = 64 * 1024 * 1024;
/// How far past the bytes that came without a gap a write may begin: Windows' writes overtake each
/// other by the window and the eight it has out.
const MAX_AHEAD: u64 = 16 * 1024 * 1024;
/// How long writes wait for one missing before them, once nothing more comes.
pub const GAP_TIMEOUT: Duration = Duration::from_secs(60);
/// The most bytes of reads' answers on their way to the host at once, beside a single read's.
const READS_MAX: u64 = 8 * 1024 * 1024;
/// The largest read answered: [`super::offered`]'s most.
pub const MAX_READ: u32 = 4 * 1024 * 1024;
/// The largest RDPDR message put together: a write of [`MAX_WRITE`], and its header. A longer
/// write is taken in parts ([`DriveChannel::begin_large`]), and any other request refused.
pub const MAX_MESSAGE: usize = MAX_WRITE + 56;

/// Statuses `ironrdp-rdpdr` has no name for.
const INVALID_INFO_CLASS: u32 = 0xC000_0003;
const TOO_MANY_OPENED_FILES: u32 = 0xC000_011F;
const NOTIFY_ENUM_DIR: u32 = 0x0000_010C;
/// `FileNetworkOpenInformation`'s class.
const NETWORK_OPEN: u32 = 34;

/// The drive's size and free space, in [`CLUSTER`]s: room for anything.
const CLUSTERS: i64 = 1 << 38;
const SECTOR: u32 = 512;
const SECTORS: u32 = 8;
const CLUSTER: i64 = (SECTOR * SECTORS) as i64;

/// What the channel heard, for [`Drive::heard`].
#[derive(Debug)]
pub enum Heard {
    /// The host (re)starts device redirection: nothing of before is open.
    Reset,
    /// Its answer to the drive.
    Announced(NtStatus),
    Irp(ServerDriveIoRequest),
    /// Some of a write too long to be put together.
    Part(Part),
}

type Inbox = Arc<Mutex<Vec<Heard>>>;

/// RDPDR's backend: it only notes what it heard.
#[derive(Debug)]
struct Backend {
    heard: Inbox,
}

impl_as_any!(Backend);

impl RdpdrBackend for Backend {
    fn reset(&mut self) -> PduResult<()> {
        let mut heard = lock(&self.heard);
        heard.clear();
        heard.push(Heard::Reset);
        Ok(())
    }

    fn remove_drive(&mut self, _: u32) -> PduResult<Vec<SvcMessage>> {
        Ok(Vec::new())
    }

    fn handle_server_device_announce_response(
        &mut self,
        pdu: ServerDeviceAnnounceResponse,
    ) -> PduResult<()> {
        if pdu.device_id == DEVICE {
            lock(&self.heard).push(Heard::Announced(pdu.result_code));
        }
        Ok(())
    }

    fn handle_scard_call(
        &mut self,
        _: DeviceControlRequest<ScardIoCtlCode>,
        _: ScardCall,
    ) -> PduResult<Vec<SvcMessage>> {
        Ok(Vec::new())
    }

    fn handle_drive_io_request(&mut self, irp: ServerDriveIoRequest) -> PduResult<Vec<SvcMessage>> {
        lock(&self.heard).push(Heard::Irp(irp));
        Ok(Vec::new())
    }
}

/// The RDPDR channel of a session with a drive: `ironrdp-rdpdr`'s, but a message it can't read
/// fails the one request it was, not the session.
#[derive(Debug)]
pub struct DriveChannel {
    inner: Rdpdr,
    heard: Inbox,
    /// The write too large to put together that is arriving.
    large: Option<Large>,
}

impl AsAny for DriveChannel {
    fn as_any(&self) -> &dyn core::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn core::any::Any {
        self
    }
}

impl DriveChannel {
    /// Takes a message too large to put together by its first chunk: false when it isn't a write.
    pub fn begin_large(&mut self, chunk: &[u8]) -> bool {
        let Some((large, parts)) = Large::begin(chunk, REQUEST, DEVICE) else {
            self.large = None;
            return false;
        };
        self.large = Some(large);
        self.parts(parts);
        true
    }

    /// The next chunk of a message too large to put together.
    pub fn go_on_large(&mut self, chunk: &[u8]) {
        if let Some(large) = &mut self.large {
            let parts = large.go_on(chunk);
            self.parts(parts);
        }
    }

    fn parts(&mut self, parts: Vec<Part>) {
        if parts.last().is_some_and(|p| p.end != End::More) {
            self.large = None;
        }
        lock(&self.heard).extend(parts.into_iter().map(Heard::Part));
    }
}

impl SvcProcessor for DriveChannel {
    fn channel_name(&self) -> ChannelName {
        self.inner.channel_name()
    }

    fn compression_condition(&self) -> CompressionCondition {
        self.inner.compression_condition()
    }

    fn start(&mut self) -> PduResult<Vec<SvcMessage>> {
        self.inner.start()
    }

    fn process(&mut self, payload: &[u8]) -> PduResult<Vec<SvcMessage>> {
        let payload = trimmed(payload);
        let answers = self.inner.process(payload).or_else(|e| {
            tracing::debug!(error = %e, bytes = payload.len(), "an RDPDR message that can't be read");
            Ok::<_, PduError>(refuse(payload).into_iter().collect())
        })?;
        Ok(answers.into_iter().map(named).collect())
    }
}

/// RDPSND's channel in a session that has a drive and no sound: Windows says nothing on RDPDR
/// unless the client offers RDPSND too (MS-RDPEFS Appendix A<1>). Nothing the host says on it is
/// read or answered, and the login still asks for no sound.
#[derive(Debug)]
pub struct NoSound;

impl_as_any!(NoSound);

impl SvcProcessor for NoSound {
    fn channel_name(&self) -> ChannelName {
        ironrdp_rdpsnd::client::Rdpsnd::NAME
    }

    fn compression_condition(&self) -> CompressionCondition {
        CompressionCondition::Never
    }

    fn process(&mut self, _payload: &[u8]) -> PduResult<Vec<SvcMessage>> {
        Ok(Vec::new())
    }
}

impl SvcClientProcessor for NoSound {}

/// The device list that names the drive goes as [`announcement`], and every other message as it is.
fn named(message: SvcMessage) -> SvcMessage {
    match message.encode_unframed_pdu() {
        Ok(bytes) if bytes.starts_with(&DEVICE_LIST) => SvcMessage::from(announcement()),
        _ => message,
    }
}

/// RDPDR_CTYP_CORE and PAKID_CORE_DEVICELIST_ANNOUNCE.
const DEVICE_LIST: [u8; 4] = [0x72, 0x44, 0x41, 0x44];

/// The device list: the drive, its whole name in 8-bit characters. `ironrdp-rdpdr` sends the name
/// in UTF-16, and Windows Server 2025 then calls the drive `S`, as far as the first zero.
fn announcement() -> Vec<u8> {
    const FILE_SYSTEM: u32 = 8;
    const COUNT: u32 = 1;
    let mut name = NAME.as_bytes().to_vec();
    name.push(0);
    let mut dos_name = name.clone();
    dos_name.resize(8, 0);
    let mut list = DEVICE_LIST.to_vec();
    for field in [COUNT, FILE_SYSTEM, DEVICE] {
        list.extend_from_slice(&field.to_le_bytes());
    }
    list.extend_from_slice(&dos_name);
    list.extend_from_slice(&(name.len() as u32).to_le_bytes());
    list.extend_from_slice(&name);
    list
}

impl SvcClientProcessor for DriveChannel {}

/// A flush has no body of its own, and a host may pad it: the crate reads none.
fn trimmed(payload: &[u8]) -> &[u8] {
    const FLUSH: [u8; 4] = 9u32.to_le_bytes();
    match payload.get(..24) {
        Some(header) if header.starts_with(&REQUEST) && header[16..20] == FLUSH => header,
        _ => payload,
    }
}

/// RDPDR_CTYP_CORE and PAKID_CORE_DEVICE_IOREQUEST; then come the device, the file and the
/// request's own id.
const REQUEST: [u8; 4] = [0x72, 0x44, 0x52, 0x49];

/// The refusal of the request whose first bytes are `payload`, when it is one for the drive.
pub fn refuse(payload: &[u8]) -> Option<SvcMessage> {
    if payload.get(..4)? != REQUEST || *payload.get(4..8)? != DEVICE.to_le_bytes() {
        return None;
    }
    let completion = u32::from_le_bytes(payload.get(12..16)?.try_into().ok()?);
    Some(failure(completion, NtStatus::INVALID_PARAMETER))
}

/// A completion with no output for a request of any kind, in the longest form an answer needs.
fn failure(completion: u32, status: NtStatus) -> SvcMessage {
    // RDPDR_CTYP_CORE and PAKID_CORE_DEVICE_IOCOMPLETION.
    let mut answer = vec![0x72, 0x44, 0x43, 0x49];
    for field in [DEVICE, completion, status.into()] {
        answer.extend_from_slice(&field.to_le_bytes());
    }
    answer.extend_from_slice(&[0; 5]);
    SvcMessage::from(answer)
}

/// A read of an offered file, for [`super::offered`]: answered with [`Drive::read_done`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    /// The request's id, the reader's token.
    pub read: u32,
    pub offer: u64,
    pub file: u32,
    pub offset: u64,
    pub len: u32,
}

/// What the drive decided.
#[derive(Debug, Default)]
pub struct Did {
    /// For the host, on the RDPDR channel.
    pub server: Vec<SvcMessage>,
    pub edge: Vec<FromAdapter>,
    pub asks: Vec<Ask>,
    /// Reads whose answer nobody waits for any more.
    pub forget: Vec<u32>,
    /// The person's downloads that ended.
    pub ends: Vec<Ending>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Folder {
        /// The remote made it; else it holds what the person offered.
        theirs: bool,
    },
    Offered {
        offer: u64,
        file: u32,
        size: u64,
    },
    /// By its offer's id.
    Written(u64),
}

#[derive(Debug, Clone)]
struct Node {
    name: String,
    parent: u32,
    kind: Kind,
    /// Windows times.
    created: i64,
    modified: i64,
    accessed: i64,
    /// Read-only, hidden, system and archive, as the host set them.
    attributes: u32,
}

/// The drive's root, which is always there.
const ROOT: u32 = 0;

/// The drive's files and folders, by id, and by folder and name.
#[derive(Debug)]
struct Tree {
    nodes: HashMap<u32, Node>,
    names: BTreeMap<(u32, String), u32>,
    next: u32,
}

impl Tree {
    fn new() -> Self {
        let now = filetime(SystemTime::now());
        let root = Node {
            name: String::new(),
            parent: ROOT,
            kind: Kind::Folder { theirs: false },
            created: now,
            modified: now,
            accessed: now,
            attributes: 0,
        };
        Self {
            nodes: HashMap::from([(ROOT, root)]),
            names: BTreeMap::new(),
            next: ROOT + 1,
        }
    }

    fn child(&self, folder: u32, name: &str) -> Option<u32> {
        self.names.get(&(folder, key(name))).copied()
    }

    fn children(&self, folder: u32) -> impl Iterator<Item = u32> + '_ {
        self.names
            .range((folder, String::new())..)
            .take_while(move |((f, _), _)| *f == folder)
            .map(|(_, id)| *id)
    }

    /// The first child of `folder` whose [`key`] comes after `after`, and its key.
    fn child_after(&self, folder: u32, after: Option<&str>) -> Option<(&str, u32)> {
        let from = match after {
            Some(name) => Bound::Excluded((folder, name.to_owned())),
            None => Bound::Included((folder, String::new())),
        };
        let ((of, name), id) = self.names.range((from, Bound::Unbounded)).next()?;
        (*of == folder).then_some((name, *id))
    }

    /// How deep `id` is, and its path's [`units`].
    fn place(&self, mut id: u32) -> (usize, usize) {
        let (mut depth, mut length) = (0, 0);
        while id != ROOT
            && let Some(node) = self.nodes.get(&id)
        {
            depth += 1;
            length += units(&node.name);
            id = node.parent;
        }
        (depth, length)
    }

    /// How much deeper than `id` what it holds goes, and the most [`units`] of a path below it.
    fn reach(&self, id: u32) -> (usize, usize) {
        let (mut deepest, mut longest) = (0, 0);
        let mut folders = vec![(id, 0, 0)];
        while let Some((folder, depth, length)) = folders.pop() {
            for child in self.children(folder) {
                let (depth, length) = (depth + 1, length + units(&self.nodes[&child].name));
                deepest = deepest.max(depth);
                longest = longest.max(length);
                if self.is_folder(child) {
                    folders.push((child, depth, length));
                }
            }
        }
        (deepest, longest)
    }

    fn is_folder(&self, id: u32) -> bool {
        matches!(
            self.nodes.get(&id),
            Some(Node {
                kind: Kind::Folder { .. },
                ..
            })
        )
    }

    /// The node at a path's parts.
    fn find(&self, parts: &[&str]) -> Option<u32> {
        parts
            .iter()
            .try_fold(ROOT, |folder, name| self.child(folder, name))
    }

    /// Adds a node, when there is room for one. The name is free.
    fn add(&mut self, parent: u32, name: &str, kind: Kind, modified: i64) -> Option<u32> {
        if self.nodes.len() >= MAX_NODES {
            return None;
        }
        let id = self.next;
        self.next = self.next.checked_add(1)?;
        self.names.insert((parent, key(name)), id);
        self.nodes.insert(
            id,
            Node {
                name: name.to_owned(),
                parent,
                kind,
                created: modified,
                modified,
                accessed: modified,
                attributes: 0,
            },
        );
        Some(id)
    }

    fn remove(&mut self, id: u32) -> Option<Node> {
        if id == ROOT {
            return None;
        }
        let node = self.nodes.remove(&id)?;
        self.names.remove(&(node.parent, key(&node.name)));
        Some(node)
    }

    /// Whether `id` is `folder` or in it, at any depth.
    fn within(&self, mut id: u32, folder: u32) -> bool {
        loop {
            if id == folder {
                return true;
            }
            match self.nodes.get(&id) {
                Some(node) if id != ROOT => id = node.parent,
                _ => return false,
            }
        }
    }

    /// The path from the root, with `/` between its parts.
    fn path(&self, mut id: u32) -> String {
        let mut parts = Vec::new();
        while id != ROOT
            && let Some(node) = self.nodes.get(&id)
        {
            parts.push(node.name.as_str());
            id = node.parent;
        }
        parts.reverse();
        parts.join("/")
    }
}

/// A directory listing in progress on a handle.
#[derive(Debug)]
struct Listing {
    /// How many of the names `..` and `.` were given, then the key of the last child that was.
    dots: u8,
    last: Option<String>,
    pattern: String,
}

/// An open file or folder.
#[derive(Debug)]
struct Handle {
    node: u32,
    /// What it was opened as, which outlives the node.
    kind: Kind,
    writes: bool,
    delete: bool,
    listing: Option<Listing>,
}

/// A read that isn't answered yet.
#[derive(Debug)]
struct Read {
    irp: DeviceIoRequest,
    kind: Kind,
    offset: u64,
    len: u32,
    started: bool,
}

/// A write that waits for room.
#[derive(Debug)]
struct Waiting {
    /// The request it answers, and with what length: none for a part of a long write but its last.
    answer: Option<(DeviceIoRequest, usize)>,
    offset: u64,
    data: Vec<u8>,
    since: Instant,
}

/// The person's reader of a written file.
#[derive(Debug)]
struct Reader {
    transfer: u64,
    at: u64,
    /// The steps that wait for bytes.
    reads: VecDeque<u64>,
}

/// A file the remote wrote, or writes.
#[derive(Debug)]
struct Written {
    /// Its path, as the person is told it.
    path: String,
    /// Its node, until it is deleted there or a new version takes its place.
    node: Option<u32>,
    held: Held,
    /// The opens that may write.
    writers: u32,
    /// Its last writer closed it, and all of it came.
    done: bool,
    /// When it was closed or renamed last.
    settled: Instant,
    /// The person was told of it.
    shown: bool,
    waiting: VecDeque<Waiting>,
    /// When a write to it last came.
    wrote: Instant,
    /// When the person last took some of it.
    moved: Option<Instant>,
    reader: Option<Reader>,
    /// It can't go on: why.
    failed: Option<String>,
    /// Over the bytes below `hashed`, which went in order.
    hash: Sha256,
    hashed: u64,
}

impl Written {
    fn new(node: u32, path: String, held: Held, now: Instant) -> Self {
        Self {
            path,
            node: Some(node),
            held,
            writers: 0,
            done: false,
            settled: now,
            shown: false,
            waiting: VecDeque::new(),
            wrote: now,
            moved: None,
            reader: None,
            failed: None,
            hash: Sha256::new(),
            hashed: 0,
        }
    }

    /// The person took none of it, and isn't about to.
    fn untouched(&self) -> bool {
        self.reader.is_none() && self.held.taken() == 0
    }

    /// When it is to be shown, if time alone is missing.
    fn show_at(&self) -> Option<Instant> {
        let waits = self.done && !self.shown && self.failed.is_none() && !is_scratch(&self.path);
        waits.then(|| self.settled + SETTLE)
    }

    /// When its first waiting write has waited long enough.
    fn give_up_at(&self) -> Option<Instant> {
        let since = self.waiting.front()?.since;
        if self.gap() {
            return Some(self.wrote + GAP_TIMEOUT);
        }
        Some(self.moved.map_or(since, |m| m.max(since)) + TAKE_TIMEOUT)
    }
}

impl Written {
    /// What it waits for is a write that hasn't come, and not the person.
    fn gap(&self) -> bool {
        let next = self.held.in_order().max(self.held.taken());
        !self.waiting.is_empty() && self.waiting.iter().all(|w| w.offset > next)
    }

    /// Whether a write that waits is further past the bytes that came without a gap, the waiting
    /// ones included, than writes overtake each other.
    fn astray(&self) -> bool {
        let mut waiting: Vec<(u64, u64)> = self
            .waiting
            .iter()
            .map(|w| (w.offset, w.offset.saturating_add(w.data.len() as u64)))
            .collect();
        waiting.sort_unstable();
        let mut reach = self.held.in_order().max(self.held.taken());
        for (start, end) in waiting {
            if start <= reach {
                reach = reach.max(end);
            } else if start - reach > MAX_AHEAD {
                return true;
            }
        }
        false
    }
}

/// A session's drive.
#[derive(Debug)]
pub struct Drive {
    policy: FilesPolicy,
    heard: Inbox,
    tree: Tree,
    handles: HashMap<u32, Handle>,
    next_handle: u32,
    written: BTreeMap<u64, Written>,
    next_offer: u64,
    /// The long write that is arriving: where in the file it begins, and whether it still can go in.
    arriving: Option<(u64, Result<(), NtStatus>)>,
    /// The person's transfers, by their id: the offer each reads.
    transfers: HashMap<u64, u64>,
    /// The host's reads that aren't answered, by their request's id.
    reads: HashMap<u32, Read>,
    /// Those of them not started, in the order they came ([`Self::start`]).
    queued: VecDeque<u32>,
    /// The folders watched for changes: the request, and below the folder too.
    watches: Vec<(DeviceIoRequest, bool)>,
    /// What the page was last told of the drive: none before the host said anything.
    ready: Option<Result<(), &'static str>>,
    /// When a host that said nothing is taken to refuse it: none while nobody is signed in.
    ready_by: Option<Instant>,
    serial: u32,
    did: Did,
}

impl Drive {
    /// A session's drive, none when the target's `files` setting allows no direction.
    pub fn new(policy: FilesPolicy) -> Option<Self> {
        (policy.upload || policy.download).then(|| Self {
            policy,
            heard: Inbox::default(),
            tree: Tree::new(),
            handles: HashMap::new(),
            next_handle: 1,
            written: BTreeMap::new(),
            next_offer: FIRST_OFFER,
            arriving: None,
            transfers: HashMap::new(),
            reads: HashMap::new(),
            queued: VecDeque::new(),
            watches: Vec::new(),
            ready: None,
            ready_by: None,
            serial: 0x5A15_A000,
            did: Did::default(),
        })
    }

    /// Somebody is signed in on the remote computer, which opens the drive now if it ever does
    /// (its policy may turn drives off: "Do not allow drive redirection").
    pub fn signed_in(&mut self, now: Instant) {
        if self.ready.is_none() {
            self.ready_by.get_or_insert(now + READY_TIMEOUT);
        }
    }

    /// The channel to attach to a connection, the first or a reconnect's.
    pub fn channel(&self, computer_name: String) -> DriveChannel {
        let backend = Backend {
            heard: self.heard.clone(),
        };
        DriveChannel {
            inner: Rdpdr::new(Box::new(backend), computer_name)
                .with_drives(Some(vec![(DEVICE, NAME.to_owned())])),
            heard: self.heard.clone(),
            large: None,
        }
    }

    /// Serves what the channel heard.
    pub fn heard(&mut self, now: Instant) -> Did {
        let heard = std::mem::take(&mut *lock(&self.heard));
        for heard in heard {
            match heard {
                Heard::Reset => self.reset(),
                Heard::Announced(status) => self.announced(status),
                Heard::Irp(irp) => self.irp(irp, now),
                Heard::Part(part) => self.part(part, now),
            }
        }
        std::mem::take(&mut self.did)
    }

    /// The connection to the host is being made again: what it had open is gone, and nothing it
    /// asked is answered.
    pub fn reconnected(&mut self) -> Did {
        lock(&self.heard).clear();
        self.reset();
        self.did.server.clear();
        std::mem::take(&mut self.did)
    }

    /// The host starts again: its opens and requests are gone.
    fn reset(&mut self) {
        self.queued.clear();
        self.arriving = None;
        self.did.forget.extend(self.reads.drain().map(|(id, _)| id));
        self.watches.clear();
        self.handles.clear();
        for offer in self.offers() {
            if let Some(w) = self.written.get_mut(&offer) {
                w.waiting.clear();
                w.writers = 0;
                if !w.done {
                    self.fail(
                        offer,
                        "the connection to the remote computer broke off",
                        true,
                    );
                    self.forget_failed(offer);
                }
            }
        }
    }

    fn announced(&mut self, status: NtStatus) {
        self.ready_by = None;
        let ready = if status == NtStatus::SUCCESS {
            Ok(())
        } else {
            Err(HOST_REFUSES)
        };
        self.set_ready(ready);
    }

    fn set_ready(&mut self, ready: Result<(), &'static str>) {
        if self.ready == Some(ready) {
            return;
        }
        tracing::info!(ready = ready.is_ok(), "rdp drive");
        self.did.edge.push(FromAdapter::FilesReady {
            way: FileWay::Drive,
            upload: ready.is_ok() && self.policy.upload,
            download: ready.is_ok() && self.policy.download,
            why: ready.err().map(str::to_owned),
        });
        self.ready = Some(ready);
    }

    fn offers(&self) -> Vec<u64> {
        self.written.keys().copied().collect()
    }

    // --- What the person offers ---

    /// The person offers files: their names as Windows takes them, `\` or `/` between a path's
    /// parts, and an empty path for one it can't take.
    /// One of the same path as an earlier offer's takes its place.
    pub fn offered(&mut self, offer: u64, files: &[OfferedFile]) -> Did {
        if self.policy.upload {
            for (file, f) in files.iter().enumerate() {
                let kind = Kind::Offered {
                    offer,
                    file: u32::try_from(file).unwrap_or(u32::MAX),
                    size: f.size,
                };
                let at = f.modified_at.map_or_else(SystemTime::now, |s| {
                    UNIX_EPOCH + Duration::from_secs(u64::try_from(s).unwrap_or(0).min(1 << 36))
                });
                if self.offer(f, kind, filetime(at)).is_none() {
                    tracing::info!(offer, file, "an offered file the drive has no room for");
                }
            }
        }
        std::mem::take(&mut self.did)
    }

    fn offer(&mut self, f: &OfferedFile, kind: Kind, modified: i64) -> Option<()> {
        let mut parts: Vec<&str> = f
            .path
            .split(['/', '\\'])
            .filter(|p| !p.is_empty())
            .collect();
        let last = if f.folder { None } else { Some(parts.pop()?) };
        let mut folder = ROOT;
        for name in parts {
            folder = match self.tree.child(folder, name) {
                Some(id) if self.tree.is_folder(id) => id,
                taken => {
                    let name = if taken.is_some() {
                        self.free_name(folder, name)
                    } else {
                        name.to_owned()
                    };
                    let kind = Kind::Folder { theirs: false };
                    let id = self.tree.add(folder, &name, kind, modified)?;
                    self.changed(folder);
                    id
                }
            };
        }
        let Some(name) = last else { return Some(()) };
        let name = match self.tree.child(folder, name) {
            Some(id) if matches!(self.tree.nodes[&id].kind, Kind::Offered { .. }) => {
                self.tree.remove(id);
                name.to_owned()
            }
            Some(_) => self.free_name(folder, name),
            None => name.to_owned(),
        };
        self.tree.add(folder, &name, kind, modified)?;
        self.changed(folder);
        Some(())
    }

    /// `name`, numbered as Windows numbers a copy, so that it is free in `folder`.
    fn free_name(&self, folder: u32, name: &str) -> String {
        let (stem, extension) = match name.rfind('.') {
            Some(at) if at > 0 => name.split_at(at),
            _ => (name, ""),
        };
        (2..)
            .map(|n| format!("{stem} ({n}){extension}"))
            .find(|n| self.tree.child(folder, n).is_none())
            .expect("a name is free: there are at most MAX_NODES")
    }

    /// An offer is over: its files leave the drive, and the folders that held nothing else.
    pub fn withdrawn(&mut self, offer: u64) -> Did {
        let gone: Vec<u32> = self
            .tree
            .nodes
            .iter()
            .filter(|(_, n)| matches!(n.kind, Kind::Offered { offer: o, .. } if o == offer))
            .map(|(id, _)| *id)
            .collect();
        for id in gone {
            let Some(node) = self.tree.remove(id) else {
                continue;
            };
            let mut folder = node.parent;
            self.changed(folder);
            while folder != ROOT
                && self.tree.children(folder).next().is_none()
                && matches!(
                    self.tree.nodes.get(&folder),
                    Some(Node {
                        kind: Kind::Folder { theirs: false },
                        ..
                    })
                )
                && let Some(node) = self.tree.remove(folder)
            {
                folder = node.parent;
                self.changed(folder);
            }
        }
        std::mem::take(&mut self.did)
    }

    /// The bytes of a read asked for earlier ([`Ask`]), or that they won't come.
    pub fn read_done(&mut self, read: u32, bytes: Option<Vec<u8>>) -> Did {
        if let Some(Read { irp, .. }) = self.reads.remove(&read) {
            match bytes {
                Some(bytes) => self.answer_read(irp, NtStatus::SUCCESS, bytes),
                None => self.answer_read(irp, NtStatus::CANCELLED, Vec::new()),
            }
        }
        std::mem::take(&mut self.did)
    }

    /// Starts the host's reads that wait, as far as the answers it hasn't taken yet (`backlog`
    /// bytes on the channel) and those on their way leave room: a host that asks and doesn't
    /// listen fills nothing here. After everything else the drive does.
    pub fn start(&mut self, backlog: usize) -> Did {
        let mut out = backlog as u64
            + self
                .reads
                .values()
                .filter(|r| r.started)
                .map(|r| u64::from(r.len))
                .sum::<u64>();
        while let Some(read) = self.queued.front().copied() {
            let Some(r) = self.reads.get_mut(&read) else {
                self.queued.pop_front();
                continue;
            };
            if out > 0 && out + u64::from(r.len) > READS_MAX {
                break;
            }
            self.queued.pop_front();
            out += u64::from(r.len);
            match r.kind {
                Kind::Offered { offer, file, .. } => {
                    r.started = true;
                    self.did.asks.push(Ask {
                        read,
                        offer,
                        file,
                        offset: r.offset,
                        len: r.len,
                    });
                }
                kind => {
                    let bytes = match kind {
                        Kind::Written(offer) => self.written.get(&offer),
                        _ => None,
                    }
                    .and_then(|w| w.held.read_back(r.offset, r.len as usize));
                    let Some(Read { irp, .. }) = self.reads.remove(&read) else {
                        continue;
                    };
                    match bytes {
                        Some(bytes) => self.answer_read(irp, NtStatus::SUCCESS, bytes),
                        None => self.answer_read(irp, NtStatus::ACCESS_DENIED, Vec::new()),
                    }
                }
            }
        }
        std::mem::take(&mut self.did)
    }

    // --- What the person takes ---

    /// A step of a person's transfer: `None` when it isn't the drive's.
    pub fn step(&mut self, id: u64, transfer: u64, step: &FileStep, now: Instant) -> Option<Did> {
        if let FileStep::Get {
            from: FileSource::Copied { offer, file },
            offset,
            max,
        } = step
        {
            if *offer < FIRST_OFFER {
                return None;
            }
            let opened = self.open_reader(*offer, *file, *offset, *max, transfer);
            self.answer(id, opened);
            return Some(std::mem::take(&mut self.did));
        }
        let offer = *self.transfers.get(&transfer)?;
        match step {
            FileStep::Read => {
                match self
                    .written
                    .get_mut(&offer)
                    .and_then(|w| w.reader.as_mut())
                    .filter(|r| r.transfer == transfer)
                {
                    Some(reader) => {
                        reader.reads.push_back(id);
                        self.serve(offer, now);
                    }
                    None => self.answer(id, Err(gone())),
                }
            }
            FileStep::Finish => {
                let done = match self.written.get(&offer) {
                    Some(w) if w.done && w.held.taken() == w.held.size() => Ok(FileAnswer::Done {
                        path: w.path.clone(),
                        size: w.held.size(),
                        sha256: (w.hashed == w.held.size())
                            .then(|| w.hash.clone().finalize().into()),
                    }),
                    Some(_) => Err(error(
                        JobErrorCode::PreconditionFailed,
                        "the file isn't at its end",
                    )),
                    None => Err(gone()),
                };
                let outcome = if done.is_ok() { "done" } else { "failed" };
                self.answer(id, done);
                self.close_reader(transfer, outcome);
            }
            FileStep::Cancel => {
                self.close_reader(transfer, "cancelled");
                if id != 0 {
                    self.answer(id, Ok(FileAnswer::Cancelled));
                }
            }
            _ => self.answer(
                id,
                Err(error(
                    JobErrorCode::PreconditionFailed,
                    "not a step of a download from the drive",
                )),
            ),
        }
        Some(std::mem::take(&mut self.did))
    }

    fn open_reader(
        &mut self,
        offer: u64,
        file: u32,
        offset: u64,
        max: Option<u64>,
        transfer: u64,
    ) -> Result<FileAnswer, JobError> {
        let w = self
            .written
            .get_mut(&offer)
            .filter(|_| file == 0)
            .ok_or_else(gone)?;
        if let Some(why) = &w.failed {
            return Err(error(JobErrorCode::NotFound, why.clone()));
        }
        let size = w.done.then(|| w.held.size());
        if let (Some(max), Some(size)) = (max, size)
            && size > max
        {
            return Err(error(
                JobErrorCode::OutOfBounds,
                format!("{} is {size} bytes, over the limit of {max}", w.path),
            ));
        }
        // Where it was left, or anywhere in what is still held.
        let held = offset == w.held.taken()
            || (offset < w.held.taken() && w.held.read_back(offset, 1).is_some());
        if !held {
            return Err(error(
                JobErrorCode::OutOfBounds,
                "that part of the file was already sent, and isn't kept",
            ));
        }
        // A reader that is there has gone: its connection broke.
        let before = w.reader.replace(Reader {
            transfer,
            at: offset,
            reads: VecDeque::new(),
        });
        let modified_at = w
            .node
            .and_then(|n| self.tree.nodes.get(&n))
            .map(|n| unix(n.modified));
        let opened = FileAnswer::Opened {
            path: w.path.clone(),
            size,
            modified_at,
            replaces: false,
        };
        if let Some(before) = before {
            self.did.ends.push(Ending {
                path: w.path.clone(),
                bytes: before.at,
                outcome: "cancelled",
            });
            self.transfers.remove(&before.transfer);
            for id in before.reads {
                self.answer(id, Err(gone()));
            }
        }
        self.transfers.insert(transfer, offer);
        Ok(opened)
    }

    /// The person's reader is gone, and with it a file that only it kept.
    fn close_reader(&mut self, transfer: u64, outcome: &'static str) {
        let Some(offer) = self.transfers.remove(&transfer) else {
            return;
        };
        let Some(w) = self.written.get_mut(&offer) else {
            return;
        };
        if w.reader.as_ref().is_some_and(|r| r.transfer == transfer) {
            let reader = w.reader.take();
            self.did.ends.extend(reader.iter().map(|r| Ending {
                path: w.path.clone(),
                bytes: r.at,
                outcome: if w.failed.is_some() {
                    "failed"
                } else {
                    outcome
                },
            }));
            for id in reader.into_iter().flat_map(|r| r.reads) {
                self.answer(id, Err(gone()));
            }
        }
        let w = &self.written[&offer];
        if w.reader.is_none() && (w.node.is_none() || w.failed.is_some()) {
            self.forget_failed(offer);
            self.drop_detached(offer);
        }
        self.serve_all();
    }

    /// The person doesn't want it: what writes it fails there, and one that is whole leaves the
    /// drive, which the page says, unless the person has it.
    pub fn declined(&mut self, offer: u64) -> Did {
        if let Some(w) = self.written.get_mut(&offer) {
            if w.done && w.held.taken() == w.held.size() {
                w.held.clear();
            } else if w.done {
                let path = w.path.clone();
                self.fail(offer, "it left the drive before it was downloaded", false);
                self.notice(path, "it left the drive before it was downloaded");
                self.leave(offer);
                self.drop_detached(offer);
            } else {
                self.fail(offer, "it was declined", false);
            }
            self.serve_all();
        }
        std::mem::take(&mut self.did)
    }

    /// Gives the reader of `offer` what came in order, and lets writes in where it made room.
    fn serve(&mut self, offer: u64, now: Instant) {
        let mut took = false;
        while let Some(w) = self.written.get_mut(&offer)
            && let Some(reader) = &mut w.reader
            && let Some(&id) = reader.reads.front()
        {
            let answer = match w.held.read_in_order(reader.at, FILE_PIECE) {
                _ if w.failed.is_some() => Err(error(
                    JobErrorCode::TargetUnavailable,
                    w.failed.clone().unwrap_or_default(),
                )),
                None => Err(gone()),
                Some(data) if !data.is_empty() => {
                    if w.hashed == reader.at {
                        w.hash.update(&data);
                        w.hashed += data.len() as u64;
                    }
                    reader.at += data.len() as u64;
                    w.held.take(reader.at);
                    w.moved = Some(now);
                    took = true;
                    Ok(FileAnswer::Data(data))
                }
                Some(end) if w.done => Ok(FileAnswer::Data(end)),
                // The host hasn't written it yet.
                Some(_) => break,
            };
            reader.reads.pop_front();
            self.answer(id, answer);
            if took {
                self.let_in(offer);
            }
        }
        if took {
            self.serve_all();
        }
    }

    /// Lets the waiting writes of every file in where there is room now.
    fn serve_all(&mut self) {
        let waiting: Vec<u64> = self
            .written
            .iter()
            .filter(|(_, w)| !w.waiting.is_empty())
            .map(|(offer, _)| *offer)
            .collect();
        for offer in waiting {
            self.let_in(offer);
        }
    }

    fn answer(&mut self, id: u64, answer: Result<FileAnswer, JobError>) {
        self.did.edge.push(FromAdapter::File { id, answer });
    }

    // --- The files written ---

    /// Tells the person of a file, or of its new name or length.
    fn show(&mut self, offer: u64) {
        let Some(w) = self.written.get_mut(&offer) else {
            return;
        };
        w.shown = true;
        // A length the program set is the file's, until it says otherwise: one no page can count is
        // none.
        let size = (w.done || w.held.size() > w.held.in_order())
            .then(|| w.held.size())
            .filter(|size| *size < 1 << 53);
        let file = CopiedFile {
            path: w.path.clone(),
            folder: false,
            size,
            modified_at: w
                .node
                .and_then(|n| self.tree.nodes.get(&n))
                .map(|n| unix(n.modified)),
        };
        self.did.edge.push(FromAdapter::FilesCopied {
            offer,
            way: FileWay::Drive,
            files: vec![file],
            left_out: 0,
        });
    }

    fn notice(&mut self, path: String, message: &str) {
        self.did.edge.push(FromAdapter::FileNotice {
            path,
            message: message.to_owned(),
        });
    }

    /// The file can't go on: what waits on it fails, there and here.
    fn fail(&mut self, offer: u64, why: &str, tell: bool) {
        let Some(w) = self.written.get_mut(&offer) else {
            return;
        };
        if w.failed.is_some() {
            return;
        }
        tracing::debug!(offer, why, "a file written to the drive failed");
        w.failed = Some(why.to_owned());
        w.held = Held::default();
        let waiting = std::mem::take(&mut w.waiting);
        let reads = w
            .reader
            .as_mut()
            .map(|r| std::mem::take(&mut r.reads))
            .unwrap_or_default();
        let (path, shown) = (w.path.clone(), w.shown);
        for (irp, _) in waiting.into_iter().filter_map(|w| w.answer) {
            self.answer_write(irp, NtStatus::CANCELLED, 0);
        }
        for id in reads {
            self.answer(id, Err(error(JobErrorCode::TargetUnavailable, why)));
        }
        if shown {
            self.did.edge.push(FromAdapter::FilesGone { offer });
        }
        if tell && !is_scratch(&path) {
            self.notice(path, why);
        }
    }

    /// A failed file nobody has open any more leaves the drive.
    fn forget_failed(&mut self, offer: u64) {
        let Some(w) = self.written.get_mut(&offer) else {
            return;
        };
        if w.failed.is_none() || w.writers > 0 {
            return;
        }
        if let Some(node) = w.node.take()
            && let Some(node) = self.tree.remove(node)
        {
            self.changed(node.parent);
        }
        self.drop_detached(offer);
    }

    /// Drops a file that isn't in the drive any more, unless the person is reading it.
    fn drop_detached(&mut self, offer: u64) {
        if let Some(w) = self.written.get(&offer)
            && w.node.is_none()
            && w.reader.is_none()
        {
            if w.shown && w.failed.is_none() {
                self.did.edge.push(FromAdapter::FilesGone { offer });
            }
            self.written.remove(&offer);
        }
    }

    /// A new file at `node`, holding `held`.
    fn add_written(&mut self, node: u32, held: Held, now: Instant) -> Option<u64> {
        if self.written.len() >= MAX_WRITTEN {
            // The oldest the person took whole makes room.
            let old = self
                .written
                .iter()
                .find(|(_, w)| w.done && w.reader.is_none() && w.held.taken() == w.held.size())
                .map(|(offer, _)| *offer)?;
            self.leave(old);
            self.drop_detached(old);
        }
        let offer = self.next_offer;
        self.next_offer += 1;
        let path = self.tree.path(node);
        self.written
            .insert(offer, Written::new(node, path, held, now));
        if let Some(node) = self.tree.nodes.get_mut(&node) {
            node.kind = Kind::Written(offer);
        }
        Some(offer)
    }

    /// Takes a file out of the drive's tree: only the person's reader keeps it now.
    fn leave(&mut self, offer: u64) {
        if let Some(w) = self.written.get_mut(&offer)
            && let Some(node) = w.node.take()
            && let Some(node) = self.tree.remove(node)
        {
            self.changed(node.parent);
        }
    }

    /// The offer a write to `offer`'s file goes to. One that was whole is written again: as
    /// itself while the person took none of it, else as a new version, when it is still held.
    fn writable(&mut self, offer: u64, now: Instant) -> Result<u64, NtStatus> {
        let w = self
            .written
            .get_mut(&offer)
            .ok_or(NtStatus::INVALID_HANDLE)?;
        if w.failed.is_some() {
            return Err(NtStatus::CANCELLED);
        }
        if !w.done {
            return Ok(offer);
        }
        let Some(node) = w.node else {
            return Err(NtStatus::DELETE_PENDING);
        };
        if w.untouched() {
            w.done = false;
            return Ok(offer);
        }
        let Some(held) = w.held.again() else {
            let path = w.path.clone();
            self.notice(path, REWRITTEN);
            return Err(NtStatus::NOT_SUPPORTED);
        };
        self.version(offer, node, held, now)
    }

    /// A new version of `offer`'s file, in its place in the drive.
    fn version(
        &mut self,
        offer: u64,
        node: u32,
        held: Held,
        now: Instant,
    ) -> Result<u64, NtStatus> {
        let writers = self.written.get(&offer).map_or(0, |w| w.writers);
        let new = self
            .add_written(node, held, now)
            .ok_or(NtStatus::INSUFFICIENT_RESOURCES)?;
        for handle in self.handles.values_mut() {
            if handle.kind == Kind::Written(offer) {
                handle.kind = Kind::Written(new);
            }
        }
        if let Some(w) = self.written.get_mut(&new) {
            w.writers = writers;
        }
        if let Some(w) = self.written.get_mut(&offer) {
            w.node = None;
            w.writers = 0;
        }
        self.drop_detached(offer);
        Ok(new)
    }

    /// Whether `offer` may hold `len` more bytes, others letting go of what the person took.
    /// A file that is being read always may: its reader makes room.
    fn room(&mut self, offer: u64, len: usize) -> bool {
        let over = |written: &BTreeMap<u64, Written>| {
            written
                .values()
                .filter(|w| w.reader.is_none())
                .map(|w| w.held.bytes())
                .sum::<u64>()
                + len as u64
                > HELD_MAX
        };
        if self.written.get(&offer).is_none_or(|w| w.reader.is_some()) || !over(&self.written) {
            return true;
        }
        for w in self.written.values_mut() {
            if w.done && w.reader.is_none() && w.held.taken() == w.held.size() {
                w.held.clear();
            }
        }
        !over(&self.written)
    }

    fn write(&mut self, r: DeviceWriteRequest, now: Instant) {
        let (irp, length) = (r.device_io_request, r.write_data.len());
        // FILE_WRITE_TO_END_OF_FILE.
        let offset = if r.offset == u64::MAX {
            self.end_of(&irp)
        } else {
            r.offset
        };
        if let Err(status) = self.put(&irp, offset, r.write_data, Some(length), now) {
            self.answer_write(irp, status, 0);
        }
    }

    /// Some of a long write: answered with its end, and refused then if any of it was.
    fn part(&mut self, part: Part, now: Instant) {
        if part.at == 0 {
            let start = if part.offset == u64::MAX {
                self.end_of(&part.irp)
            } else {
                part.offset
            };
            self.arriving = Some((start, Ok(())));
        }
        let Some((start, mut status)) = self.arriving.take() else {
            return;
        };
        let length = part.at as usize + part.data.len();
        if status.is_ok() {
            status = match (part.end, start.checked_add(part.at)) {
                (End::Broken, _) | (_, None) => {
                    self.refuse_write(&part.irp, BROKEN_OFF);
                    Err(NtStatus::INVALID_PARAMETER)
                }
                (end, Some(offset)) => {
                    let answer = (end == End::Whole).then_some(length);
                    self.put(&part.irp, offset, part.data, answer, now)
                }
            };
        }
        match (part.end, status) {
            (End::More, status) => self.arriving = Some((start, status)),
            (_, Err(status)) => self.answer_write(part.irp, status, 0),
            // Answered once it is in.
            (_, Ok(())) => {}
        }
    }

    /// The file `irp` may write.
    fn written_by(&self, irp: &DeviceIoRequest) -> Option<u64> {
        match self.handles.get(&irp.file_id) {
            Some(&Handle {
                kind: Kind::Written(offer),
                writes: true,
                ..
            }) => Some(offer),
            _ => None,
        }
    }

    fn end_of(&self, irp: &DeviceIoRequest) -> u64 {
        self.written_by(irp)
            .and_then(|offer| self.written.get(&offer))
            .map_or(0, |w| {
                let waiting = w.waiting.iter().map(|w| w.offset + w.data.len() as u64);
                waiting.fold(w.held.size(), u64::max)
            })
    }

    /// A write that isn't taken leaves its file without those bytes: it isn't one to offer.
    fn refuse_write(&mut self, irp: &DeviceIoRequest, why: &str) {
        if let Some(offer) = self.written_by(irp)
            && self.written.get(&offer).is_some_and(|w| !w.done)
        {
            self.fail(offer, why, true);
        }
    }

    /// Takes bytes written at `offset`, now or when there is room. With `answer` the request is
    /// answered with that length once they are in; a refusal is the caller's to answer.
    fn put(
        &mut self,
        irp: &DeviceIoRequest,
        offset: u64,
        data: Vec<u8>,
        answer: Option<usize>,
        now: Instant,
    ) -> Result<(), NtStatus> {
        let offer = self.written_by(irp).ok_or(NtStatus::ACCESS_DENIED)?;
        let answer = answer.map(|length| (irp.clone(), length));
        if data.is_empty() {
            if let Some((irp, length)) = answer {
                self.answer_write(irp, NtStatus::SUCCESS, length);
            }
            return Ok(());
        }
        let offer = self.writable(offer, now)?;
        if data.len() > MAX_WRITE || offset.checked_add(data.len() as u64).is_none() {
            self.refuse_write(irp, TOO_MUCH);
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let (waiting, bytes) = self.waiting();
        if waiting >= MAX_WAITING || bytes + data.len() > MAX_WAITING_BYTES {
            self.refuse_write(irp, TOO_MUCH);
            return Err(NtStatus::INSUFFICIENT_RESOURCES);
        }
        let w = self
            .written
            .get_mut(&offer)
            .ok_or(NtStatus::INVALID_HANDLE)?;
        w.wrote = now;
        w.waiting.push_back(Waiting {
            answer,
            offset,
            data,
            since: now,
        });
        self.let_in(offer);
        self.serve(offer, now);
        Ok(())
    }

    /// The writes that wait, and their bytes.
    fn waiting(&self) -> (usize, usize) {
        self.written
            .values()
            .flat_map(|w| &w.waiting)
            .fold((0, 0), |(n, b), w| (n + 1, b + w.data.len()))
    }

    /// Writes what waits of `offer` and fits now.
    fn let_in(&mut self, offer: u64) {
        loop {
            let Some(w) = self.written.get(&offer) else {
                return;
            };
            // The first that fits, or never will.
            let Some((at, fit)) = w
                .waiting
                .iter()
                .enumerate()
                .map(|(i, x)| (i, w.held.fit(x.offset, x.data.len())))
                .find(|(_, fit)| *fit != Fit::Later)
            else {
                break;
            };
            match fit {
                Fit::Taken => return self.fail(offer, REWRITTEN, true),
                Fit::TooFar => return self.fail(offer, OUT_OF_ORDER, true),
                _ => {}
            }
            let len = w.waiting[at].data.len();
            if !self.room(offer, len) {
                break;
            }
            let Some(w) = self.written.get_mut(&offer) else {
                return;
            };
            let Some(write) = w.waiting.remove(at) else {
                return;
            };
            w.held.write(write.offset, &write.data);
            let node = w.node;
            if let Some((irp, length)) = write.answer {
                self.answer_write(irp, NtStatus::SUCCESS, length);
            }
            self.touch(node);
        }
        if self.written.get(&offer).is_some_and(Written::astray) {
            return self.fail(offer, OUT_OF_ORDER, true);
        }
        // Long enough that its writer would soon wait: the person is told now.
        if let Some(w) = self.written.get(&offer)
            && !w.shown
            && !w.done
            && (w.held.in_order() >= SHOW || !w.waiting.is_empty())
        {
            self.show(offer);
        }
    }

    fn touch(&mut self, node: Option<u32>) {
        if let Some(node) = node.and_then(|n| self.tree.nodes.get_mut(&n)) {
            node.modified = filetime(SystemTime::now());
        }
    }

    /// The last open that wrote `offer` closed it.
    fn written_closed(&mut self, offer: u64, now: Instant) {
        let Some(w) = self.written.get_mut(&offer) else {
            return;
        };
        if w.done || w.failed.is_some() {
            self.forget_failed(offer);
            return;
        }
        if !w.waiting.is_empty() || !w.held.finish() {
            self.fail(offer, BROKEN_OFF, true);
            self.forget_failed(offer);
            return;
        }
        w.done = true;
        w.settled = now;
        if w.shown {
            // Its length is known now.
            self.show(offer);
        }
        self.serve(offer, now);
    }

    fn delete(&mut self, node: u32) {
        let Some(kind) = self.tree.nodes.get(&node).map(|n| n.kind) else {
            return;
        };
        match kind {
            Kind::Offered { .. } => {}
            Kind::Folder { .. } => {
                if self.tree.children(node).next().is_none()
                    && let Some(node) = self.tree.remove(node)
                {
                    self.changed(node.parent);
                }
            }
            Kind::Written(offer) => {
                if self.written.get(&offer).is_some_and(|w| !w.done) {
                    self.fail(offer, "it was deleted there before it was whole", false);
                }
                self.leave(offer);
                self.drop_detached(offer);
            }
        }
    }

    // --- Time ---

    /// When [`Self::tick`] is due next.
    pub fn deadline(&self) -> Option<Instant> {
        self.written
            .values()
            .flat_map(|w| [w.show_at(), w.give_up_at()])
            .chain([self.ready_by])
            .flatten()
            .min()
    }

    pub fn tick(&mut self, now: Instant) -> Did {
        if self.ready_by.is_some_and(|at| at <= now) {
            self.ready_by = None;
            self.set_ready(Err(HOST_REFUSES));
        }
        for offer in self.offers() {
            let Some(w) = self.written.get(&offer) else {
                continue;
            };
            if w.show_at().is_some_and(|at| at <= now) {
                self.show(offer);
            } else if w.give_up_at().is_some_and(|at| at <= now) {
                let why = match w.gap() {
                    true => OUT_OF_ORDER,
                    false => "nobody saved it in time",
                };
                self.fail(offer, why, true);
            }
        }
        std::mem::take(&mut self.did)
    }

    // --- The host's requests ---

    fn irp(&mut self, irp: ServerDriveIoRequest, now: Instant) {
        use ServerDriveIoRequest as Irp;
        match irp {
            Irp::ServerCreateDriveRequest(r) => self.create(r, now),
            Irp::DeviceCloseRequest(r) => self.close(r.device_io_request, now),
            Irp::DeviceReadRequest(r) => self.read(&r),
            Irp::DeviceWriteRequest(r) => self.write(r, now),
            Irp::DeviceFlushBuffersRequest(r) => {
                let device_io_reply = reply(r.device_io_request, NtStatus::SUCCESS);
                self.send(DeviceFlushBuffersResponse {
                    device_io_response: device_io_reply,
                });
            }
            Irp::ServerDriveQueryInformationRequest(r) => {
                let (status, buffer) =
                    match self.query(r.device_io_request.file_id, r.file_info_class_lvl) {
                        Ok(info) => (NtStatus::SUCCESS, Some(info)),
                        Err(status) => (status, None),
                    };
                self.send(ClientDriveQueryInformationResponse {
                    device_io_response: reply(r.device_io_request, status),
                    buffer,
                });
            }
            Irp::ServerDriveSetInformationRequest(r) => {
                let status = self
                    .set(r.device_io_request.file_id, &r, now)
                    .err()
                    .unwrap_or(NtStatus::SUCCESS);
                match ClientDriveSetInformationResponse::new(&r, status) {
                    Ok(answer) => self.send(answer),
                    Err(e) => tracing::debug!(error = %e, "answering a drive request"),
                }
            }
            Irp::ServerDriveQueryDirectoryRequest(r) => self.list(r),
            Irp::ServerDriveNotifyChangeDirectoryRequest(r) => {
                let irp = r.device_io_request;
                let folder = self
                    .handles
                    .get(&irp.file_id)
                    .is_some_and(|h| matches!(h.kind, Kind::Folder { .. }));
                if !folder {
                    self.answer_watch(irp, NtStatus::INVALID_PARAMETER);
                } else if self.watches.len() >= MAX_WAITING {
                    self.answer_watch(irp, NtStatus::INSUFFICIENT_RESOURCES);
                } else {
                    self.watches.push((irp, r.watch_tree != 0));
                }
            }
            Irp::ServerDriveQueryVolumeInformationRequest(r) => {
                let buffer = self.volume(&r.fs_info_class_lvl);
                let status = if buffer.is_some() {
                    NtStatus::SUCCESS
                } else {
                    NtStatus::from(INVALID_INFO_CLASS)
                };
                self.send(ClientDriveQueryVolumeInformationResponse::new(
                    r.device_io_request,
                    status,
                    buffer,
                ));
            }
            // The drive is this session's alone: programs that share a file there keep to the
            // locks they took of their own system.
            Irp::ServerDriveLockControlRequest(r) => {
                self.send(ClientDriveLockControlResponse::new(
                    r.device_io_request,
                    NtStatus::SUCCESS,
                ));
            }
            Irp::DeviceControlRequest(r) => {
                let answer = DeviceControlResponse::new(r, NtStatus::INVALID_DEVICE_REQUEST, None);
                self.send(answer);
            }
            // Not advertised (`supports_drive_security`), so not asked.
            Irp::ServerDriveQuerySecurityRequest(r) => self.unsupported(&r.device_io_request),
            Irp::ServerDriveSetSecurityRequest(r) => self.unsupported(&r.device_io_request),
        }
    }

    fn send(&mut self, pdu: impl Into<RdpdrPdu>) {
        self.did.server.push(SvcMessage::from(pdu.into()));
    }

    fn unsupported(&mut self, irp: &DeviceIoRequest) {
        self.did
            .server
            .push(failure(irp.completion_id, NtStatus::NOT_SUPPORTED));
    }

    fn answer_read(&mut self, irp: DeviceIoRequest, status: NtStatus, read_data: Vec<u8>) {
        self.send(DeviceReadResponse {
            device_io_reply: reply(irp, status),
            read_data,
        });
    }

    fn answer_write(&mut self, irp: DeviceIoRequest, status: NtStatus, length: usize) {
        self.send(DeviceWriteResponse {
            device_io_reply: reply(irp, status),
            length: u32::try_from(length).unwrap_or(0),
        });
    }

    fn answer_watch(&mut self, irp: DeviceIoRequest, status: NtStatus) {
        self.send(ClientDriveNotifyChangeDirectoryResponse::new(
            irp,
            status,
            Vec::new(),
        ));
    }

    /// Something changed in `folder`: whoever watches it looks again.
    fn changed(&mut self, folder: u32) {
        let (mut due, mut kept) = (Vec::new(), Vec::new());
        for (irp, tree) in std::mem::take(&mut self.watches) {
            let watched = self.handles.get(&irp.file_id).map(|h| h.node);
            let hit = watched.is_some_and(|w| w == folder || (tree && self.tree.within(folder, w)));
            if hit {
                due.push(irp);
            } else {
                kept.push((irp, tree));
            }
        }
        self.watches = kept;
        for irp in due {
            self.answer_watch(irp, NtStatus::from(NOTIFY_ENUM_DIR));
        }
    }

    fn create(&mut self, r: DeviceCreateRequest, now: Instant) {
        let (status, file_id, information) = match self.open(&r, now) {
            Ok((id, information)) => (NtStatus::SUCCESS, id, information),
            Err(status) => (status, 0, Information::empty()),
        };
        self.send(DeviceCreateResponse {
            device_io_reply: reply(r.device_io_request, status),
            file_id,
            information,
        });
    }

    fn open(
        &mut self,
        r: &DeviceCreateRequest,
        now: Instant,
    ) -> Result<(u32, Information), NtStatus> {
        if self.handles.len() >= MAX_HANDLES {
            return Err(NtStatus::from(TOO_MANY_OPENED_FILES));
        }
        let parts = parts(&r.path)?;
        let asks = |flags: DesiredAccess| r.desired_access.intersects(flags);
        let any = asks(DesiredAccess::MAXIMUM_ALLOWED);
        let writes = asks(
            DesiredAccess::FILE_WRITE_DATA_OR_FILE_ADD_FILE
                | DesiredAccess::FILE_APPEND_DATA_OR_FILE_ADD_SUBDIRECTORY
                | DesiredAccess::GENERIC_WRITE
                | DesiredAccess::GENERIC_ALL,
        );
        let wants = |option: CreateOptions| r.create_options.contains(option);
        let delete = wants(CreateOptions::FILE_DELETE_ON_CLOSE);
        let how = r.create_disposition;
        let replaces = matches!(
            how,
            CreateDisposition::FILE_SUPERSEDE
                | CreateDisposition::FILE_OVERWRITE
                | CreateDisposition::FILE_OVERWRITE_IF
        );

        let (node, kind, information) = match self.tree.find(&parts) {
            Some(node) => {
                if how == CreateDisposition::FILE_CREATE {
                    return Err(NtStatus::OBJECT_NAME_COLLISION);
                }
                let kind = self.tree.nodes[&node].kind;
                let folder = matches!(kind, Kind::Folder { .. });
                if folder && wants(CreateOptions::FILE_NON_DIRECTORY_FILE) {
                    return Err(NtStatus::FILE_IS_A_DIRECTORY);
                }
                if !folder && wants(CreateOptions::FILE_DIRECTORY_FILE) {
                    return Err(NtStatus::NOT_A_DIRECTORY);
                }
                match kind {
                    Kind::Folder { theirs } if replaces || (delete && !theirs) => {
                        return Err(NtStatus::ACCESS_DENIED);
                    }
                    Kind::Offered { .. } if writes || replaces || delete => {
                        return Err(NtStatus::ACCESS_DENIED);
                    }
                    // Several may write at once: setting a length through a second open is
                    // how `ftruncate` comes from an xrdp host.
                    Kind::Written(offer) if replaces => {
                        let w = self.written.get(&offer).ok_or(NtStatus::UNSUCCESSFUL)?;
                        if w.writers > 0 {
                            return Err(NtStatus::SHARING_VIOLATION);
                        }
                    }
                    _ => {}
                }
                let mut information = Information::FILE_OPENED;
                let mut kind = kind;
                if replaces && let Kind::Written(offer) = kind {
                    kind = Kind::Written(self.emptied(offer, node, now)?);
                    information = if how == CreateDisposition::FILE_SUPERSEDE {
                        Information::FILE_SUPERSEDED
                    } else {
                        Information::FILE_OVERWRITTEN
                    };
                }
                (node, kind, information)
            }
            None => {
                let Some((name, parent)) = parts.split_last() else {
                    return Err(NtStatus::UNSUCCESSFUL);
                };
                let parent = self
                    .tree
                    .find(parent)
                    .filter(|p| self.tree.is_folder(*p))
                    .ok_or(NtStatus::OBJECT_PATH_NOT_FOUND)?;
                if matches!(
                    how,
                    CreateDisposition::FILE_OPEN | CreateDisposition::FILE_OVERWRITE
                ) {
                    return Err(NtStatus::NO_SUCH_FILE);
                }
                if u32::from(how) > u32::from(CreateDisposition::FILE_OVERWRITE_IF) {
                    return Err(NtStatus::INVALID_PARAMETER);
                }
                if !self.policy.download {
                    return Err(NtStatus::MEDIA_WRITE_PROTECTED);
                }
                let at = filetime(SystemTime::now());
                let folder = wants(CreateOptions::FILE_DIRECTORY_FILE);
                let node = self
                    .tree
                    .add(parent, name, Kind::Folder { theirs: true }, at)
                    .ok_or(NtStatus::DISK_FULL)?;
                if !folder && self.add_written(node, Held::default(), now).is_none() {
                    self.tree.remove(node);
                    return Err(NtStatus::DISK_FULL);
                }
                self.changed(parent);
                let kind = self.tree.nodes[&node].kind;
                (node, kind, Information::FILE_CREATED)
            }
        };
        // A file made by an open that can't write is whole as it is: empty.
        let writes = match kind {
            Kind::Written(offer) => {
                let made = information != Information::FILE_OPENED;
                let writes = self.policy.download && (writes || any || made);
                if writes && let Some(w) = self.written.get_mut(&offer) {
                    w.writers += 1;
                }
                writes
            }
            _ => false,
        };
        let id = self.next_handle;
        self.next_handle = self.free_handle(id.wrapping_add(1));
        self.handles.insert(
            id,
            Handle {
                node,
                kind,
                writes,
                delete,
                listing: None,
            },
        );
        Ok((id, information))
    }

    /// The first handle id from `id` that isn't in use; 0 is none.
    fn free_handle(&self, mut id: u32) -> u32 {
        while id == 0 || self.handles.contains_key(&id) {
            id = id.wrapping_add(1);
        }
        id
    }

    /// `offer`'s file, made empty to be written anew.
    fn emptied(&mut self, offer: u64, node: u32, now: Instant) -> Result<u64, NtStatus> {
        let w = self.written.get_mut(&offer).ok_or(NtStatus::UNSUCCESSFUL)?;
        if w.untouched() && w.failed.is_none() {
            w.held = Held::default();
            w.done = false;
            return Ok(offer);
        }
        self.version(offer, node, Held::default(), now)
    }

    fn close(&mut self, irp: DeviceIoRequest, now: Instant) {
        let status = match self.handles.remove(&irp.file_id) {
            Some(handle) => {
                self.closed(irp.file_id, &handle, now);
                NtStatus::SUCCESS
            }
            None => NtStatus::INVALID_HANDLE,
        };
        self.send(DeviceCloseResponse {
            device_io_response: reply(irp, status),
        });
    }

    fn closed(&mut self, id: u32, handle: &Handle, now: Instant) {
        // What still waits on it is over.
        let reads: Vec<u32> = self
            .reads
            .iter()
            .filter(|(_, r)| r.irp.file_id == id)
            .map(|(read, _)| *read)
            .collect();
        for read in reads {
            if let Some(r) = self.reads.remove(&read) {
                self.answer_read(r.irp, NtStatus::CANCELLED, Vec::new());
            }
            self.queued.retain(|queued| *queued != read);
            self.did.forget.push(read);
        }
        let (over, kept) = std::mem::take(&mut self.watches)
            .into_iter()
            .partition::<Vec<_>, _>(|(irp, _)| irp.file_id == id);
        self.watches = kept;
        for (irp, _) in over {
            self.answer_watch(irp, NtStatus::CANCELLED);
        }
        if handle.delete {
            self.delete(handle.node);
        }
        if handle.writes
            && let Kind::Written(offer) = handle.kind
            && let Some(w) = self.written.get_mut(&offer)
        {
            w.writers = w.writers.saturating_sub(1);
            if w.writers == 0 {
                self.written_closed(offer, now);
            }
        }
    }

    fn read(&mut self, r: &DeviceReadRequest) {
        let irp = r.device_io_request.clone();
        let Some(handle) = self.handles.get(&irp.file_id) else {
            return self.answer_read(irp, NtStatus::INVALID_HANDLE, Vec::new());
        };
        if r.length > MAX_READ {
            return self.answer_read(irp, NtStatus::INVALID_PARAMETER, Vec::new());
        }
        let kind = handle.kind;
        if matches!(kind, Kind::Folder { .. }) {
            return self.answer_read(irp, NtStatus::INVALID_DEVICE_REQUEST, Vec::new());
        }
        let left = self.size_of(kind).saturating_sub(r.offset);
        let len = u64::from(r.length).min(left) as u32;
        // At the end, or past it: nothing, which is how a read ends.
        if len == 0 {
            return self.answer_read(irp, NtStatus::SUCCESS, Vec::new());
        }
        let read = irp.completion_id;
        if self.reads.len() >= MAX_WAITING || self.reads.contains_key(&read) {
            return self.answer_read(irp, NtStatus::INSUFFICIENT_RESOURCES, Vec::new());
        }
        self.queued.push_back(read);
        self.reads.insert(
            read,
            Read {
                irp,
                kind,
                offset: r.offset,
                len,
                started: false,
            },
        );
    }

    fn size_of(&self, kind: Kind) -> u64 {
        match kind {
            Kind::Folder { .. } => 0,
            Kind::Offered { size, .. } => size,
            Kind::Written(offer) => self.written.get(&offer).map_or(0, |w| w.held.size()),
        }
    }

    /// A file's or folder's length, as listings and queries say it.
    fn size(&self, kind: Kind) -> i64 {
        i64::try_from(self.size_of(kind)).unwrap_or(i64::MAX)
    }

    fn query(
        &self,
        id: u32,
        class: FileInformationClassLevel,
    ) -> Result<FileInformationClass, NtStatus> {
        let handle = self.handles.get(&id).ok_or(NtStatus::INVALID_HANDLE)?;
        let gone;
        let node = match self.tree.nodes.get(&handle.node) {
            Some(node) => node,
            // It left the drive while it was open.
            None => {
                gone = Node {
                    name: String::new(),
                    parent: ROOT,
                    kind: handle.kind,
                    created: 0,
                    modified: 0,
                    accessed: 0,
                    attributes: 0,
                };
                &gone
            }
        };
        let size = self.size(handle.kind);
        Ok(match class {
            FileInformationClassLevel::FILE_BASIC_INFORMATION => FileBasicInformation {
                creation_time: node.created,
                last_access_time: node.accessed,
                last_write_time: node.modified,
                change_time: node.modified,
                file_attributes: attributes(node),
            }
            .into(),
            FileInformationClassLevel::FILE_STANDARD_INFORMATION => FileStandardInformation {
                allocation_size: allocated(size),
                end_of_file: size,
                number_of_links: 1,
                delete_pending: boolean(handle.delete),
                directory: boolean(matches!(node.kind, Kind::Folder { .. })),
            }
            .into(),
            FileInformationClassLevel::FILE_ATTRIBUTE_TAG_INFORMATION => {
                FileAttributeTagInformation {
                    file_attributes: attributes(node),
                    reparse_tag: 0,
                }
                .into()
            }
            class if u32::from(class.clone()) == NETWORK_OPEN => {
                let mut out = Vec::with_capacity(56);
                for field in [
                    node.created,
                    node.accessed,
                    node.modified,
                    node.modified,
                    allocated(size),
                    size,
                ] {
                    out.extend_from_slice(&field.to_le_bytes());
                }
                out.extend_from_slice(&attributes(node).bits().to_le_bytes());
                out.extend_from_slice(&[0; 4]);
                FileStreamInformation::from_buffer(out).into()
            }
            _ => return Err(NtStatus::from(INVALID_INFO_CLASS)),
        })
    }

    fn set(
        &mut self,
        id: u32,
        r: &ServerDriveSetInformationRequest,
        now: Instant,
    ) -> Result<(), NtStatus> {
        let handle = self.handles.get(&id).ok_or(NtStatus::INVALID_HANDLE)?;
        let (node, kind, writes) = (handle.node, handle.kind, handle.writes);
        match &r.set_buffer {
            FileInformationClass::Basic(basic) => {
                // An offered file's stay as they are; a copy's last step isn't failed for it.
                if let Kind::Written(_) | Kind::Folder { theirs: true } = kind
                    && let Some(node) = self.tree.nodes.get_mut(&node)
                {
                    // 0 and -1 leave a time alone.
                    for (to, from) in [
                        (&mut node.created, basic.creation_time),
                        (&mut node.accessed, basic.last_access_time),
                        (&mut node.modified, basic.last_write_time),
                    ] {
                        if from > 0 {
                            *to = from;
                        }
                    }
                    let set = basic.file_attributes.bits();
                    if set != 0 {
                        node.attributes = set & SETTABLE;
                    }
                }
                Ok(())
            }
            FileInformationClass::EndOfFile(end) => {
                self.set_len(kind, writes, end.end_of_file, true, now)
            }
            FileInformationClass::Allocation(a) => {
                self.set_len(kind, writes, a.allocation_size, false, now)
            }
            FileInformationClass::Disposition(d) => {
                let delete = d.delete_pending != 0;
                if delete {
                    match kind {
                        Kind::Written(_) => {}
                        Kind::Folder { theirs: true } => {
                            if self.tree.children(node).next().is_some() {
                                return Err(NtStatus::DIRECTORY_NOT_EMPTY);
                            }
                        }
                        _ => return Err(NtStatus::ACCESS_DENIED),
                    }
                }
                if let Some(handle) = self.handles.get_mut(&id) {
                    handle.delete = delete;
                }
                Ok(())
            }
            FileInformationClass::Rename(to) => self.rename(
                node,
                &to.file_name,
                to.replace_if_exists == Boolean::True,
                now,
            ),
            _ => Err(NtStatus::from(INVALID_INFO_CLASS)),
        }
    }

    /// Sets a file's length, or with `exact` false the room made for it, which only cuts.
    fn set_len(
        &mut self,
        kind: Kind,
        writes: bool,
        len: i64,
        exact: bool,
        now: Instant,
    ) -> Result<(), NtStatus> {
        let len = u64::try_from(len).map_err(|_| NtStatus::INVALID_PARAMETER)?;
        let Kind::Written(offer) = kind else {
            return Err(NtStatus::ACCESS_DENIED);
        };
        if !writes {
            return Err(NtStatus::ACCESS_DENIED);
        }
        let is = self.written.get(&offer).map_or(0, |w| w.held.size());
        if len == is || (!exact && len > is) {
            return Ok(());
        }
        let offer = self.writable(offer, now)?;
        let Some(w) = self.written.get_mut(&offer) else {
            return Err(NtStatus::INVALID_HANDLE);
        };
        if !w.held.set_len(len) {
            self.fail(offer, REWRITTEN, true);
            return Err(NtStatus::NOT_SUPPORTED);
        }
        Ok(())
    }

    fn rename(&mut self, id: u32, to: &str, replace: bool, now: Instant) -> Result<(), NtStatus> {
        let node = self
            .tree
            .nodes
            .get(&id)
            .cloned()
            .ok_or(NtStatus::DELETE_PENDING)?;
        if id == ROOT || !matches!(node.kind, Kind::Written(_) | Kind::Folder { theirs: true }) {
            return Err(NtStatus::ACCESS_DENIED);
        }
        let parts = parts(to)?;
        let (name, parent) = parts.split_last().ok_or(NtStatus::OBJECT_NAME_INVALID)?;
        let parent = self
            .tree
            .find(parent)
            .filter(|p| self.tree.is_folder(*p))
            .ok_or(NtStatus::OBJECT_PATH_NOT_FOUND)?;
        if self.tree.within(parent, id) {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        // Nothing it holds goes where no path may.
        let (place, reach) = (self.tree.place(parent), self.tree.reach(id));
        if place.0 + 1 + reach.0 > MAX_DEPTH || place.1 + units(name) + reach.1 > MAX_PATH {
            return Err(NtStatus::OBJECT_NAME_INVALID);
        }
        if let Some(there) = self.tree.child(parent, name)
            && there != id
        {
            if !replace {
                return Err(NtStatus::OBJECT_NAME_COLLISION);
            }
            let open = self.handles.values().any(|h| h.node == there);
            let Kind::Written(_) = self.tree.nodes[&there].kind else {
                return Err(NtStatus::ACCESS_DENIED);
            };
            if open {
                return Err(NtStatus::ACCESS_DENIED);
            }
            self.delete(there);
        }
        self.tree.names.remove(&(node.parent, key(&node.name)));
        self.tree.names.insert((parent, key(name)), id);
        if let Some(n) = self.tree.nodes.get_mut(&id) {
            n.name = (*name).to_owned();
            n.parent = parent;
        }
        self.changed(node.parent);
        self.changed(parent);
        // The files it is, or holds, have new paths.
        let moved: Vec<(u64, String)> = self
            .written
            .iter()
            .filter_map(|(offer, w)| {
                let node = w.node?;
                self.tree
                    .within(node, id)
                    .then(|| (*offer, self.tree.path(node)))
            })
            .collect();
        for (offer, path) in moved {
            let Some(w) = self.written.get_mut(&offer) else {
                continue;
            };
            // A program puts the old version aside under a name of its own: the person keeps
            // seeing the one they know.
            let tell = w.shown && !is_scratch(&path);
            if !(w.shown && is_scratch(&path)) {
                w.path = path;
            }
            w.settled = now;
            if tell {
                self.show(offer);
            }
        }
        Ok(())
    }

    fn list(&mut self, r: ServerDriveQueryDirectoryRequest) {
        let irp = r.device_io_request;
        let (status, buffer) = match self.next_entry(
            irp.file_id,
            r.initial_query != 0,
            &r.path,
            &r.file_info_class_lvl,
        ) {
            Ok(entry) => (NtStatus::SUCCESS, Some(entry)),
            Err(status) => (status, None),
        };
        self.send(ClientDriveQueryDirectoryResponse {
            device_io_reply: reply(irp, status),
            buffer,
        });
    }

    fn next_entry(
        &mut self,
        id: u32,
        first: bool,
        path: &str,
        class: &FileInformationClassLevel,
    ) -> Result<FileInformationClass, NtStatus> {
        let handle = self.handles.get_mut(&id).ok_or(NtStatus::INVALID_HANDLE)?;
        let folder = handle.node;
        if !matches!(handle.kind, Kind::Folder { .. }) {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        if first || handle.listing.is_none() {
            // The pattern is the path's last part; the rest is the folder that is open.
            let pattern = path
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or_default()
                .to_owned();
            handle.listing = Some(Listing {
                dots: if folder == ROOT { 2 } else { 0 },
                last: None,
                pattern,
            });
        }
        let listing = handle.listing.as_mut().ok_or(NtStatus::UNSUCCESSFUL)?;
        while listing.dots < 2 {
            let name = ["..", "."][usize::from(1 - listing.dots)];
            listing.dots += 1;
            if matches(&listing.pattern, name)
                && let Some(node) = self.tree.nodes.get(&folder)
            {
                return entry(class, node, name, 0);
            }
        }
        while let Some((name, id)) = self.tree.child_after(folder, listing.last.as_deref()) {
            listing.last = Some(name.to_owned());
            if let Some(node) = self.tree.nodes.get(&id)
                && matches(&listing.pattern, &node.name)
            {
                let (node, name) = (node.clone(), node.name.clone());
                return entry(class, &node, &name, self.size(node.kind));
            }
        }
        Err(if first {
            NtStatus::NO_SUCH_FILE
        } else {
            NtStatus::NO_MORE_FILES
        })
    }

    fn volume(
        &self,
        class: &FileSystemInformationClassLevel,
    ) -> Option<FileSystemInformationClass> {
        let free = if self.policy.download { CLUSTERS } else { 0 };
        Some(match *class {
            FileSystemInformationClassLevel::FILE_FS_VOLUME_INFORMATION => {
                FileFsVolumeInformation {
                    volume_creation_time: self.tree.nodes[&ROOT].created,
                    volume_serial_number: self.serial,
                    supports_objects: Boolean::False,
                    volume_label: NAME.to_owned(),
                }
                .into()
            }
            FileSystemInformationClassLevel::FILE_FS_SIZE_INFORMATION => FileFsSizeInformation {
                total_alloc_units: CLUSTERS,
                available_alloc_units: free,
                sectors_per_alloc_unit: SECTORS,
                bytes_per_sector: SECTOR,
            }
            .into(),
            FileSystemInformationClassLevel::FILE_FS_FULL_SIZE_INFORMATION => {
                FileFsFullSizeInformation {
                    total_alloc_units: CLUSTERS,
                    caller_available_alloc_units: free,
                    actual_available_alloc_units: free,
                    sectors_per_alloc_unit: SECTORS,
                    bytes_per_sector: SECTOR,
                }
                .into()
            }
            FileSystemInformationClassLevel::FILE_FS_ATTRIBUTE_INFORMATION => {
                let mut flags = FileSystemAttributes::FILE_CASE_PRESERVED_NAMES
                    | FileSystemAttributes::FILE_UNICODE_ON_DISK;
                if !self.policy.download {
                    flags |= FileSystemAttributes::FILE_READ_ONLY_VOLUME;
                }
                FileFsAttributeInformation {
                    file_system_attributes: flags,
                    max_component_name_len: super::drive_names::MAX_NAME as u32,
                    // Programs take FAT's 4 GB limit from its name; NTFS has none.
                    file_system_name: "NTFS".to_owned(),
                }
                .into()
            }
            FileSystemInformationClassLevel::FILE_FS_DEVICE_INFORMATION => {
                FileFsDeviceInformation {
                    // FILE_DEVICE_DISK.
                    device_type: 7,
                    characteristics: Characteristics::FILE_REMOTE_DEVICE,
                }
                .into()
            }
            _ => return None,
        })
    }

    /// Opens, requests that wait, and the bytes held: what the tests and the fuzzer bound.
    pub fn load(&self) -> (usize, usize, u64) {
        (
            self.handles.len(),
            self.reads.len() + self.watches.len(),
            self.written.values().map(|w| w.held.bytes()).sum(),
        )
    }
}

/// The code for a host that doesn't open the drive.
const HOST_REFUSES: &str = "host_refuses";

const BROKEN_OFF: &str = "the remote computer stopped before the whole file was written";

const OUT_OF_ORDER: &str = "it was written in an order that can't be passed on without storing it: \
                            save it on the remote computer's own disk first, then copy it";

const TOO_MUCH: &str = "more of it came at once than can wait to be saved: save it on the remote \
                        computer's own disk first, then copy it";

const REWRITTEN: &str = "the program there went back to change a part that was already sent: save \
                         it on the remote computer's own disk first, then copy it";

/// Attributes a host may set: read-only, hidden, system, archive.
const SETTABLE: u32 = 0x27;

fn attributes(node: &Node) -> FileAttributes {
    let bits = match node.kind {
        Kind::Folder { .. } => 0x10 | node.attributes,
        // FILE_ATTRIBUTE_ARCHIVE: no read-only bit, which a copy would inherit.
        _ if node.attributes == 0 => 0x20,
        _ => node.attributes,
    };
    FileAttributes::from_bits_retain(bits)
}

fn allocated(size: i64) -> i64 {
    size.checked_add(CLUSTER - 1)
        .map_or(size, |s| s / CLUSTER * CLUSTER)
}

fn boolean(b: bool) -> Boolean {
    if b { Boolean::True } else { Boolean::False }
}

fn entry(
    class: &FileInformationClassLevel,
    node: &Node,
    name: &str,
    size: i64,
) -> Result<FileInformationClass, NtStatus> {
    let name = name.to_owned();
    let (created, accessed, modified) = (node.created, node.accessed, node.modified);
    Ok(match *class {
        FileInformationClassLevel::FILE_BOTH_DIRECTORY_INFORMATION => {
            FileBothDirectoryInformation::new(
                created,
                accessed,
                modified,
                modified,
                size,
                attributes(node),
                name,
            )
            .into()
        }
        FileInformationClassLevel::FILE_FULL_DIRECTORY_INFORMATION => {
            FileFullDirectoryInformation::new(
                created,
                accessed,
                modified,
                modified,
                size,
                attributes(node),
                name,
            )
            .into()
        }
        FileInformationClassLevel::FILE_DIRECTORY_INFORMATION => FileDirectoryInformation::new(
            created,
            accessed,
            modified,
            modified,
            size,
            attributes(node),
            name,
        )
        .into(),
        FileInformationClassLevel::FILE_NAMES_INFORMATION => FileNamesInformation::new(name).into(),
        _ => return Err(NtStatus::from(INVALID_INFO_CLASS)),
    })
}

fn reply(irp: DeviceIoRequest, status: NtStatus) -> DeviceIoResponse {
    DeviceIoResponse::new(irp, status)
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
        "the file isn't on the remote computer's Salsa drive any more",
    )
}

/// 1601 to 1970, in seconds.
const EPOCH: i64 = 11_644_473_600;

/// A time as Windows counts it: 100 ns from 1601.
fn filetime(at: SystemTime) -> i64 {
    let since = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    i64::try_from(since.as_nanos() / 100).unwrap_or(0) + EPOCH * 10_000_000
}

fn unix(filetime: i64) -> i64 {
    filetime / 10_000_000 - EPOCH
}

/// The fuzz target's way in (`crates/salsa-fuzz`, its one caller): a drive whose host has taken
/// it. No part of a session's behaviour.
#[doc(hidden)]
pub mod fuzzing {
    use super::{
        DEVICE, Did, Drive, FIRST_OFFER, FileSource, FileStep, FilesPolicy, HELD_MAX, MAX_HANDLES,
        MAX_WAITING, MAX_WAITING_BYTES, OfferedFile, WINDOW,
    };
    use ironrdp_svc::SvcProcessor as _;
    use std::time::{Duration, Instant};

    pub struct Session {
        drive: Drive,
        channel: super::DriveChannel,
        now: Instant,
        reads: Vec<(u32, u32)>,
        /// The times the page began to read a written file: each may fill its window.
        gets: u64,
    }

    impl Default for Session {
        fn default() -> Self {
            let policy = FilesPolicy {
                upload: true,
                download: true,
            };
            let drive = Drive::new(policy).expect("a direction");
            let channel = drive.channel("SALSA".to_owned());
            let mut session = Self {
                drive,
                channel,
                now: Instant::now(),
                reads: Vec::new(),
                gets: 0,
            };
            // Server Announce, Client ID Confirm, User Logged On, the drive taken.
            session.message(&[0x72, 0x44, 0x6E, 0x49, 1, 0, 0x0C, 0, 7, 0, 0, 0]);
            session.message(&[0x72, 0x44, 0x43, 0x43, 1, 0, 0x0C, 0, 7, 0, 0, 0]);
            session.message(&[0x72, 0x44, 0x4C, 0x55]);
            let mut taken = vec![0x72, 0x44, 0x72, 0x64];
            taken.extend(DEVICE.to_le_bytes());
            taken.extend([0; 4]);
            session.message(&taken);
            session
        }
    }

    impl Session {
        /// One RDPDR message from the host.
        pub fn message(&mut self, message: &[u8]) {
            // Every other request by its number comes as one too large to put together would.
            if message.get(12).is_some_and(|id| id % 2 == 1) {
                let count = message.chunks(100).count();
                for (i, chunk) in message.chunks(100).enumerate() {
                    let mut framed = (message.len() as u32).to_le_bytes().to_vec();
                    framed.extend([u8::from(i == 0) | (u8::from(i + 1 == count) << 1), 0, 0, 0]);
                    framed.extend(chunk);
                    if i > 0 {
                        self.channel.go_on_large(&framed);
                    } else if !self.channel.begin_large(&framed) {
                        break;
                    }
                }
            }
            for m in self.channel.process(message).expect("never fails") {
                m.encode_unframed_pdu().expect("an answer that encodes");
            }
            let did = self.drive.heard(self.now);
            self.did(did);
            let did = self.drive.start(0);
            self.did(did);
        }

        /// One thing the page or the clock does, by `what`.
        pub fn page(&mut self, what: u8, with: u8) {
            let transfer = u64::from(with % 4);
            let step = match what % 8 {
                0 => {
                    let files = [("a.txt", 10u64), ("d/big", 1 << 33), ("d/e/a.txt", 0)].map(
                        |(path, size)| OfferedFile {
                            path: path.to_owned(),
                            folder: false,
                            size,
                            modified_at: None,
                        },
                    );
                    let did = self.drive.offered(u64::from(with), &files);
                    return self.did(did);
                }
                1 => {
                    let did = self.drive.withdrawn(u64::from(with));
                    return self.did(did);
                }
                2 => {
                    for (read, len) in std::mem::take(&mut self.reads) {
                        let bytes = (!with.is_multiple_of(4)).then(|| vec![with; len as usize]);
                        let did = self.drive.read_done(read, bytes);
                        self.did(did);
                    }
                    return;
                }
                3 => {
                    self.now += Duration::from_millis(u64::from(with) * 2000);
                    let did = self.drive.tick(self.now);
                    return self.did(did);
                }
                4 => {
                    self.gets += 1;
                    FileStep::Get {
                        from: FileSource::Copied {
                            offer: FIRST_OFFER + u64::from(with / 4),
                            file: 0,
                        },
                        offset: 0,
                        max: None,
                    }
                }
                5 => FileStep::Read,
                6 if with.is_multiple_of(2) => FileStep::Finish,
                6 => FileStep::Cancel,
                _ => {
                    let did = self.drive.declined(FIRST_OFFER + u64::from(with));
                    return self.did(did);
                }
            };
            if let Some(did) = self.drive.step(1, transfer, &step, self.now) {
                self.did(did);
            }
        }

        fn did(&mut self, did: Did) {
            for m in did.server {
                m.encode_unframed_pdu().expect("an answer that encodes");
            }
            self.reads.extend(did.asks.iter().map(|a| (a.read, a.len)));
            self.reads.retain(|(read, _)| !did.forget.contains(read));
            let (opens, waiting, held) = self.drive.load();
            assert!(opens <= MAX_HANDLES && waiting <= 2 * MAX_WAITING);
            let (writes, bytes) = self.drive.waiting();
            assert!(writes <= MAX_WAITING && bytes <= MAX_WAITING_BYTES);
            let most = HELD_MAX + self.gets * (WINDOW + (1 << 16));
            assert!(held <= most, "{held} bytes held");
        }
    }
}
