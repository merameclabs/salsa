//! The clipboard's files against a host that does as Windows Explorer does: a lock first, several
//! ranges in flight at 64-bit offsets, copies stopped half-way, pasted twice. The host is
//! `ironrdp-cliprdr`'s server half in memory; the page answers from a formula.

use std::sync::Mutex;

use ironrdp_cliprdr::CliprdrServer;
use ironrdp_cliprdr::backend::CliprdrBackend;
use ironrdp_cliprdr::pdu::{
    ClipboardFormat, ClipboardFormatId, FormatDataRequest, FormatDataResponse,
};
use salsa_ipc::{ClipboardPolicy, FileBytes, OfferedFile};

use super::super::clip::Clip;
use super::super::offered::PIECE;
use super::*;

const BOTH: FilesPolicy = FilesPolicy {
    upload: true,
    download: true,
};
const WINDOWS: Flags = Flags::USE_LONG_FORMAT_NAMES
    .union(Flags::STREAM_FILECLIP_ENABLED)
    .union(Flags::FILECLIP_NO_FILE_PATHS)
    .union(Flags::CAN_LOCK_CLIPDATA)
    .union(Flags::HUGE_FILE_SUPPORT_ENABLED);

/// The byte at `at` of file `file` of offer or copy `of`.
fn byte(of: u64, file: u32, at: u64) -> u8 {
    (at ^ (at >> 8) ^ (at >> 17) ^ (of * 31) ^ (u64::from(file) * 7)) as u8
}

fn bytes(of: u64, file: u32, from: u64, len: u64) -> Vec<u8> {
    (from..from + len).map(|at| byte(of, file, at)).collect()
}

fn file(path: &str, size: u64) -> OfferedFile {
    OfferedFile {
        path: path.to_owned(),
        folder: false,
        size,
        modified_at: Some(1_700_000_000),
    }
}

/// What the host's side heard.
#[derive(Debug, Default)]
struct Heard {
    caps: Option<Flags>,
    /// The formats of the client's last list, by name or id.
    formats: Vec<String>,
    list: Vec<FileDescriptor>,
    /// The client's answers to its requests, by stream: `None` for a refusal.
    answers: HashMap<u32, Option<Vec<u8>>>,
    /// The client's requests for its files.
    requests: VecDeque<FileContentsRequest>,
    wants_list: bool,
    locks: Vec<u32>,
    unlocks: Vec<u32>,
}

#[derive(Debug)]
struct Host(Arc<Mutex<Heard>>, Flags);

ironrdp_core::impl_as_any!(Host);

impl Host {
    fn heard(&self) -> std::sync::MutexGuard<'_, Heard> {
        self.0.lock().unwrap()
    }
}

impl CliprdrBackend for Host {
    fn temporary_directory(&self) -> &str {
        ""
    }
    fn client_capabilities(&self) -> Flags {
        self.1
    }
    fn on_ready(&mut self) {}
    fn on_request_format_list(&mut self) {}
    fn on_format_list_response(&mut self, _: bool) {}
    fn on_process_negotiated_capabilities(&mut self, caps: Flags) {
        self.heard().caps = Some(caps);
    }
    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        let name = |f: &ClipboardFormat| match f.name() {
            Some(name) => name.value().to_owned(),
            None => f.id().value().to_string(),
        };
        self.heard().formats = formats.iter().map(name).collect();
    }
    fn on_format_data_request(&mut self, _: FormatDataRequest) {
        self.heard().wants_list = true;
    }
    fn on_format_data_response(&mut self, _: FormatDataResponse<'_>) {}
    fn on_file_contents_request(&mut self, r: FileContentsRequest) {
        self.heard().requests.push_back(r);
    }
    fn on_file_contents_response(&mut self, r: FileContentsResponse<'_>) {
        let data = (!r.is_error()).then(|| r.data().to_vec());
        let before = self.heard().answers.insert(r.stream_id(), data);
        assert!(before.is_none(), "stream {} answered twice", r.stream_id());
    }
    fn on_lock(&mut self, id: LockDataId) {
        self.heard().locks.push(id.0);
    }
    fn on_unlock(&mut self, id: LockDataId) {
        self.heard().unlocks.push(id.0);
    }
    fn on_remote_file_list(&mut self, files: &[FileDescriptor], _: Option<u32>) {
        self.heard().list = files.to_vec();
    }
}

/// The session's clipboard and the host's, joined; the page on one side, a person at the host on
/// the other.
struct Desk {
    clip: Clip,
    offers: Offers<Reader>,
    client: CliprdrClient,
    server: CliprdrServer,
    heard: Arc<Mutex<Heard>>,
    edge: Vec<FromAdapter>,
    /// The page doesn't answer: its asks wait here.
    page_away: bool,
    asks: Vec<(u64, u64, u32, u64, u32)>,
    /// The most bytes the host gives to one request.
    host_gives: usize,
    /// The host doesn't answer requests by itself.
    host_busy: bool,
    /// The locks that hold nothing any more: as Windows does, the host fails every read of what it
    /// had copied once anything of the client's is on its clipboard.
    let_go: Vec<u32>,
    now: Instant,
    next_stream: u32,
}

impl Desk {
    fn new(files: FilesPolicy, caps: Flags) -> Self {
        let clip = Clip::new(ClipboardPolicy::from_mode("both").unwrap()).with_files(files);
        Self::with_clip(clip, caps)
    }

    fn with_clip(clip: Clip, caps: Flags) -> Self {
        let heard: Arc<Mutex<Heard>> = Arc::default();
        Self {
            client: clip.processor().expect("a clipboard channel"),
            clip,
            offers: Offers::default(),
            server: CliprdrServer::new(Box::new(Host(heard.clone(), caps))),
            heard,
            edge: Vec::new(),
            page_away: false,
            asks: Vec::new(),
            host_gives: usize::MAX,
            host_busy: false,
            let_go: Vec::new(),
            now: Instant::now(),
            next_stream: 100,
        }
    }

    fn open(files: FilesPolicy, caps: Flags) -> Self {
        let mut desk = Self::new(files, caps);
        desk.start();
        desk
    }

    fn start(&mut self) {
        let hello = self.server.start().unwrap();
        self.client_gets(hello);
        self.settle();
    }

    fn heard(&self) -> std::sync::MutexGuard<'_, Heard> {
        self.heard.lock().unwrap()
    }

    fn client_gets(&mut self, messages: Vec<SvcMessage>) {
        for m in messages {
            let replies = self
                .client
                .process(&m.encode_unframed_pdu().unwrap())
                .unwrap();
            self.server_gets(replies);
            let did = self.clip.heard(&mut self.client, &self.offers, self.now);
            self.did(did);
        }
    }

    fn server_gets(&mut self, messages: Vec<SvcMessage>) {
        for m in messages {
            let bytes = m.encode_unframed_pdu().unwrap();
            if let Ok(ClipboardPdu::FormatList(_)) = ironrdp_core::decode(&bytes) {
                let locks = self.heard().locks.clone();
                self.let_go = locks;
            }
            let replies = self.server.process(&bytes).unwrap();
            self.client_gets(replies);
        }
    }

    fn did(&mut self, did: Did) {
        for m in did.edge {
            self.edge_gets(m);
        }
        self.server_gets(did.server);
    }

    fn edge_gets(&mut self, m: FromAdapter) {
        match m {
            FromAdapter::FileWanted {
                id,
                offer,
                file,
                offset,
                len,
            } => self.asks.push((id, offer, file, offset, len)),
            FromAdapter::FileUnwanted { id } => self.asks.retain(|a| a.0 != id),
            m => self.edge.push(m),
        }
    }

    /// Everything that can go on without the person goes on, until nothing moves.
    fn settle(&mut self) {
        loop {
            self.clip.files().start(&mut self.offers, 0, self.now);
            let mut did = Did::default();
            let done = self.offers.done();
            let mut moved = !done.is_empty();
            for (reader, result) in done {
                let Reader::Clip(token) = reader else {
                    panic!("{reader:?}")
                };
                let client = Some(&mut self.client);
                self.clip.files().read(client, token, result, &mut did);
            }
            did.edge.extend(self.offers.out());
            self.did(did);
            if !self.page_away && !self.asks.is_empty() {
                moved = true;
                // The newest first: answers come in any order.
                for (id, offer, file, offset, len) in std::mem::take(&mut self.asks).iter().rev() {
                    let data = FileBytes(bytes(*offer, *file, *offset, u64::from(*len)));
                    self.offers.bytes(*id, Ok(data), self.now);
                }
            }
            if !self.host_busy {
                moved |= self.host_answers();
            }
            if !moved {
                return;
            }
        }
    }

    /// The host answers what it was asked, its copy's bytes those of `1`.
    fn host_answers(&mut self) -> bool {
        let requests = std::mem::take(&mut self.heard().requests);
        let any = !requests.is_empty();
        for r in requests {
            let lost = r.data_id.is_some_and(|id| self.let_go.contains(&id));
            let response = if lost {
                FileContentsResponse::new_error(r.stream_id)
            } else if r.flags.contains(FileContentsFlags::SIZE) {
                FileContentsResponse::new_size_response(r.stream_id, 12_345)
            } else {
                let len = (r.requested_size as usize).min(self.host_gives) as u64;
                let data = bytes(1, r.index as u32, r.position, len);
                FileContentsResponse::new_data_response(r.stream_id, data)
            };
            let response = self.server.submit_file_contents(response).unwrap();
            self.client_gets(response.into());
        }
        any
    }

    // --- The page ---

    fn offer(&mut self, offer: u64, files: &[OfferedFile]) {
        self.offers.offer(offer, files);
        let client = Some(&mut self.client);
        let did = self.clip.offer(client, &self.offers, offer, self.now);
        self.did(did);
        self.settle();
    }

    fn step(&mut self, id: u64, transfer: u64, step: FileStep) {
        assert!(
            self.clip.files().is_ours(transfer, &step) || !matches!(step, FileStep::Get { .. })
        );
        let mut did = Did::default();
        let client = Some(&mut self.client);
        self.clip
            .files()
            .step(client, (id, transfer), step, &mut did, self.now);
        self.did(did);
        self.settle();
    }

    fn get(&mut self, transfer: u64, offer: u64, file: u32, offset: u64) {
        let from = FileSource::Copied { offer, file };
        let max = None;
        self.step(1, transfer, FileStep::Get { from, offset, max });
    }

    /// What was said of offers since the last call.
    fn left(&mut self) -> Vec<(u64, Vec<u32>, LeftWhy)> {
        let said = self
            .edge
            .extract_if(.., |m| matches!(m, FromAdapter::OfferLeft { .. }));
        said.filter_map(|m| match m {
            FromAdapter::OfferLeft { offer, files, why } => Some((offer, files, why)),
            _ => None,
        })
        .collect()
    }

    /// The answer to step `id`.
    fn answer(&mut self, id: u64) -> Option<Result<FileAnswer, JobError>> {
        let at = self
            .edge
            .iter()
            .position(|m| matches!(m, FromAdapter::File { id: i, .. } if *i == id))?;
        match self.edge.remove(at) {
            FromAdapter::File { answer, .. } => Some(answer),
            _ => None,
        }
    }

    fn data(&mut self, id: u64) -> Vec<u8> {
        match self.answer(id) {
            Some(Ok(FileAnswer::Data(data))) => data,
            other => panic!("{other:?}"),
        }
    }

    /// Downloads the rest of an opened transfer, a window of reads at a time.
    fn download(&mut self, transfer: u64) -> Vec<u8> {
        let mut got = Vec::new();
        loop {
            for id in 10..10 + FILE_WINDOW as u64 {
                self.step(id, transfer, FileStep::Read);
            }
            for id in 10..10 + FILE_WINDOW as u64 {
                let data = self.data(id);
                if data.is_empty() {
                    return got;
                }
                got.extend(data);
            }
        }
    }

    fn copied(&mut self) -> (u64, Vec<CopiedFile>, u32) {
        let at = self
            .edge
            .iter()
            .rposition(|m| matches!(m, FromAdapter::FilesCopied { .. }))
            .expect("a copy is told");
        match self.edge.remove(at) {
            FromAdapter::FilesCopied {
                offer,
                way: FileWay::Clipboard,
                files,
                left_out,
            } => (offer, files, left_out),
            other => panic!("{other:?}"),
        }
    }

    fn gone(&self, offer: u64) -> bool {
        self.edge
            .iter()
            .any(|m| matches!(m, FromAdapter::FilesGone { offer: o } if *o == offer))
    }

    // --- The person at the host ---

    /// Explorer's paste begins: a lock, and the list of files.
    fn paste(&mut self, lock: u32) -> Vec<FileDescriptor> {
        self.host_sends(ClipboardPdu::LockData(LockDataId(lock)));
        let format = ClipboardFormatId::new(0xC0FE);
        let request = self.server.initiate_paste(format).unwrap();
        self.client_gets(request.into());
        self.settle();
        std::mem::take(&mut self.heard().list)
    }

    fn host_sends(&mut self, pdu: ClipboardPdu<'static>) {
        self.client_gets(vec![SvcMessage::from(pdu)]);
        self.settle();
    }

    /// Asks for a range; the answer is in [`Heard::answers`] when it has come.
    fn range(&mut self, lock: Option<u32>, index: i32, position: u64, len: u32) -> u32 {
        self.next_stream += 1;
        let request = FileContentsRequest {
            stream_id: self.next_stream,
            index,
            flags: FileContentsFlags::RANGE,
            position,
            requested_size: len,
            data_id: lock,
        };
        let sent = self.server.request_file_contents(request).unwrap();
        self.client_gets(sent.into());
        self.next_stream
    }

    fn range_answer(&self, stream: u32) -> Option<Vec<u8>> {
        let answer = self.heard().answers.remove(&stream);
        answer.expect("answered")
    }

    /// Files are copied at the host: what Explorer puts on the clipboard.
    fn host_copies(&mut self, files: Vec<FileDescriptor>) {
        let list = self.server.initiate_file_copy(files).unwrap();
        self.client_gets(list.into());
        self.settle();
    }

    /// Time goes by, and the timers run.
    fn pass(&mut self, time: Duration) {
        self.now += time;
        let client = Some(&mut self.client);
        let did = self.clip.files_tick(client, &self.offers, self.now);
        self.did(did);
        self.settle();
    }

    /// The host lets go of every lock it has.
    fn unlock_all(&mut self) {
        let locks: Vec<u32> = self.clip.files().locks.iter().map(|l| l.0).collect();
        for id in locks {
            self.host_sends(ClipboardPdu::UnlockData(LockDataId(id)));
        }
    }

    fn paste_text(&mut self, text: &str) -> Did {
        let client = Some(&mut self.client);
        self.clip.text(client, text.into(), self.now)
    }

    fn host_copies_text(&mut self) {
        let text = [ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)];
        let list = self.server.initiate_copy(&text).unwrap();
        self.client_gets(list.into());
        self.settle();
    }
}

fn hosts(name: &str, size: u64) -> FileDescriptor {
    FileDescriptor::new(name)
        .with_attributes(ClipboardFileAttributes::ARCHIVE)
        .with_last_write_time(133_444_736_000_000_000)
        .with_file_size(size)
}

/// Nothing of files is announced unless the target's setting allows a direction, and with one the
/// channel is there though the clipboard is off.
#[test]
fn files_are_announced_only_when_allowed() {
    let desk = Desk::open(FilesPolicy::default(), WINDOWS);
    assert_eq!(desk.heard().caps, Some(Flags::USE_LONG_FORMAT_NAMES));
    assert!(desk.edge.is_empty(), "{:?}", desk.edge);

    let off = || Clip::new(ClipboardPolicy::from_mode("off").unwrap());
    assert!(off().processor().is_none());
    let alone = off().with_files(BOTH);
    assert!(alone.max_message() >= MAX_LIST_MESSAGE);
    let mut desk = Desk::with_clip(alone, WINDOWS);
    desk.start();
    assert_eq!(desk.heard().caps, Some(WINDOWS));
    assert!(matches!(
        desk.edge[..],
        [FromAdapter::FilesReady {
            way: FileWay::Clipboard,
            upload: true,
            download: true,
            why: None
        }]
    ));
    // Text there is neither fetched nor refused: this target has no clipboard to speak of.
    desk.host_copies_text();
    assert!(!desk.heard().wants_list && desk.edge.len() == 1);
    desk.host_copies(vec![hosts("a.txt", 1)]);
    assert_eq!(desk.copied().1.len(), 1);
}

#[test]
fn a_host_that_takes_no_files_says_so() {
    let mut desk = Desk::open(BOTH, Flags::USE_LONG_FORMAT_NAMES);
    let refuses = |m: &FromAdapter| {
        matches!(m, FromAdapter::FilesReady { upload: false, download: false, why: Some(why), .. }
            if why == "host_refuses")
    };
    assert!(refuses(&desk.edge[0]), "{:?}", desk.edge);
    desk.offer(7, &[file("a", 1)]);
    assert!(desk.heard().formats.is_empty());

    // And one that never opens the channel, once it has had its time.
    let mut desk = Desk::new(BOTH, WINDOWS);
    desk.now += READY_BY;
    let did = desk
        .clip
        .files_tick(Some(&mut desk.client), &desk.offers, desk.now);
    assert!(refuses(&did.edge[0]), "{:?}", did.edge);
}

/// A folder and files pasted in Explorer: the list as Windows takes it, each file's size, and its
/// bytes by several ranges in flight, past 4 GiB too.
#[test]
fn explorer_pastes_an_offer() {
    let mut desk = Desk::open(BOTH, WINDOWS);
    let big = (6 << 30) + 5;
    desk.offer(
        7,
        &[
            file("ünï 名.txt", 3 * PIECE + 1),
            file("photos/it's \"one\".jpg", 10),
            file("empty", 0),
            file("big.iso", big),
        ],
    );
    assert_eq!(
        desk.heard().formats,
        ["FileGroupDescriptorW", "Preferred DropEffect"]
    );
    let list = desk.paste(1);
    let names: Vec<(String, Option<u64>)> = list
        .iter()
        .map(|f| {
            let parent = f.relative_path.as_ref().map(|p| format!("{p}\\"));
            let name = format!("{}{}", parent.unwrap_or_default(), f.name);
            (name, f.file_size)
        })
        .collect();
    let want = [
        ("ünï 名.txt", Some(3 * PIECE + 1)),
        ("photos", None),
        ("photos\\it's _one_.jpg", Some(10)),
        ("empty", Some(0)),
        ("big.iso", Some(big)),
    ];
    assert_eq!(names, want.map(|(n, s)| (n.to_owned(), s)));
    assert_eq!(list[1].attributes, Some(ClipboardFileAttributes::DIRECTORY));
    assert_eq!(list[0].last_write_time.and_then(unix), Some(1_700_000_000));

    // Four ranges out at once, sent out of order.
    let chunk = 200_000;
    let streams: Vec<(u64, u32)> = [2, 0, 3, 1]
        .map(|i| {
            let len = (3 * PIECE + 1 - i * chunk).min(chunk) as u32;
            (i, desk.range(Some(1), 0, i * chunk, len))
        })
        .into();
    desk.settle();
    for (i, stream) in streams {
        let want = (3 * PIECE + 1).saturating_sub(i * chunk).min(chunk);
        assert_eq!(
            desk.range_answer(stream),
            Some(bytes(7, 0, i * chunk, want)),
            "chunk {i}"
        );
    }
    let far = desk.range(Some(1), 4, big - 5, 5);
    desk.settle();
    assert_eq!(desk.range_answer(far), Some(bytes(7, 3, big - 5, 5)));

    // A folder has no bytes; an index past the list is refused too, by either side.
    let folder = desk.range(Some(1), 1, 0, 10);
    desk.settle();
    assert_eq!(desk.range_answer(folder), None);

    // A file's size, asked for by itself.
    desk.host_asks_size(Some(1), 4);
    let size = desk.range_answer(desk.next_stream);
    assert_eq!(size, Some(big.to_le_bytes().to_vec()));

    // Pasted again, after the first paste let go.
    desk.host_sends(ClipboardPdu::UnlockData(LockDataId(1)));
    assert_eq!(desk.paste(2).len(), 5);
    let again = desk.range(Some(2), 2, 0, 10);
    desk.settle();
    assert_eq!(desk.range_answer(again), Some(bytes(7, 1, 0, 10)));
}

impl Desk {
    fn host_asks_size(&mut self, lock: Option<u32>, index: i32) {
        self.next_stream += 1;
        let request = FileContentsRequest {
            stream_id: self.next_stream,
            index,
            flags: FileContentsFlags::SIZE,
            position: 0,
            requested_size: 8,
            data_id: lock,
        };
        let sent = self.server.request_file_contents(request).unwrap();
        self.client_gets(sent.into());
        self.settle();
    }
}

/// A paste goes on from its own offer while the next one is on the clipboard.
#[test]
fn a_second_offer_leaves_the_first_ones_paste_alone() {
    let mut desk = Desk::open(BOTH, WINDOWS);
    desk.offer(7, &[file("a", 1 << 20)]);
    desk.paste(1);
    desk.offer(8, &[file("b", 1 << 20)]);
    desk.paste(2);
    let first = desk.range(Some(1), 0, 500_000, 1000);
    let second = desk.range(Some(2), 0, 500_000, 1000);
    desk.settle();
    assert_eq!(desk.range_answer(first), Some(bytes(7, 0, 500_000, 1000)));
    assert_eq!(desk.range_answer(second), Some(bytes(8, 0, 500_000, 1000)));
    // Withdrawn, the first fails, and the clipboard keeps the second.
    desk.offers.end(7);
    let did = desk.clip.offer_ended(Some(&mut desk.client), 7);
    desk.did(did);
    assert!(!desk.heard().formats.is_empty());
    let first = desk.range(Some(1), 0, 0, 10);
    desk.settle();
    assert_eq!(desk.range_answer(first), None);
    desk.offers.end(8);
    let did = desk.clip.offer_ended(Some(&mut desk.client), 8);
    desk.did(did);
    assert!(desk.heard().formats.is_empty(), "the clipboard is emptied");
}

/// A page that is gone, or says nothing, fails the host's reads; it hangs on none.
#[test]
fn a_read_the_page_cant_answer_fails() {
    let mut desk = Desk::open(BOTH, WINDOWS);
    desk.page_away = true;
    desk.offer(7, &[file("a", 1 << 30)]);
    desk.paste(1);
    let refused = desk.range(Some(1), 0, 0, 1000);
    desk.settle();
    let (id, ..) = desk.asks.remove(0);
    let e = error(JobErrorCode::TargetUnavailable, "the page is gone");
    desk.offers.bytes(id, Err(e), desk.now);
    desk.settle();
    assert_eq!(desk.range_answer(refused), None);

    let silent = desk.range(Some(1), 0, 0, 1000);
    desk.settle();
    desk.now += offered::TIMEOUT;
    desk.offers.tick(desk.now);
    desk.settle();
    assert_eq!(desk.range_answer(silent), None);

    // The person picks the files again, or the link is back: the next read has its bytes.
    desk.page_away = false;
    let back = desk.range(Some(1), 0, 0, 1000);
    desk.settle();
    assert_eq!(desk.range_answer(back), Some(bytes(7, 0, 0, 1000)));
}

/// Answers wait their turn: no more of them than [`ANSWERS`] are made while the connection is
/// behind, and two requests of one stream id are answered in their order.
#[test]
fn answers_are_bounded_and_in_a_streams_order() {
    let mut desk = Desk::open(BOTH, WINDOWS);
    desk.offer(7, &[file("a", 1 << 30)]);
    desk.paste(1);
    let files = desk.clip.files();
    for i in 0..10u32 {
        files.requests.push_back(Request {
            stream: 5,
            offer: 7,
            file: 0,
            offset: u64::from(i) << 20,
            len: 1 << 20,
        });
    }
    files.start(&mut desk.offers, 0, desk.now);
    assert_eq!(files.answering.len(), 4);
    files.start(&mut desk.offers, ANSWERS, desk.now);
    assert_eq!(files.answering.len(), 4);
    let mut did = Did::default();
    let token = |f: &ClipFiles, i: usize| f.answering[i].token;
    let (first, second) = (token(files, 0), token(files, 1));
    files.read(Some(&mut desk.client), second, Ok(vec![2]), &mut did);
    assert!(did.server.is_empty(), "the second waits for the first");
    files.read(Some(&mut desk.client), first, Ok(vec![1]), &mut did);
    let answers: Vec<u8> = did
        .server
        .iter()
        .map(|m| *m.encode_unframed_pdu().unwrap().last().unwrap())
        .collect();
    assert_eq!(answers, [1, 2]);
}

/// An offer that came before the channel was open goes on the clipboard when it is; text then
/// takes its place, and an offer the text's.
#[test]
fn offers_and_text_take_each_others_place() {
    let mut desk = Desk::new(BOTH, WINDOWS);
    desk.offer(7, &[file("a", 1)]);
    desk.start();
    assert_eq!(desk.heard().formats[0], "FileGroupDescriptorW");
    let did = desk
        .clip
        .text(Some(&mut desk.client), "words".into(), desk.now);
    desk.did(did);
    assert_eq!(desk.heard().formats, ["13"]);
    desk.offer(8, &[file("a", 1)]);
    assert_eq!(desk.heard().formats[0], "FileGroupDescriptorW");
    // A reconnected host's new clipboard gets it again.
    let did = desk.clip.reconnected(&mut desk.offers, desk.now);
    assert!(did.server.is_empty());
    let caps = WINDOWS;
    desk.client = desk.clip.processor().unwrap();
    desk.server = CliprdrServer::new(Box::new(Host(desk.heard.clone(), caps)));
    desk.heard().formats.clear();
    desk.start();
    assert_eq!(desk.heard().formats[0], "FileGroupDescriptorW");
}

/// Files copied at the host are told with safe names, and nothing of them is read until the
/// person wants one; then it comes whole, with its hash, whatever the host gives at a time.
#[test]
fn a_copy_at_the_host_is_told_and_downloaded() {
    for gives in [usize::MAX, 70_000] {
        let mut desk = Desk::open(BOTH, WINDOWS);
        desk.host_gives = gives;
        let size = 9 * PIECE + 11;
        desk.host_copies(vec![
            FileDescriptor::new("docs").with_attributes(ClipboardFileAttributes::DIRECTORY),
            hosts("docs\\ünï 名.txt", size),
            hosts("..\\..\\evil\u{202e}.txt", 3),
            hosts("empty", 0),
        ]);
        assert!(desk.heard().answers.is_empty() && desk.heard().requests.is_empty());
        let (offer, files, left_out) = desk.copied();
        let paths: Vec<&str> = files.iter().map(|f| &f.path[..]).collect();
        assert_eq!(paths, ["docs", "docs/ünï 名.txt", "evil_.txt", "empty"]);
        assert!(files[0].folder && files[0].size.is_none() && left_out == 0);
        assert_eq!(files[1].size, Some(size));
        assert_eq!(files[1].modified_at, Some(1_700_000_000));

        desk.get(3, offer, 1, 0);
        let Some(Ok(FileAnswer::Opened { path, size: s, .. })) = desk.answer(1) else {
            panic!("not opened")
        };
        assert_eq!((&path[..], s), ("docs/ünï 名.txt", Some(size)));
        let got = desk.download(3);
        let want = bytes(1, 1, 0, size);
        assert!(got == want, "{} bytes of {size}", got.len());
        desk.step(99, 3, FileStep::Finish);
        let Some(Ok(FileAnswer::Done {
            size: s, sha256, ..
        })) = desk.answer(99)
        else {
            panic!("not done")
        };
        assert_eq!(s, size);
        assert_eq!(sha256, Some(Sha256::digest(&want).into()));
        let ends = desk.clip.files().ends();
        assert_eq!((ends[0].bytes, ends[0].outcome), (size, "done"));

        // From the middle, and an empty file.
        desk.get(4, offer, 1, size - 5);
        assert!(desk.answer(1).unwrap().is_ok());
        assert_eq!(desk.download(4), bytes(1, 1, size - 5, 5));
        desk.get(5, offer, 3, 0);
        assert!(desk.answer(1).unwrap().is_ok());
        assert!(desk.download(5).is_empty());
        // Past the end, over the edge's most, a folder, and a file there is none of.
        let codes = [(1, size + 1), (0, 0), (9, 0)].map(|(file, offset)| {
            desk.get(6, offer, file, offset);
            desk.answer(1).unwrap().unwrap_err().code
        });
        use JobErrorCode::{NotFound, OutOfBounds};
        assert_eq!(codes, [OutOfBounds, NotFound, NotFound]);
    }
}

/// The edge asks for pieces before it has the ones before them: those past the file's end are
/// empty, and never asked of the host.
#[test]
fn reads_past_the_end_wait_for_the_files_last_piece() {
    let mut desk = Desk::open(BOTH, WINDOWS);
    desk.host_copies(vec![hosts("a", PIECE + 1)]);
    let (offer, ..) = desk.copied();
    desk.get(3, offer, 0, 0);
    assert!(desk.answer(1).unwrap().is_ok());
    desk.host_busy = true;
    for id in 10..14 {
        desk.step(id, 3, FileStep::Read);
    }
    assert_eq!(desk.answer(10), None);
    desk.host_busy = false;
    desk.settle();
    assert_eq!(desk.data(10), bytes(1, 0, 0, PIECE));
    assert_eq!(desk.data(11), bytes(1, 0, PIECE, 1));
    assert!(desk.data(12).is_empty() && desk.data(13).is_empty());
}

/// A size the list doesn't say is asked for first.
#[test]
fn a_file_of_no_said_size_is_asked_for_it() {
    let mut desk = Desk::open(BOTH, WINDOWS);
    desk.host_copies(vec![FileDescriptor::new("a")]);
    let (offer, files, _) = desk.copied();
    assert_eq!(files[0].size, None);
    desk.get(3, offer, 0, 0);
    assert!(matches!(
        desk.answer(1),
        Some(Ok(FileAnswer::Opened {
            size: Some(12_345),
            ..
        }))
    ));
    assert_eq!(desk.download(3), bytes(1, 0, 0, 12_345));
}

/// Another copy at the host: a download under a lock goes on, and its lock goes once it is over.
/// With no locks it ends, since the host would read the other copy's file for it.
#[test]
fn a_download_outlives_the_clipboard_under_a_lock_alone() {
    let mut desk = Desk::open(BOTH, WINDOWS);
    desk.host_copies(vec![hosts("a", 4 * PIECE)]);
    let (offer, ..) = desk.copied();
    desk.get(3, offer, 0, 0);
    desk.host_copies(vec![hosts("b", 1)]);
    assert!(desk.gone(offer));
    let (second, ..) = desk.copied();
    assert_ne!(offer, second);
    // The reader pauses for longer than an unused lock is kept: this one is used.
    for _ in 0..60 {
        desk.now += TICK;
        let did = desk
            .clip
            .files_tick(Some(&mut desk.client), &desk.offers, desk.now);
        desk.did(did);
        desk.settle();
    }
    assert_eq!(desk.download(3), bytes(1, 0, 0, 4 * PIECE));
    desk.step(99, 3, FileStep::Finish);
    desk.step(98, 3, FileStep::Read);
    assert!(desk.answer(98).unwrap().is_err(), "it has ended");

    let mut desk = Desk::open(BOTH, WINDOWS.difference(Flags::CAN_LOCK_CLIPDATA));
    desk.host_copies(vec![hosts("a", 4 * PIECE)]);
    let (offer, ..) = desk.copied();
    desk.get(3, offer, 0, 0);
    desk.host_busy = true;
    desk.step(10, 3, FileStep::Read);
    desk.host_copies_text();
    assert!(desk.gone(offer));
    assert!(desk.answer(10).unwrap().is_err());
}

/// Files offered while a copy of the host's is read would end the download: Windows fails its reads
/// from then on, its lock notwithstanding. So the page hears that no files go that way for now, and
/// an offer that comes all the same is said to wait, and goes once the last file is read.
#[test]
fn an_offer_waits_for_a_download() {
    let ready = |desk: &Desk| {
        desk.edge.iter().rev().find_map(|m| match m {
            FromAdapter::FilesReady {
                upload,
                download,
                why,
                ..
            } => Some((*upload, *download, why.clone())),
            _ => None,
        })
    };
    let mut desk = Desk::open(BOTH, WINDOWS);
    desk.host_copies(vec![hosts("a", 4 * PIECE), hosts("b", 5)]);
    let (offer, ..) = desk.copied();
    assert_eq!(ready(&desk), Some((true, true, None)));
    desk.get(3, offer, 0, 0);
    assert_eq!(ready(&desk), Some((false, true, None)));
    desk.step(9, 3, FileStep::Read);
    desk.offer(7, &[file("x", 1)]);
    desk.offer(8, &[file("y", 1)]);
    assert!(matches!(
        desk.edge.last(),
        Some(FromAdapter::FileNotice { .. })
    ));
    assert_eq!(desk.data(9).len() as u64, PIECE);
    assert_eq!(desk.download(3), bytes(1, 0, PIECE, 3 * PIECE));
    desk.step(99, 3, FileStep::Finish);
    // The copy's next file, as an archive of them is read: the offer waits for that too, however
    // long its reader takes.
    desk.pass(Duration::from_secs(1));
    desk.get(4, offer, 1, 0);
    desk.pass(Duration::from_secs(60));
    assert_eq!(desk.download(4), bytes(1, 1, 0, 5));
    desk.step(99, 4, FileStep::Finish);
    assert!(desk.let_go.is_empty() && !desk.gone(offer));

    let free = desk.clip.files().deadline().unwrap();
    assert_eq!(free, desk.now + BETWEEN);
    desk.pass(BETWEEN);
    assert_eq!(ready(&desk), Some((true, true, None)));
    assert!(desk.gone(offer));
    assert_eq!(desk.paste(1)[0].name, "y", "the newest offer");
    let from = FileSource::Copied { offer, file: 0 };
    let (offset, max) = (0, None);
    desk.step(50, 5, FileStep::Get { from, offset, max });
    assert!(desk.answer(50).unwrap().is_err(), "the copy is gone");

    // One withdrawn while it waits never goes; with no download, one goes at once.
    desk.host_copies(vec![hosts("a", 1)]);
    let (offer, ..) = desk.copied();
    desk.get(3, offer, 0, 0);
    desk.offer(9, &[file("z", 1)]);
    let client = Some(&mut desk.client);
    desk.offers.end(9);
    let did = desk.clip.offer_ended(client, 9);
    desk.did(did);
    desk.step(99, 3, FileStep::Cancel);
    desk.pass(BETWEEN);
    assert!(!desk.gone(offer));
    desk.offer(10, &[file("z", 1)]);
    assert!(desk.gone(offer));
}

/// So would a text: it waits too, the newest of it, and the person hears so once.
#[test]
fn a_pasted_text_waits_for_a_download() {
    let notices = |desk: &Desk| {
        let notice = |m: &&FromAdapter| matches!(m, FromAdapter::FileNotice { .. });
        desk.edge.iter().filter(notice).count()
    };
    let mut desk = Desk::open(BOTH, WINDOWS);
    desk.host_copies(vec![hosts("a", 2 * PIECE)]);
    let (offer, ..) = desk.copied();
    desk.get(3, offer, 0, 0);
    desk.offer(7, &[file("x", 1)]);
    for text in ["one", "two"] {
        let did = desk.paste_text(text);
        assert!(did.server.is_empty() && did.hold_until.is_none());
        assert_eq!(did.drop_paste, Some(desk.now + super::super::clip::HOLD));
        desk.did(did);
    }
    assert_eq!(notices(&desk), 2, "the offer's, and the texts' one");
    assert_eq!(desk.download(3), bytes(1, 0, 0, 2 * PIECE));
    desk.step(99, 3, FileStep::Finish);
    desk.heard().formats.clear();
    desk.pass(BETWEEN);
    assert_eq!(desk.heard().formats, ["13"], "the text, which came last");
    assert!(desk.gone(offer));

    // A clear takes the text that waits away, and leaves the host's copy; so does a newer copy
    // there.
    for clear in [true, false] {
        desk.host_copies(vec![hosts("a", 2 * PIECE)]);
        let (offer, ..) = desk.copied();
        desk.get(4, offer, 0, 0);
        let did = desk.paste_text("secret");
        desk.did(did);
        if clear {
            let did = desk.paste_text("");
            assert!(did.server.is_empty() && did.edge.is_empty());
        } else {
            desk.host_copies_text();
        }
        assert_eq!(desk.download(4), bytes(1, 0, 0, 2 * PIECE));
        desk.step(99, 4, FileStep::Finish);
        desk.heard().formats.clear();
        desk.pass(BETWEEN);
        assert!(desk.heard().formats.is_empty(), "clear: {clear}");
    }
}

/// A host that fails a request, gives nothing where there was more, or stops answering ends the
/// download with an error, and a cancel ends it with none.
#[test]
fn a_download_the_host_breaks_off_fails() {
    for how in ["refuses", "gives nothing", "is silent", "is cancelled"] {
        let mut desk = Desk::open(BOTH, WINDOWS);
        desk.host_copies(vec![hosts("a", 4 * PIECE)]);
        let (offer, ..) = desk.copied();
        desk.get(3, offer, 0, 0);
        desk.host_busy = true;
        desk.step(10, 3, FileStep::Read);
        let request = desk.heard().requests.pop_front().expect("asked");
        let response = match how {
            "refuses" => FileContentsResponse::new_error(request.stream_id),
            "gives nothing" => FileContentsResponse::new_data_response(request.stream_id, vec![]),
            "is silent" => {
                for _ in 0..13 {
                    desk.now += TICK;
                    // IronRDP's own clock is the wall's: its answer to a request that is late.
                    let client = Some(&mut desk.client);
                    let did = desk.clip.files_tick(client, &desk.offers, desk.now);
                    desk.did(did);
                }
                FileContentsResponse::new_error(request.stream_id)
            }
            _ => {
                desk.step(11, 3, FileStep::Cancel);
                assert_eq!(desk.answer(11), Some(Ok(FileAnswer::Cancelled)));
                FileContentsResponse::new_data_response(request.stream_id, vec![1; 10])
            }
        };
        let response = desk.server.submit_file_contents(response).unwrap();
        desk.client_gets(response.into());
        if how == "is cancelled" {
            assert!(desk.answer(10).is_none());
        } else {
            assert!(desk.answer(10).unwrap().is_err(), "{how}");
        }
        assert!(desk.clip.files().downloads.is_empty());
    }
}

/// A host without huge files moves those below 4 GiB, in both directions, and is offered no other.
#[test]
fn a_host_without_huge_files() {
    let small = WINDOWS.difference(Flags::HUGE_FILE_SUPPORT_ENABLED);
    let mut desk = Desk::open(BOTH, small);
    let most = HUGE - 1;
    desk.offer(7, &[file("fits", most), file("huge", HUGE)]);
    assert_eq!(desk.left(), [(7, vec![1], LeftWhy::Size)]);
    let list = desk.paste(1);
    assert_eq!(list.len(), 1);

    desk.host_copies(vec![hosts("fits", most), hosts("huge", HUGE)]);
    let (offer, ..) = desk.copied();
    desk.get(3, offer, 0, most - 1000);
    assert!(desk.answer(1).unwrap().is_ok());
    assert_eq!(desk.download(3), bytes(1, 0, most - 1000, 1000));
    desk.get(4, offer, 1, 0);
    let code = desk.answer(1).unwrap().unwrap_err().code;
    assert_eq!(code, JobErrorCode::Unsupported);
}

#[test]
fn more_files_than_are_carried_are_a_notice() {
    let mut desk = Desk::open(BOTH, WINDOWS);
    // As the channel's guard has it: the list was declared too large, and was dropped unread.
    let list = desk.server.initiate_file_copy(vec![hosts("a", 1)]).unwrap();
    for m in Vec::from(list) {
        let replies = desk
            .client
            .process(&m.encode_unframed_pdu().unwrap())
            .unwrap();
        drop(replies);
    }
    drop(desk.clip.heard(&mut desk.client, &desk.offers, desk.now));
    super::super::clip::fail_data_response(&mut desk.client);
    let notice = desk.clip.too_large(desk.now);
    assert!(matches!(notice, Some(FromAdapter::FileNotice { .. })));
    let did = desk.clip.heard(&mut desk.client, &desk.offers, desk.now);
    assert!(did.edge.is_empty(), "{:?}", did.edge);
}

/// The requests at the host grow while it is quick, and halve once for all those a slow spell held.
#[test]
fn the_window_follows_the_host() {
    let mut w = Window {
        size: 2,
        halved: None,
    };
    let t0 = Instant::now();
    for _ in 0..20 {
        w.answered(t0, t0 + Duration::from_millis(20));
    }
    assert_eq!(w.size, FILE_WINDOW);
    for late in [400, 420, 440] {
        w.answered(t0, t0 + Duration::from_millis(late));
    }
    assert_eq!(w.size, FILE_WINDOW / 2);
    let t1 = t0 + Duration::from_secs(1);
    w.answered(t1, t1 + Duration::from_millis(200));
    assert_eq!(w.size, FILE_WINDOW / 2);
    for i in 0..10 {
        let t = t1 + Duration::from_secs(i);
        w.answered(t, t + Duration::from_millis(500));
    }
    assert_eq!(w.size, 1);
}

/// A paste that has to wait presses nothing: its key, the repeats and the release are dropped, and
/// every key before and after goes, as does a paste that comes later.
#[test]
fn a_paste_that_waits_presses_no_key() {
    use super::super::input::Input;
    use super::super::keys::{Controls, Key};
    let sym = |keysym, down| Key::KeySym { keysym, down };
    let code = |code, down| Key::Scancode { code, down };
    let (ctrl, shift, v, insert) = (0xFFE3, 0xFFE1, 0x76, 0xFF63);
    let soon = || Instant::now() + Duration::from_secs(60);
    for (modifier, paste) in [
        (sym as fn(u32, bool) -> Key)(ctrl, true),
        (sym as fn(u32, bool) -> Key)(shift, true),
        code(0x1D, true),
    ]
    .into_iter()
    .zip([sym(v, true), sym(insert, true), code(0x2F, true)])
    {
        let release = match paste {
            Key::KeySym { keysym, .. } => sym(keysym, false),
            Key::Scancode { code: c, .. } => code(c, false),
            other => other,
        };
        let mut keys = Controls::new(Input::new(100, 100), true, Arc::default());
        assert_eq!(keys.key(modifier).len(), 1);
        keys.drop_paste(soon());
        for key in [paste, paste, release] {
            assert!(keys.key(key).is_empty(), "{key:?}");
        }
        assert_eq!(keys.key(paste).len(), 1, "the next one goes");
        assert_eq!(keys.key(release).len(), 1);
        // Too late, and a letter typed with nothing held.
        keys.drop_paste(Instant::now());
        assert_eq!(keys.key(paste).len(), 1);
        let mut keys = Controls::new(Input::new(100, 100), true, Arc::default());
        keys.drop_paste(soon());
        assert_eq!(keys.key(sym(v, true)).len(), 1);
    }
}

/// An offer the host can paste nothing of any more is said to be over, and only then: not while it
/// is on the clipboard, however long, nor while the host has it locked, nor for a download it
/// waits for, nor when the page ended it.
#[test]
fn an_offer_the_clipboard_lost_is_over() {
    let over = |offer| (offer, vec![], LeftWhy::Replaced);
    let mut desk = Desk::open(BOTH, WINDOWS);
    desk.offer(7, &[file("a", 1)]);
    desk.pass(Duration::from_secs(3600));
    assert_eq!(desk.left(), []);
    desk.host_copies_text();
    // (This host locks a list as it comes, and pastes nothing.)
    assert_eq!(desk.left(), []);
    desk.host_sends(ClipboardPdu::UnlockData(LockDataId(1)));
    assert_eq!(desk.left(), [over(7)]);

    // A paste that goes on has it locked. One that reads nothing for a minute is over, and can
    // still go on.
    desk.offer(8, &[file("a", 100)]);
    desk.paste(50);
    desk.host_copies_text();
    for _ in 0..3 {
        for _ in 0..11 {
            assert!(desk.clip.files().deadline().unwrap() <= desk.now + TICK);
            desk.pass(TICK);
        }
        let read = desk.range(Some(50), 0, 0, 10);
        desk.settle();
        assert_eq!(desk.range_answer(read), Some(bytes(8, 0, 0, 10)));
    }
    assert_eq!(desk.left(), []);
    for _ in 0..30 {
        desk.pass(TICK);
    }
    assert_eq!(desk.left(), [over(8)], "once");
    assert_eq!(desk.clip.files().deadline(), None);
    let read = desk.range(Some(50), 0, 10, 10);
    desk.settle();
    assert_eq!(desk.range_answer(read), Some(bytes(8, 0, 10, 10)));
    desk.offer(9, &[file("b", 1)]);
    desk.unlock_all();
    assert_eq!(desk.left(), [over(8)]);
    // A text of the person's takes the place of it too.
    let did = desk.paste_text("text");
    desk.did(did);
    desk.unlock_all();
    assert_eq!(desk.left(), [over(9)]);

    // What waits for a download isn't over at a copy there; it is once a text waits in its place.
    let mut desk = Desk::open(BOTH, WINDOWS);
    desk.host_copies(vec![hosts("a", 2 * PIECE)]);
    let (offer, ..) = desk.copied();
    desk.get(3, offer, 0, 0);
    desk.offer(10, &[file("c", 1)]);
    desk.host_copies_text();
    assert_eq!(desk.left(), []);
    let did = desk.paste_text("text");
    desk.did(did);
    assert_eq!(desk.left(), [over(10)]);
    assert_eq!(desk.download(3), bytes(1, 0, 0, 2 * PIECE), "and goes on");

    let mut desk = Desk::open(BOTH, WINDOWS);
    desk.offer(7, &[file("a", 1)]);
    desk.offers.end(7);
    let did = desk.clip.offer_ended(Some(&mut desk.client), 7);
    desk.did(did);
    desk.host_copies_text();
    assert_eq!(desk.left(), []);
}

/// A host that pastes no folders, as xrdp, gets the files beside them, and the edge hears which it
/// didn't.
#[test]
fn a_host_without_folders() {
    let xrdp = WINDOWS
        .difference(Flags::HUGE_FILE_SUPPORT_ENABLED)
        .difference(Flags::CAN_LOCK_CLIPDATA);
    let mut desk = Desk::open(BOTH, xrdp);
    desk.offer(7, &[file("in/a", 1), file("b", 1), file("in/deep/c", 1)]);
    assert_eq!(desk.left(), [(7, vec![0, 2], LeftWhy::Folders)]);
    let names: Vec<_> = desk.paste(1).into_iter().map(|f| f.name).collect();
    assert_eq!(names, ["b"]);

    let mut desk = Desk::open(BOTH, WINDOWS);
    desk.offer(7, &[file("in/a", 1), file("b", 1)]);
    assert_eq!(desk.left(), []);
}
