//! The drive against a host scripted byte by byte: what it sends is built here from MS-RDPEFS,
//! not by the crate that reads it.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use ironrdp_svc::SvcProcessor as _;
use salsa_ipc::{FileAnswer, FileSource, FileStep, FilesPolicy, FromAdapter, OfferedFile};

use super::drive::{
    Ask, Did, Drive, DriveChannel, GAP_TIMEOUT, READY_TIMEOUT, TAKE_TIMEOUT, refuse,
};
use super::drive_file::{MAX_WRITE, WINDOW};

const BOTH: FilesPolicy = FilesPolicy {
    upload: true,
    download: true,
};

const SUCCESS: u32 = 0;
const NO_SUCH_FILE: u32 = 0xC000_000F;
const NO_MORE_FILES: u32 = 0x8000_0006;
const ACCESS_DENIED: u32 = 0xC000_0022;
const COLLISION: u32 = 0xC000_0035;
const PATH_NOT_FOUND: u32 = 0xC000_003A;
const SHARING: u32 = 0xC000_0043;
const NOT_EMPTY: u32 = 0xC000_0101;
const CANCELLED: u32 = 0xC000_0120;
const PROTECTED: u32 = 0xC000_00A2;
const INVALID_PARAMETER: u32 = 0xC000_000D;
const INSUFFICIENT: u32 = 0xC000_009A;
const NAME_INVALID: u32 = 0xC000_0033;

const OPEN: u32 = 1;
const CREATE: u32 = 2;
const OPEN_IF: u32 = 3;
const OVERWRITE_IF: u32 = 5;
const READ: u32 = 0x8000_0000;
const WRITE: u32 = 0x4000_0000;
const FOLDER: u32 = 1;
const DELETE_ON_CLOSE: u32 = 0x1000;

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn pattern(offset: u64, len: usize) -> Vec<u8> {
    (offset..offset + len as u64)
        .map(|i| (i.wrapping_mul(31) >> 3) as u8)
        .collect()
}

struct Host {
    drive: Drive,
    channel: DriveChannel,
    now: Instant,
    next: u32,
    /// Completions nobody took yet, by their id: the status and what follows it.
    done: HashMap<u32, (u32, Vec<u8>)>,
    edge: Vec<FromAdapter>,
    asks: Vec<Ask>,
    forgotten: Vec<u32>,
    step: u64,
}

impl Host {
    /// A host that has taken the drive.
    fn new(policy: FilesPolicy) -> Self {
        let mut host = Self::connecting(policy);
        host.handshake(SUCCESS);
        host.edge.clear();
        host
    }

    fn connecting(policy: FilesPolicy) -> Self {
        let drive = Drive::new(policy).unwrap();
        let channel = drive.channel("SALSA".into());
        Self {
            drive,
            channel,
            now: Instant::now(),
            next: 0,
            done: HashMap::new(),
            edge: Vec::new(),
            asks: Vec::new(),
            forgotten: Vec::new(),
            step: 0,
        }
    }

    fn handshake(&mut self, status: u32) {
        // Server Announce, Core Capability (general and drive), Client ID Confirm, User Logged On.
        self.say(&[0x72, 0x44, 0x6E, 0x49, 1, 0, 0x0C, 0, 7, 0, 0, 0]);
        let mut caps = vec![0x72, 0x44, 0x50, 0x53, 2, 0, 0, 0];
        caps.extend([1, 0, 44, 0, 2, 0, 0, 0]);
        for field in [2u32, 0, 0x000C_0001, 0xFFFF, 0, 7, 0, 0, 0] {
            caps.extend(field.to_le_bytes());
        }
        caps.extend([4, 0, 8, 0, 2, 0, 0, 0]);
        self.say(&caps);
        self.say(&[0x72, 0x44, 0x43, 0x43, 1, 0, 0x0C, 0, 7, 0, 0, 0]);
        let announced = self.say(&[0x72, 0x44, 0x4C, 0x55]);
        let list = announced
            .iter()
            .find(|m| m.starts_with(&[0x72, 0x44, 0x41, 0x44]))
            .expect("a device list");
        // One device, a file system (8), number 1, named Salsa: in both names one byte a character,
        // as Windows reads them.
        assert_eq!(list[4..16], [1, 0, 0, 0, 8, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(&list[16..], b"Salsa\0\0\0\x06\0\0\0Salsa\0");
        let mut answer = vec![0x72, 0x44, 0x72, 0x64, 1, 0, 0, 0];
        answer.extend(status.to_le_bytes());
        self.say(&answer);
    }

    /// Gives the client one message, and takes what the drive did. Returns what the channel
    /// itself answered.
    fn say(&mut self, message: &[u8]) -> Vec<Vec<u8>> {
        let answers = self.channel.process(message).expect("never fails");
        let answers: Vec<Vec<u8>> = answers
            .iter()
            .map(|m| m.encode_unframed_pdu().unwrap())
            .collect();
        for answer in &answers {
            self.take_answer(answer);
        }
        let did = self.drive.heard(self.now);
        self.did(did);
        let did = self.drive.start(0);
        self.did(did);
        answers
    }

    fn take_answer(&mut self, bytes: &[u8]) {
        if bytes.starts_with(&[0x72, 0x44, 0x43, 0x49]) {
            let field = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
            assert_eq!(field(4), 1);
            let before = self
                .done
                .insert(field(8), (field(12), bytes[16..].to_vec()));
            assert!(before.is_none(), "a request answered twice");
        }
    }

    fn did(&mut self, did: Did) {
        for m in did.server {
            self.take_answer(&m.encode_unframed_pdu().unwrap());
        }
        self.edge.extend(did.edge);
        self.asks.extend(did.asks);
        self.forgotten.extend(did.forget);
    }

    /// Sends a request; its id.
    fn send(&mut self, file: u32, major: u32, minor: u32, body: &[u8]) -> u32 {
        self.next += 1;
        let mut m = vec![0x72, 0x44, 0x52, 0x49];
        for field in [1, file, self.next, major, minor] {
            m.extend(field.to_le_bytes());
        }
        m.extend(body);
        let id = self.next;
        self.say(&m);
        id
    }

    fn answer(&mut self, id: u32) -> (u32, Vec<u8>) {
        self.done.remove(&id).expect("an answer")
    }

    fn status(&mut self, id: u32) -> u32 {
        self.answer(id).0
    }

    fn create(&mut self, path: &str, access: u32, how: u32, options: u32) -> Result<u32, u32> {
        let path = utf16(path);
        let mut body = Vec::new();
        body.extend(access.to_le_bytes());
        body.extend([0; 8]);
        for field in [0x80, 7, how, options, path.len() as u32] {
            body.extend(field.to_le_bytes());
        }
        body.extend(path);
        let id = self.send(0, 0, 0, &body);
        let (status, body) = self.answer(id);
        if status == SUCCESS {
            Ok(u32::from_le_bytes(body[..4].try_into().unwrap()))
        } else {
            Err(status)
        }
    }

    fn close(&mut self, file: u32) {
        let id = self.send(file, 2, 0, &[0; 32]);
        assert_eq!(self.status(id), SUCCESS);
    }

    fn start_write(&mut self, file: u32, offset: u64, data: &[u8]) -> u32 {
        let mut body = (data.len() as u32).to_le_bytes().to_vec();
        body.extend(offset.to_le_bytes());
        body.extend([0; 20]);
        body.extend(data);
        self.send(file, 4, 0, &body)
    }

    fn write(&mut self, file: u32, offset: u64, data: &[u8]) -> u32 {
        let id = self.start_write(file, offset, data);
        let (status, body) = self.answer(id);
        if status == SUCCESS {
            assert_eq!(body[..4], (data.len() as u32).to_le_bytes());
        }
        status
    }

    /// A write too long to be put together, in the chunks Windows sends, of which the last
    /// `missing` bytes never come.
    fn start_long_write(&mut self, file: u32, offset: u64, data: &[u8], missing: usize) -> u32 {
        self.next += 1;
        let mut m = vec![0x72, 0x44, 0x52, 0x49];
        for field in [1, file, self.next, 4, 0, data.len() as u32] {
            m.extend(field.to_le_bytes());
        }
        m.extend(offset.to_le_bytes());
        m.extend([0; 20]);
        m.extend(&data[..data.len() - missing]);
        let count = m.chunks(1600).count();
        for (i, chunk) in m.chunks(1600).enumerate() {
            let flags = u32::from(i == 0) | (u32::from(i + 1 == count) << 1);
            let mut framed = (m.len() as u32).to_le_bytes().to_vec();
            framed.extend(flags.to_le_bytes());
            framed.extend(chunk);
            if i == 0 {
                assert!(self.channel.begin_large(&framed));
            } else {
                self.channel.go_on_large(&framed);
            }
            let did = self.drive.heard(self.now);
            self.did(did);
        }
        self.next
    }

    fn start_read(&mut self, file: u32, offset: u64, len: u32) -> u32 {
        let mut body = len.to_le_bytes().to_vec();
        body.extend(offset.to_le_bytes());
        body.extend([0; 20]);
        self.send(file, 3, 0, &body)
    }

    fn read(&mut self, file: u32, offset: u64, len: u32) -> (u32, Vec<u8>) {
        let id = self.start_read(file, offset, len);
        self.read_answer(id)
    }

    fn read_answer(&mut self, id: u32) -> (u32, Vec<u8>) {
        let (status, body) = self.answer(id);
        let n = u32::from_le_bytes(body[..4].try_into().unwrap()) as usize;
        assert_eq!(body.len(), 4 + n);
        (status, body[4..].to_vec())
    }

    fn set(&mut self, file: u32, class: u32, buffer: &[u8]) -> u32 {
        let mut body = class.to_le_bytes().to_vec();
        body.extend((buffer.len() as u32).to_le_bytes());
        body.extend([0; 24]);
        body.extend(buffer);
        let id = self.send(file, 6, 0, &body);
        let (status, body) = self.answer(id);
        // The length goes back as it came.
        assert_eq!(body[..4], (buffer.len() as u32).to_le_bytes());
        status
    }

    fn set_len(&mut self, file: u32, len: u64) -> u32 {
        self.set(file, 20, &len.to_le_bytes())
    }

    fn delete(&mut self, file: u32) -> u32 {
        self.set(file, 13, &[1])
    }

    fn rename(&mut self, from: &str, to: &str, replace: bool) -> u32 {
        let file = match self.create(from, 0x0001_0000, OPEN, 0) {
            Ok(file) => file,
            Err(status) => return status,
        };
        let to = utf16(to);
        let mut buffer = vec![u8::from(replace), 0];
        buffer.extend((to.len() as u32).to_le_bytes());
        buffer.extend(to);
        let status = self.set(file, 10, &buffer);
        self.close(file);
        status
    }

    fn query(&mut self, file: u32, class: u32) -> (u32, Vec<u8>) {
        let mut body = class.to_le_bytes().to_vec();
        body.extend([0; 28]);
        let id = self.send(file, 5, 0, &body);
        let (status, body) = self.answer(id);
        (status, body.get(4..).unwrap_or_default().to_vec())
    }

    /// The names of a folder, its path's last part a pattern, and each one's size.
    fn list(&mut self, folder: &str, pattern: &str) -> Vec<(String, u64)> {
        let file = self.create(folder, READ, OPEN, FOLDER).unwrap();
        let mut out = Vec::new();
        for first in [true]
            .into_iter()
            .chain(std::iter::repeat(false))
            .take(20_000)
        {
            let path = if first {
                utf16(&format!("{folder}\\{pattern}"))
            } else {
                Vec::new()
            };
            let mut body = 3u32.to_le_bytes().to_vec();
            body.push(u8::from(first));
            body.extend((path.len() as u32).to_le_bytes());
            body.extend([0; 23]);
            body.extend(path);
            let id = self.send(file, 12, 1, &body);
            let (status, body) = self.answer(id);
            if status != SUCCESS {
                assert_eq!(status, if first { NO_SUCH_FILE } else { NO_MORE_FILES });
                break;
            }
            // FileBothDirectoryInformation, after its length.
            let e = &body[4..];
            let size = u64::from_le_bytes(e[40..48].try_into().unwrap());
            let n = u32::from_le_bytes(e[60..64].try_into().unwrap()) as usize;
            let name: Vec<u16> = e[93..93 + n]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_le_bytes(*b))
                .collect();
            out.push((String::from_utf16(&name).unwrap(), size));
        }
        self.close(file);
        out
    }

    fn names(&mut self, folder: &str) -> Vec<String> {
        self.list(folder, "*").into_iter().map(|(n, _)| n).collect()
    }

    fn save(&mut self, path: &str, data: &[u8]) {
        let file = self.create(path, WRITE, OVERWRITE_IF, 0).unwrap();
        assert_eq!(self.write(file, 0, data), SUCCESS);
        self.close(file);
    }

    fn wait(&mut self, time: Duration) {
        self.now += time;
        let did = self.drive.tick(self.now);
        self.did(did);
    }

    /// What the person was told of since: the offers, with their paths and sizes.
    fn copied(&mut self) -> Vec<(u64, String, Option<u64>)> {
        let (copied, rest) = std::mem::take(&mut self.edge)
            .into_iter()
            .partition(|m| matches!(m, FromAdapter::FilesCopied { .. }));
        self.edge = rest;
        let copied: Vec<FromAdapter> = copied;
        copied
            .into_iter()
            .map(|m| match m {
                FromAdapter::FilesCopied { offer, files, .. } => {
                    (offer, files[0].path.clone(), files[0].size)
                }
                _ => unreachable!(),
            })
            .collect()
    }

    fn gone(&self, offer: u64) -> bool {
        self.edge
            .iter()
            .any(|m| matches!(m, FromAdapter::FilesGone { offer: o } if *o == offer))
    }

    fn notices(&self) -> Vec<&str> {
        self.edge
            .iter()
            .filter_map(|m| match m {
                FromAdapter::FileNotice { path, .. } => Some(path.as_str()),
                _ => None,
            })
            .collect()
    }

    fn step(&mut self, transfer: u64, step: &FileStep) -> u64 {
        self.step += 1;
        let did = self
            .drive
            .step(self.step, transfer, step, self.now)
            .expect("the drive's");
        self.did(did);
        self.step
    }

    fn stepped(&mut self, id: u64) -> Option<Result<FileAnswer, salsa_ipc::JobError>> {
        let at = self
            .edge
            .iter()
            .position(|m| matches!(m, FromAdapter::File { id: i, .. } if *i == id))?;
        match self.edge.remove(at) {
            FromAdapter::File { answer, .. } => Some(answer),
            _ => None,
        }
    }

    fn get(&mut self, transfer: u64, offer: u64, offset: u64) -> Result<FileAnswer, ()> {
        let step = FileStep::Get {
            from: FileSource::Copied { offer, file: 0 },
            offset,
            max: None,
        };
        let id = self.step(transfer, &step);
        self.stepped(id).unwrap().map_err(|_| ())
    }

    fn piece(&mut self, transfer: u64) -> Option<Vec<u8>> {
        let id = self.step(transfer, &FileStep::Read);
        match self.stepped(id) {
            Some(Ok(FileAnswer::Data(data))) => Some(data),
            None => None,
            other => panic!("{other:?}"),
        }
    }

    /// Downloads a whole file that is there.
    fn download(&mut self, offer: u64) -> Vec<u8> {
        self.get(900 + offer, offer, 0).unwrap();
        let mut out = Vec::new();
        loop {
            let piece = self.piece(900 + offer).expect("it is whole");
            if piece.is_empty() {
                break;
            }
            out.extend(piece);
        }
        let id = self.step(900 + offer, &FileStep::Finish);
        match self.stepped(id) {
            Some(Ok(FileAnswer::Done { size, sha256, .. })) => {
                use sha2::Digest as _;
                assert_eq!(size, out.len() as u64);
                assert_eq!(sha256, Some(sha2::Sha256::digest(&out).into()));
            }
            other => panic!("{other:?}"),
        }
        out
    }
}

fn offered(path: &str, size: u64) -> OfferedFile {
    OfferedFile {
        path: path.into(),
        folder: false,
        size,
        modified_at: Some(1_700_000_000),
    }
}

#[test]
fn no_direction_no_drive() {
    assert!(Drive::new(FilesPolicy::default()).is_none());
}

#[test]
fn the_host_takes_or_refuses_the_drive() {
    for (status, upload) in [(SUCCESS, true), (ACCESS_DENIED, false)] {
        let mut host = Host::connecting(BOTH);
        host.handshake(status);
        assert!(
            matches!(&host.edge[..], [FromAdapter::FilesReady { upload: u, download: d, why, .. }]
                if *u == upload && *d == upload && why.is_none() == upload),
            "{:?}",
            host.edge
        );
    }
    // One that never opens it, once somebody is signed in.
    let mut host = Host::connecting(BOTH);
    assert_eq!(host.drive.deadline(), None);
    host.drive.signed_in(host.now);
    host.wait(READY_TIMEOUT);
    assert!(matches!(
        &host.edge[..],
        [FromAdapter::FilesReady { upload: false, download: false, why: Some(why), .. }]
            if why == "host_refuses"
    ));
    // And opens it after all.
    host.edge.clear();
    host.handshake(SUCCESS);
    assert!(matches!(
        &host.edge[..],
        [FromAdapter::FilesReady {
            upload: true,
            download: true,
            ..
        }]
    ));
}

#[test]
fn offered_files_are_listed_and_read() {
    let mut host = Host::new(BOTH);
    let big = 5 << 32;
    let did = host.drive.offered(
        1,
        &[
            offered("Report.docx", 10),
            offered("photos/2026/ünï 名.txt", big),
            OfferedFile {
                folder: true,
                ..offered("empty", 0)
            },
        ],
    );
    host.did(did);
    assert_eq!(host.names(""), ["empty", "photos", "Report.docx"]);
    assert_eq!(host.names("\\photos"), [".", "..", "2026"]);
    assert_eq!(
        host.list("\\photos\\2026", "*.txt"),
        [("ünï 名.txt".into(), big)]
    );
    assert_eq!(host.list("", "r*.DOCX"), [("Report.docx".into(), 10)]);
    assert_eq!(host.list("", "nothing"), []);

    let file = host
        .create("\\PHOTOS\\2026\\ÜNÏ 名.TXT", READ, OPEN, 0)
        .unwrap();
    let id = host.start_read(file, big - 4, 100);
    assert!(!host.done.contains_key(&id), "it waits for the page");
    assert_eq!(
        host.asks,
        [Ask {
            read: id,
            offer: 1,
            file: 1,
            offset: big - 4,
            len: 4
        }]
    );
    let did = host.drive.read_done(id, Some(b"last".to_vec()));
    host.did(did);
    assert_eq!(host.read_answer(id), (SUCCESS, b"last".to_vec()));
    assert_eq!(host.read(file, big, 100), (SUCCESS, vec![]));
    assert_eq!(host.read(file, u64::MAX, 100), (SUCCESS, vec![]));
    assert_eq!(host.read(file, 0, u32::MAX).0, INVALID_PARAMETER);

    // The page lost it; and a close gives up what still waits.
    let id = host.start_read(file, 0, 100);
    let did = host.drive.read_done(id, None);
    host.did(did);
    assert_eq!(host.read_answer(id).0, CANCELLED);
    let id = host.start_read(file, 0, 100);
    host.close(file);
    assert_eq!(host.read_answer(id).0, CANCELLED);
    assert_eq!(host.forgotten, [id]);

    let did = host.drive.withdrawn(1);
    host.did(did);
    assert_eq!(host.names(""), ["empty"]);
}

/// A host that asks for more than it takes: the rest waits, and takes no memory.
#[test]
fn reads_wait_for_the_host_to_take_their_answers() {
    let mut host = Host::new(BOTH);
    let did = host.drive.offered(1, &[offered("a", 1 << 40)]);
    host.did(did);
    let file = host.create("\\a", READ, OPEN, 0).unwrap();
    for i in 0..10 {
        host.start_read(file, i << 22, 1 << 22);
    }
    assert_eq!(host.asks.len(), 2, "8 MiB of them");
    let first = host.asks[0].read;
    let did = host.drive.read_done(first, Some(vec![0; 1 << 22]));
    host.did(did);
    let did = host.drive.start(8 << 20);
    host.did(did);
    assert_eq!(host.asks.len(), 2, "its answer isn't taken yet");
    let did = host.drive.start(0);
    host.did(did);
    assert_eq!(host.asks.len(), 3);
}

#[test]
fn offered_files_cannot_be_changed() {
    let mut host = Host::new(BOTH);
    let did = host
        .drive
        .offered(1, &[offered("a.txt", 3), offered("d/b.txt", 3)]);
    host.did(did);
    assert_eq!(host.create("\\a.txt", WRITE, OPEN, 0), Err(ACCESS_DENIED));
    assert_eq!(
        host.create("\\a.txt", READ, OVERWRITE_IF, 0),
        Err(ACCESS_DENIED)
    );
    assert_eq!(
        host.create("\\a.txt", READ, OPEN, DELETE_ON_CLOSE),
        Err(ACCESS_DENIED)
    );
    assert_eq!(host.create("\\a.txt", WRITE, CREATE, 0), Err(COLLISION));
    assert_eq!(host.rename("\\a.txt", "\\b.txt", false), ACCESS_DENIED);
    assert_eq!(host.rename("\\d", "\\e", false), ACCESS_DENIED);
    let file = host.create("\\a.txt", READ, OPEN, 0).unwrap();
    assert_eq!(host.delete(file), ACCESS_DENIED);
    assert_eq!(host.set_len(file, 0), ACCESS_DENIED);
    assert_eq!(host.write(file, 0, b"x"), ACCESS_DENIED);
    host.close(file);
    assert_eq!(host.names(""), ["a.txt", "d"]);

    // The same name offered again is the newer file; what the remote made keeps its name.
    host.save("\\mine.txt", b"x");
    let did = host
        .drive
        .offered(2, &[offered("a.txt", 9), offered("mine.txt", 1)]);
    host.did(did);
    assert_eq!(
        host.list("", "*"),
        [
            ("a.txt".into(), 9),
            ("d".into(), 0),
            ("mine (2).txt".into(), 1),
            ("mine.txt".into(), 1)
        ]
    );
}

#[test]
fn each_direction_alone() {
    let mut host = Host::new(FilesPolicy {
        upload: true,
        download: false,
    });
    assert_eq!(host.create("\\a", WRITE, CREATE, 0), Err(PROTECTED));
    assert_eq!(host.create("\\d", READ, CREATE, FOLDER), Err(PROTECTED));
    let mut host = Host::new(FilesPolicy {
        upload: false,
        download: true,
    });
    let did = host.drive.offered(1, &[offered("a", 1)]);
    host.did(did);
    assert_eq!(host.names(""), Vec::<String>::new());
}

/// As Explorer, `copy` and `robocopy` write: the length first, then pieces that overtake each
/// other, then the times.
#[test]
fn a_copy_out_reaches_the_person_whole() {
    let mut host = Host::new(BOTH);
    for len in [0usize, 1, 65_537, 1_000_000] {
        let data = pattern(0, len);
        let path = format!("\\copy {len}.bin");
        let file = host.create(&path, WRITE | READ, OVERWRITE_IF, 0).unwrap();
        assert_eq!(host.set_len(file, len as u64), SUCCESS);
        let mut pieces: Vec<(u64, &[u8])> = data
            .chunks(65_536)
            .enumerate()
            .map(|(i, c)| (i as u64 * 65_536, c))
            .collect();
        pieces.reverse();
        for (offset, piece) in pieces {
            assert_eq!(host.write(file, offset, piece), SUCCESS);
        }
        let mut times = vec![0; 16];
        times.extend(133_000_000_000_000_000i64.to_le_bytes());
        times.extend([0; 8]);
        times.extend(0x20u32.to_le_bytes());
        assert_eq!(host.set(file, 4, &times), SUCCESS);
        host.close(file);
        assert_eq!(host.copied(), [], "it settles first");
        host.wait(Duration::from_secs(1));
        let copied = host.copied();
        assert_eq!(
            copied,
            [(copied[0].0, format!("copy {len}.bin"), Some(len as u64))]
        );
        assert_eq!(host.download(copied[0].0), data);
        assert_eq!(host.list("", &path[1..]), [(path[1..].into(), len as u64)]);
    }
}

#[test]
fn a_long_file_streams_with_back_pressure() {
    let mut host = Host::new(BOTH);
    let total = 3 * WINDOW + 777;
    let file = host.create("\\big.iso", WRITE, CREATE, 0).unwrap();
    assert_eq!(host.set_len(file, total), SUCCESS);
    const PIECE: usize = 1 << 20;
    let (mut wrote, mut waiting) = (0u64, None);
    while waiting.is_none() {
        let id = host.start_write(file, wrote, &pattern(wrote, PIECE));
        if host.done.contains_key(&id) {
            assert_eq!(host.status(id), SUCCESS);
        } else {
            waiting = Some(id);
        }
        wrote += PIECE as u64;
    }
    assert_eq!(
        wrote,
        WINDOW + PIECE as u64,
        "the window, and one that waits"
    );
    let (offer, path, size) = host.copied().remove(0);
    assert_eq!((path.as_str(), size), ("big.iso", Some(total)));
    host.get(5, offer, 0).unwrap();
    let mut took = 0;
    loop {
        // Ahead of the host: the read waits for it, as its writes do for the reader.
        while waiting.is_none() && wrote < total {
            let n = (total - wrote).min(PIECE as u64) as usize;
            let id = host.start_write(file, wrote, &pattern(wrote, n));
            wrote += n as u64;
            if !host.done.contains_key(&id) {
                waiting = Some(id);
            }
        }
        if wrote == total && waiting.is_none() {
            break;
        }
        let piece = host.piece(5).unwrap();
        assert_eq!(piece, pattern(took, piece.len()));
        took += piece.len() as u64;
        if waiting.is_some_and(|id| host.done.contains_key(&id)) {
            waiting = None;
        }
        assert!(host.drive.load().2 <= WINDOW + (64 << 10));
    }
    host.close(file);
    // A browser that came back goes on where it was, and no earlier.
    assert!(host.get(6, offer, 0).is_err());
    host.get(6, offer, took).unwrap();
    while let Some(piece) = host.piece(6)
        && !piece.is_empty()
    {
        assert_eq!(piece, pattern(took, piece.len()));
        took += piece.len() as u64;
    }
    assert_eq!(took, total);
}

/// Windows has eight writes of 1 MiB out at once, and one may come after the six behind it.
#[test]
fn writes_overtake_each_other_as_windows_sends_them() {
    const MIB: usize = 1 << 20;
    let mut host = Host::new(BOTH);
    let file = host.create("\\big.bin", WRITE, CREATE, 0).unwrap();
    let total = 40 * MIB as u64;
    assert_eq!(host.set_len(file, total), SUCCESS);
    let late = [21, 23, 22, 20, 24, 25, 26, 19];
    let order = (0..19).chain(late).chain(27..40);
    let (mut ids, mut reading, mut took) = (Vec::new(), false, 0);
    for mib in order {
        let at = mib * MIB as u64;
        ids.push(host.start_write(file, at, &pattern(at, MIB)));
        if !reading && let Some((offer, ..)) = host.copied().first() {
            host.get(5, *offer, 0).unwrap();
            reading = true;
        }
        // The person takes what there is, all but the last of it.
        while reading && took + 2 * (MIB as u64) < at && mib < 19 {
            let piece = host.piece(5).unwrap();
            assert_eq!(piece, pattern(took, piece.len()));
            took += piece.len() as u64;
        }
    }
    while took < total {
        let piece = host.piece(5).unwrap();
        assert!(piece == pattern(took, piece.len()), "at {took}");
        took += piece.len() as u64;
    }
    for id in ids {
        assert_eq!(host.status(id), SUCCESS);
    }
    host.close(file);
    assert_eq!(host.notices(), Vec::<&str>::new());
}

/// `File.WriteAllBytes` is one write, of any length: answered once, when all of it is in.
#[test]
fn a_whole_file_in_one_write() {
    let mut host = Host::new(BOTH);
    let file = host.create("\\all.bin", WRITE, CREATE, 0).unwrap();
    let data = pattern(0, 5_000_000);
    let id = host.start_long_write(file, 0, &data, 0);
    assert!(!host.done.contains_key(&id), "it waits for the person");
    let offer = host.copied()[0].0;
    host.get(5, offer, 0).unwrap();
    let mut got = Vec::new();
    while got.len() < data.len() {
        got.extend(host.piece(5).unwrap());
    }
    assert!(got == data);
    let (status, body) = host.answer(id);
    assert_eq!(
        (status, &body[..4]),
        (SUCCESS, &5_000_000u32.to_le_bytes()[..])
    );
    host.close(file);
    // One behind another, to the file's end, and of a length the window takes whole.
    let file = host.create("\\two.bin", WRITE, CREATE, 0).unwrap();
    assert_eq!(host.write(file, 0, b"first"), SUCCESS);
    let id = host.start_long_write(file, u64::MAX, &data[..3_000_000], 0);
    assert_eq!(host.status(id), SUCCESS);
    host.close(file);
    host.wait(Duration::from_secs(1));
    let offer = host.copied().last().unwrap().0;
    let got = host.download(offer);
    assert!(got[..5] == *b"first" && got[5..] == data[..3_000_000]);
}

/// A save that failed is said, and never offered as a file.
#[test]
fn a_write_that_fails_leaves_no_file() {
    let mut host = Host::new(BOTH);
    let data = vec![7; 80 << 20];
    for (name, len, missing, why) in [
        // More than may wait, and one that breaks off.
        ("much", data.len(), 0, INSUFFICIENT),
        ("broken", 3 << 20, 100, INVALID_PARAMETER),
    ] {
        let file = host.create(&format!("\\{name}"), WRITE, CREATE, 0).unwrap();
        let id = host.start_long_write(file, 0, &data[..len], missing);
        assert_eq!(host.status(id), why, "{name}");
        host.close(file);
        host.wait(Duration::from_secs(5));
        let offers = host.copied();
        assert!(offers.iter().all(|(offer, ..)| host.gone(*offer)), "{name}");
        assert_eq!(host.names(""), Vec::<String>::new());
        assert_eq!(host.drive.load(), (0, 0, 0));
    }
    assert_eq!(host.notices(), ["much", "broken"]);
    // Nobody takes it: the one write fails in time, with all its parts.
    let file = host.create("\\slow", WRITE, CREATE, 0).unwrap();
    let id = host.start_long_write(file, 0, &data[..10 << 20], 0);
    assert!(!host.done.contains_key(&id));
    host.wait(TAKE_TIMEOUT);
    assert_eq!(host.status(id), CANCELLED);
    // Without the right to write, nothing is taken; and only a write is taken in parts.
    let id = host.start_long_write(99, 0, &data[..3 << 20], 0);
    assert_eq!(host.status(id), ACCESS_DENIED);
    let mut other = vec![0, 0, 0x30, 0, 1, 0, 0, 0, 0x72, 0x44, 0x52, 0x49];
    for field in [1u32, 0, 7, 0xA, 0] {
        other.extend(field.to_le_bytes());
    }
    other.extend([0; 100]);
    assert!(!host.channel.begin_large(&other));
}

/// A write missing before others is waited for, but not for good, nor at any distance.
#[test]
fn a_gap_nobody_fills() {
    let mut host = Host::new(BOTH);
    let file = host.create("\\gap", WRITE, CREATE, 0).unwrap();
    let id = host.start_write(file, 2 * WINDOW, b"x");
    host.wait(GAP_TIMEOUT - Duration::from_secs(1));
    assert!(!host.done.contains_key(&id));
    host.wait(Duration::from_secs(1));
    assert_eq!(host.status(id), CANCELLED);
    host.close(file);
    let file = host.create("\\far", WRITE, CREATE, 0).unwrap();
    assert_eq!(host.write(file, 5 * WINDOW, b"x"), CANCELLED);
    host.close(file);
    assert_eq!(host.notices(), ["gap", "far"]);
}

#[test]
fn a_reader_ahead_of_the_host_waits() {
    let mut host = Host::new(BOTH);
    let file = host.create("\\a.log", WRITE, CREATE, 0).unwrap();
    host.write(file, 0, &pattern(0, (WINDOW * 3 / 4) as usize / 2));
    host.write(
        file,
        WINDOW * 3 / 8,
        &pattern(WINDOW * 3 / 8, WINDOW as usize * 3 / 8),
    );
    let (offer, _, size) = host.copied().remove(0);
    assert_eq!(size, None);
    host.get(5, offer, 0).unwrap();
    let mut took = 0;
    while took < WINDOW * 3 / 4 {
        took += host.piece(5).unwrap().len() as u64;
    }
    let id = host.step(5, &FileStep::Read);
    assert!(host.stepped(id).is_none());
    host.write(file, took, b"more");
    assert!(matches!(host.stepped(id), Some(Ok(FileAnswer::Data(d))) if d == b"more"));
    let id = host.step(5, &FileStep::Read);
    host.close(file);
    assert!(matches!(host.stepped(id), Some(Ok(FileAnswer::Data(d))) if d.is_empty()));
}

#[test]
fn nobody_takes_it() {
    let mut host = Host::new(BOTH);
    let file = host.create("\\big", WRITE, CREATE, 0).unwrap();
    host.write(file, 0, &vec![1; MAX_WRITE]);
    host.write(file, MAX_WRITE as u64, &vec![1; MAX_WRITE]);
    let id = host.start_write(file, WINDOW, b"x");
    let offer = host.copied()[0].0;
    host.wait(TAKE_TIMEOUT - Duration::from_secs(1));
    assert!(!host.done.contains_key(&id));
    host.wait(Duration::from_secs(1));
    assert_eq!(host.status(id), CANCELLED);
    assert!(host.gone(offer));
    assert_eq!(host.notices(), ["big"]);
    assert_eq!(host.write(file, WINDOW, b"x"), CANCELLED);
    host.close(file);
    assert_eq!(host.names(""), Vec::<String>::new());
    assert_eq!(host.drive.load(), (0, 0, 0));
}

#[test]
fn the_person_declines_or_cancels() {
    let mut host = Host::new(BOTH);
    let file = host.create("\\big", WRITE, CREATE, 0).unwrap();
    host.write(file, 0, &vec![1; MAX_WRITE]);
    host.write(file, MAX_WRITE as u64, &vec![1; MAX_WRITE]);
    let offer = host.copied()[0].0;
    host.get(5, offer, 0).unwrap();
    assert!(host.piece(5).is_some());
    let id = host.step(5, &FileStep::Cancel);
    assert!(matches!(host.stepped(id), Some(Ok(FileAnswer::Cancelled))));
    let did = host.drive.declined(offer);
    host.did(did);
    assert_eq!(host.write(file, WINDOW, b"x"), CANCELLED);
    host.close(file);
    assert_eq!(host.names(""), Vec::<String>::new());
}

/// A file that came whole and that nobody took doesn't go unsaid, and the host finds it gone.
#[test]
fn a_whole_file_the_person_declines_leaves_the_drive() {
    let mut host = Host::new(BOTH);
    host.save("\\a", b"abc");
    host.save("\\b", b"abc");
    host.wait(Duration::from_secs(1));
    let copied = host.copied();
    let (a, b) = (copied[0].0, copied[1].0);
    assert_eq!(host.download(b), b"abc");
    for offer in [a, b] {
        let did = host.drive.declined(offer);
        host.did(did);
    }
    assert!(host.gone(a) && !host.gone(b));
    assert_eq!(host.notices(), ["a"]);
    assert_eq!(host.names(""), ["b"]);
}

/// A folder isn't renamed to where what it holds would be deeper, or its path longer, than a path
/// may be.
#[test]
fn renamed_folders_stay_within_a_paths_bounds() {
    let mut host = Host::new(BOTH);
    let mut chain = |top: &str, names: &str, deep: usize| {
        let mut path = String::new();
        for name in std::iter::once(top).chain(std::iter::repeat_n(names, deep - 1)) {
            path = format!("{path}\\{name}");
            let folder = host.create(&path, READ, CREATE, FOLDER).unwrap();
            host.close(folder);
        }
        path
    };
    let (long, short) = ("n".repeat(200), "s");
    let (a, b) = (chain("a", short, 40), chain("b", short, 24));
    let (c, d) = (chain("c", &long, 4), chain("d", &long, 3));
    assert_eq!(host.rename("\\b", &format!("{a}\\b"), false), SUCCESS);
    assert!(b.starts_with("\\b"));
    assert_eq!(host.rename("\\c", &format!("{a}\\c"), false), SUCCESS);
    assert_eq!(host.rename("\\a", &format!("{d}\\a"), false), NAME_INVALID);
    assert!(host.create(&format!("{a}{c}"), READ, OPEN, FOLDER).is_ok());
    assert_eq!(
        host.rename("\\d", &format!("{a}{c}\\d"), false),
        NAME_INVALID
    );
    assert_eq!(host.rename("\\a", "\\z", false), SUCCESS);
}

/// As Explorer leaves a copy its person cancels: marked deleted, then closed.
/// A page counts up to 2^53 - 1.
#[test]
fn a_length_no_page_can_count_is_not_told() {
    let mut host = Host::new(BOTH);
    for (name, len, told) in [
        ("most", (1 << 53) - 1, Some((1 << 53) - 1)),
        ("more", 1 << 53, None),
        ("all", i64::MAX as u64, None),
    ] {
        let file = host.create(&format!("\\{name}"), WRITE, CREATE, 0).unwrap();
        assert_eq!(host.set_len(file, len), SUCCESS);
        host.write(file, 0, &vec![1; MAX_WRITE]);
        host.write(file, MAX_WRITE as u64, &vec![1; MAX_WRITE]);
        assert_eq!(host.copied().last().unwrap().2, told, "{name}");
    }
}

#[test]
fn a_copy_cancelled_there_is_gone() {
    let mut host = Host::new(BOTH);
    let file = host.create("\\big", WRITE, CREATE, 0).unwrap();
    host.set_len(file, WINDOW * 2);
    host.write(file, 0, &vec![1; MAX_WRITE]);
    host.write(file, MAX_WRITE as u64, &vec![1; MAX_WRITE]);
    let offer = host.copied()[0].0;
    host.get(5, offer, 0).unwrap();
    for _ in 0..WINDOW as usize / salsa_ipc::FILE_PIECE {
        host.piece(5).unwrap();
    }
    let id = host.step(5, &FileStep::Read);
    assert_eq!(host.delete(file), SUCCESS);
    host.close(file);
    assert!(matches!(host.stepped(id), Some(Err(_))));
    assert!(host.gone(offer));
    assert_eq!(host.names(""), Vec::<String>::new());
    // And one that just stops isn't passed off as whole.
    let file = host.create("\\half", WRITE, CREATE, 0).unwrap();
    host.set_len(file, 100);
    host.write(file, 0, &[1; 99]);
    host.close(file);
    host.wait(Duration::from_secs(1));
    assert_eq!(host.copied(), []);
    assert_eq!(host.notices(), ["half"]);
}

/// As Word saves: a new file beside the old, the old put aside, the new in its place, the old
/// deleted. The person sees the document each time, and nothing else.
#[test]
fn a_save_through_a_temporary_file() {
    let mut host = Host::new(BOTH);
    host.save("\\~$doc.docx", b"owner");
    host.save("\\doc.docx", b"one");
    host.wait(Duration::from_secs(2));
    let copied = host.copied();
    assert_eq!(copied, [(copied[0].0, "doc.docx".into(), Some(3))]);
    assert_eq!(host.download(copied[0].0), b"one");

    host.save("\\~WRD0001.tmp", b"two!");
    host.wait(Duration::from_secs(5));
    assert_eq!(host.copied(), []);
    assert_eq!(host.rename("\\doc.docx", "\\~WRL0002.tmp", false), SUCCESS);
    assert_eq!(host.rename("\\~WRD0001.tmp", "\\doc.docx", false), SUCCESS);
    let old = host
        .create("\\~WRL0002.tmp", READ, OPEN, DELETE_ON_CLOSE)
        .unwrap();
    host.close(old);
    host.wait(Duration::from_secs(2));
    let again = host.copied();
    assert_eq!(again, [(again[0].0, "doc.docx".into(), Some(4))]);
    assert_ne!(again[0].0, copied[0].0);
    assert!(host.gone(copied[0].0));
    assert_eq!(host.download(again[0].0), b"two!");
    assert_eq!(host.names(""), ["doc.docx", "~$doc.docx"]);
}

/// As Notepad saves: the file dialog makes the file and deletes it; then the same file is
/// written, and written over.
#[test]
fn a_file_saved_again_is_a_new_version() {
    let mut host = Host::new(BOTH);
    let probe = host
        .create("\\n.txt", WRITE, CREATE, DELETE_ON_CLOSE)
        .unwrap();
    host.close(probe);
    let file = host.create("\\n.txt", WRITE | READ, OPEN_IF, 0).unwrap();
    host.write(file, 0, b"first version");
    host.set_len(file, 13);
    host.close(file);
    host.wait(Duration::from_secs(1));
    let first = host.copied();
    assert_eq!(first.len(), 1);
    assert_eq!(host.download(first[0].0), b"first version");

    let file = host.create("\\n.txt", WRITE | READ, OPEN_IF, 0).unwrap();
    assert_eq!(host.read(file, 0, 100).1, b"first version");
    host.write(file, 0, b"2nd");
    host.set_len(file, 3);
    host.close(file);
    host.wait(Duration::from_secs(1));
    let second = host.copied();
    assert_eq!(second.len(), 1);
    assert_ne!(second[0].0, first[0].0);
    assert_eq!(host.download(second[0].0), b"2nd");

    // Before the person took it, it stays the one file.
    host.save("\\n.txt", b"third");
    host.wait(Duration::from_secs(1));
    host.save("\\n.txt", b"fourth");
    host.wait(Duration::from_secs(1));
    let offers: Vec<u64> = host.copied().into_iter().map(|c| c.0).collect();
    assert_eq!(offers[0], offers[1]);
    assert_eq!(host.download(offers[0]), b"fourth");
}

#[test]
fn what_was_sent_cannot_be_rewritten() {
    let mut host = Host::new(BOTH);
    let file = host.create("\\a.zip", WRITE, CREATE, 0).unwrap();
    host.write(file, 0, &vec![1; MAX_WRITE]);
    host.write(file, MAX_WRITE as u64, &vec![1; MAX_WRITE]);
    let offer = host.copied()[0].0;
    host.get(5, offer, 0).unwrap();
    host.piece(5).unwrap();
    assert_eq!(host.write(file, 0, b"PK"), CANCELLED);
    assert_eq!(host.notices(), ["a.zip"]);
    let id = host.step(5, &FileStep::Read);
    assert!(matches!(host.stepped(id), Some(Err(_))));
    host.close(file);
}

#[test]
fn folders_are_made_renamed_and_removed() {
    let mut host = Host::new(BOTH);
    let d = host.create("\\d", READ, CREATE, FOLDER).unwrap();
    host.close(d);
    host.save("\\d\\a.txt", b"a");
    host.wait(Duration::from_secs(1));
    let offer = host.copied()[0].0;
    assert_eq!(host.rename("\\d", "\\D\\x", false), INVALID_PARAMETER);
    assert_eq!(host.rename("\\d", "\\e", false), SUCCESS);
    assert_eq!(host.copied(), [(offer, "e/a.txt".into(), Some(1))]);
    assert_eq!(host.names("\\e"), [".", "..", "a.txt"]);
    assert_eq!(
        host.create("\\d\\a.txt", READ, OPEN, 0),
        Err(PATH_NOT_FOUND)
    );
    let e = host.create("\\e", READ, OPEN, FOLDER).unwrap();
    assert_eq!(host.delete(e), NOT_EMPTY);
    let a = host
        .create("\\e\\a.txt", READ, OPEN, DELETE_ON_CLOSE)
        .unwrap();
    host.close(a);
    assert!(host.gone(offer));
    assert_eq!(host.delete(e), SUCCESS);
    host.close(e);
    assert_eq!(host.names(""), Vec::<String>::new());
}

#[test]
fn two_opens_of_a_file_and_names_windows_takes() {
    let mut host = Host::new(BOTH);
    let file = host.create("\\a", WRITE, CREATE, 0).unwrap();
    assert_eq!(host.create("\\a", WRITE, OVERWRITE_IF, 0), Err(SHARING));
    // As `ftruncate` comes from an xrdp host: the length through an open of its own.
    host.write(file, 0, b"longer");
    let second = host.create("\\a", 0x102, OPEN, 0).unwrap();
    assert_eq!(host.set_len(second, 4), SUCCESS);
    host.close(second);
    let other = host.create("\\a", READ, OPEN, 0).unwrap();
    assert_eq!(host.write(other, 0, b"x"), ACCESS_DENIED);
    assert_eq!(host.read(other, 0, 9).1, b"long");
    host.close(other);
    host.close(file);
    host.wait(Duration::from_secs(1));
    let offer = host.copied()[0].0;
    assert_eq!(host.download(offer), b"long");
    assert_eq!(
        host.create("\\a:Zone.Identifier", WRITE, CREATE, 0),
        Err(NAME_INVALID)
    );
    assert_eq!(host.create("\\..\\a", WRITE, CREATE, 0), Err(NAME_INVALID));
    assert_eq!(
        host.create("\\no\\a", WRITE, CREATE, 0),
        Err(PATH_NOT_FOUND)
    );
    assert_eq!(host.create("\\b", READ, OPEN, 0), Err(NO_SUCH_FILE));
}

#[test]
fn information_is_answered() {
    let mut host = Host::new(BOTH);
    let did = host.drive.offered(1, &[offered("a.txt", 5000)]);
    host.did(did);
    let file = host.create("\\a.txt", READ, OPEN, 0).unwrap();
    let (status, basic) = host.query(file, 4);
    assert_eq!((status, basic.len()), (SUCCESS, 36));
    // 1,700,000,000 s as a Windows time; archive, and not read-only.
    assert_eq!(
        basic[16..24],
        133_444_736_000_000_000i64.to_le_bytes(),
        "the offer's own time"
    );
    assert_eq!(basic[32..36], 0x20u32.to_le_bytes());
    let (_, standard) = host.query(file, 5);
    assert_eq!(standard[..8], 8192i64.to_le_bytes());
    assert_eq!(standard[8..16], 5000i64.to_le_bytes());
    assert_eq!(host.query(file, 35).1.len(), 8);
    let (_, open) = host.query(file, 34);
    assert_eq!(open.len(), 56);
    assert_eq!(open[40..48], 5000i64.to_le_bytes());
    assert_eq!(host.query(file, 9).0, 0xC000_0003);
    assert_eq!(host.query(77, 4).0, 0xC000_0008);

    // The volume: room for anything, and no FAT to limit a file to 4 GB.
    for (class, len) in [(1u32, 17 + 12), (3, 24), (4, 8), (5, 12 + 8), (7, 32)] {
        let mut body = class.to_le_bytes().to_vec();
        body.extend([0; 28]);
        let id = host.send(file, 10, 0, &body);
        let (status, body) = host.answer(id);
        assert_eq!(status, SUCCESS, "class {class}");
        assert!(body.len() >= len, "class {class}: {} bytes", body.len());
        if class == 3 {
            assert!(i64::from_le_bytes(body[12..20].try_into().unwrap()) > 1 << 30);
        }
    }
    // Locks are granted, an FSCTL isn't; a flush is.
    let mut lock = vec![0; 32];
    lock[0] = 2;
    lock[8..12].copy_from_slice(&1u32.to_le_bytes());
    lock.extend([1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    let id = host.send(file, 17, 0, &lock);
    assert_eq!(host.status(id), SUCCESS);
    let id = host.send(file, 9, 0, &[0; 32]);
    assert_eq!(host.status(id), SUCCESS);
    let mut control = vec![0; 32];
    control[8..12].copy_from_slice(&0x0009_003Cu32.to_le_bytes());
    let id = host.send(file, 14, 0, &control);
    assert_ne!(host.status(id), SUCCESS);
}

#[test]
fn a_watched_folder_says_when_it_changes() {
    let mut host = Host::new(BOTH);
    let root = host.create("\\", READ, OPEN, FOLDER).unwrap();
    let mut body = vec![0];
    body.extend(0x17u32.to_le_bytes());
    body.extend([0; 27]);
    let id = host.send(root, 12, 2, &body);
    assert!(!host.done.contains_key(&id));
    let did = host.drive.offered(1, &[offered("a", 1)]);
    host.did(did);
    assert_eq!(host.status(id), 0x10C);
    let id = host.send(root, 12, 2, &body);
    host.close(root);
    assert_eq!(host.status(id), CANCELLED);
}

/// A reconnect, or a host that starts its redirection again: what was whole is still there, and
/// what was half written is not.
#[test]
fn the_host_starts_again() {
    let mut host = Host::new(BOTH);
    host.save("\\whole", b"whole");
    let half = host.create("\\half", WRITE, CREATE, 0).unwrap();
    host.write(half, 0, b"ha");
    let did = host.drive.offered(1, &[offered("a", 1)]);
    host.did(did);
    let a = host.create("\\a", READ, OPEN, 0).unwrap();
    let read = host.start_read(a, 0, 1);
    host.channel = host.drive.channel("SALSA".into());
    host.handshake(SUCCESS);
    assert_eq!(host.forgotten, [read]);
    assert_eq!(host.names(""), ["a", "whole"]);
    assert_eq!(host.notices(), ["half"]);
    host.wait(Duration::from_secs(1));
    let offer = host.copied()[0].0;
    assert_eq!(host.download(offer), b"whole");
}

#[test]
fn many_files_waiting_stay_within_the_bound() {
    let mut host = Host::new(BOTH);
    let mut waited = 0;
    for i in 0..24 {
        let file = host.create(&format!("\\{i}"), WRITE, CREATE, 0).unwrap();
        for part in 0..2 {
            let id = host.start_write(file, part * MAX_WRITE as u64, &vec![1; MAX_WRITE]);
            if host.done.remove(&id).is_none() {
                waited += 1;
            }
        }
        assert!(host.drive.load().2 <= 4 * WINDOW);
    }
    // 16 MiB are held and 64 MiB wait; the last four files are refused.
    assert_eq!(waited, 32, "what may wait waits");
    assert_eq!(host.notices().len(), 4);
    // The person takes one: another goes in.
    let offers = host.copied();
    host.get(5, offers[0].0, 0).unwrap();
    while host.done.is_empty() {
        host.piece(5).unwrap();
    }
}

#[test]
fn a_message_that_cannot_be_read_fails_its_request_alone() {
    let mut host = Host::new(BOTH);
    // A create whose path is longer than the message.
    let mut body = vec![0; 28];
    body.extend(u32::MAX.to_le_bytes());
    let id = host.send(0, 0, 0, &body);
    assert_eq!(host.status(id), INVALID_PARAMETER);
    // No such function; one for a device that isn't there; nothing at all.
    let id = host.send(0, 99, 0, &[]);
    assert_eq!(host.status(id), INVALID_PARAMETER);
    assert!(refuse(&[0x72, 0x44, 0x52, 0x49, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_none());
    for junk in [&b""[..], b"rD", b"rDRI", b"xxxxxxxxxxxxxxxx"] {
        host.say(junk);
    }
    assert_eq!(host.names(""), Vec::<String>::new());
    // The same request id twice while the first waits.
    let did = host.drive.offered(1, &[offered("a", 1)]);
    host.did(did);
    let a = host.create("\\a", READ, OPEN, 0).unwrap();
    let id = host.start_read(a, 0, 1);
    host.next -= 1;
    host.start_read(a, 0, 1);
    assert_ne!(host.status(id), SUCCESS);
}
