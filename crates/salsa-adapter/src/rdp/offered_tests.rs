//! [`Offers`] against a page that answers each ask from a file's bytes, which a formula makes.

use super::*;
use salsa_ipc::JobErrorCode;

/// The byte of every test file at `at`: no piece of it is another's.
fn byte(at: u64) -> u8 {
    (at ^ (at >> 8) ^ (at >> 18).wrapping_mul(31)) as u8
}

fn bytes(from: u64, len: u64) -> Vec<u8> {
    (from..from + len).map(byte).collect()
}

fn file(path: &str, size: u64) -> OfferedFile {
    OfferedFile {
        path: path.to_owned(),
        folder: false,
        size,
        modified_at: None,
    }
}

struct Ask {
    id: u64,
    offer: u64,
    file: u32,
    offset: u64,
    len: u32,
}

/// The offers, and the asks they made that the page hasn't answered.
struct Page {
    offers: Offers<u32>,
    asks: VecDeque<Ask>,
    /// Every ask made, in order, as its offer, file and offset.
    made: Vec<(u64, u32, u64)>,
    done: HashMap<u32, Result<Vec<u8>, ()>>,
    now: Instant,
}

impl Page {
    fn new(files: &[OfferedFile]) -> Self {
        let mut offers = Offers::default();
        offers.offer(1, files);
        Self {
            offers,
            asks: VecDeque::new(),
            made: Vec::new(),
            done: HashMap::new(),
            now: Instant::now(),
        }
    }

    fn read(&mut self, token: u32, offer: u64, file: u32, offset: u64, len: u32) {
        self.offers.read(token, offer, file, offset, len, self.now);
        self.settle();
    }

    fn settle(&mut self) {
        for m in self.offers.out() {
            match m {
                FromAdapter::FileWanted {
                    id,
                    offer,
                    file,
                    offset,
                    len,
                } => {
                    assert!(len > 0 && u64::from(len) <= PIECE && offset % PIECE == 0);
                    self.made.push((offer, file, offset));
                    self.asks.push_back(Ask {
                        id,
                        offer,
                        file,
                        offset,
                        len,
                    });
                }
                FromAdapter::FileUnwanted { id } => self.asks.retain(|a| a.id != id),
                other => panic!("{other:?}"),
            }
        }
        for (token, result) in self.offers.done() {
            assert!(self.done.insert(token, result).is_none(), "{token} twice");
        }
        assert!(self.asks.len() <= ASKS);
        assert!(self.offers.held.len() + self.offers.asked.len() <= CACHE);
    }

    fn answer(&mut self, ask: &Ask) {
        let data = bytes(ask.offset, ask.len.into());
        self.offers.bytes(ask.id, Ok(FileBytes(data)), self.now);
        self.settle();
    }

    /// The page answers, oldest ask first, until nothing is asked.
    fn serve(&mut self) {
        while let Some(ask) = self.asks.pop_front() {
            self.answer(&ask);
        }
    }

    fn got(&mut self, token: u32) -> Vec<u8> {
        self.done.remove(&token).expect("answered").expect("bytes")
    }
}

fn error() -> JobError {
    JobError {
        code: JobErrorCode::TargetUnavailable,
        message: "the page is gone".to_owned(),
    }
}

#[test]
fn a_read_of_any_range_has_its_bytes() {
    let size = 3 * PIECE + 77;
    let mut page = Page::new(&[file("a", size), file("empty", 0)]);
    for (token, (offset, len)) in [
        (0, 1),
        (0, 65_536),
        (PIECE - 1, 2),
        (PIECE, PIECE),
        (5, 2 * PIECE),
        (size - 1, 1),
        (size - 5, 4096),
    ]
    .into_iter()
    .enumerate()
    {
        let token = token as u32;
        page.read(token, 1, 0, offset, len as u32);
        page.serve();
        assert_eq!(page.got(token), bytes(offset, len.min(size - offset)));
    }
    // At the end and past it, and an empty file: no bytes, and nothing asked.
    page.made.clear();
    page.read(50, 1, 0, size, 10);
    page.read(51, 1, 0, u64::MAX, 10);
    page.read(52, 1, 1, 0, 10);
    for token in 50..53 {
        assert!(page.got(token).is_empty());
    }
    assert!(page.made.is_empty());
}

#[test]
fn offsets_past_4_gib_and_a_longer_read_than_the_most() {
    let size = 6 << 30;
    let mut page = Page::new(&[file("big", size)]);
    let offset = (5 << 30) + 123;
    page.read(1, 1, 0, offset, u32::MAX);
    page.serve();
    assert_eq!(page.got(1), bytes(offset, MAX_READ.into()));
}

#[test]
fn a_sequential_reader_is_read_ahead_and_each_piece_asked_once() {
    let size = 40 * PIECE + 9;
    let mut page = Page::new(&[file("a", size)]);
    let mut most = 0;
    for (token, at) in (0..size).step_by(65_536).enumerate() {
        let token = token as u32;
        page.read(token, 1, 0, at, 65_536);
        most = most.max(page.asks.len());
        while !page.done.contains_key(&token) {
            let ask = page.asks.pop_front().expect("an ask is out");
            page.answer(&ask);
        }
        assert_eq!(page.got(token), bytes(at, 65_536.min(size - at)));
    }
    assert!(most >= 4, "read {most} pieces ahead");
    let asked: HashSet<_> = page.made.iter().collect();
    assert_eq!(asked.len(), page.made.len(), "a piece was asked for twice");
    assert_eq!(page.made.len() as u64, size.div_ceil(PIECE));
}

#[test]
fn several_reads_in_flight_answered_out_of_order() {
    let mut page = Page::new(&[file("a", 64 * PIECE), file("b", 64 * PIECE)]);
    for i in 0..6 {
        page.read(i, 1, i % 2, u64::from(i) * 200_000, 200_000);
    }
    // The page's answers come newest first.
    while let Some(ask) = page.asks.pop_back() {
        page.answer(&ask);
    }
    for i in 0..6 {
        assert_eq!(page.got(i), bytes(u64::from(i) * 200_000, 200_000));
    }
}

/// More large reads than the cache holds, all at once: each ends, and the bound holds
/// ([`Page::settle`] looks at it after every step).
#[test]
fn many_large_reads_all_end_within_the_bound() {
    let files: Vec<_> = (0..12).map(|i| file(&format!("f{i}"), 1 << 33)).collect();
    let mut page = Page::new(&files);
    for i in 0..12 {
        page.read(i, 1, i, 1000, MAX_READ);
    }
    page.serve();
    for i in 0..12 {
        assert_eq!(page.got(i), bytes(1000, MAX_READ.into()));
    }
}

#[test]
fn a_seek_takes_back_what_was_asked_ahead() {
    let mut page = Page::new(&[file("a", 1 << 32)]);
    for i in 0..4u32 {
        page.read(i, 1, 0, u64::from(i) * PIECE, PIECE as u32);
        let ask = page.asks.pop_front().expect("an ask is out");
        page.answer(&ask);
    }
    assert!(!page.asks.is_empty(), "read ahead");
    let far = 1 << 31;
    page.read(10, 1, 0, far, 10);
    assert_eq!(page.asks.len(), 1);
    assert_eq!(page.asks[0].offset, far);
    page.serve();
    assert_eq!(page.got(10), bytes(far, 10));
}

#[test]
fn a_failed_or_short_piece_fails_its_reads_alone() {
    let mut page = Page::new(&[file("a", 1 << 30), file("b", 100)]);
    page.read(1, 1, 0, 0, 10);
    page.read(2, 1, 1, 0, 100);
    let ask = page.asks.iter().position(|a| a.file == 0).expect("asked");
    let ask = page.asks.remove(ask).expect("there");
    page.offers.bytes(ask.id, Err(error()), page.now);
    page.settle();
    assert_eq!(page.done.remove(&1), Some(Err(())));
    page.serve();
    assert_eq!(page.got(2), bytes(0, 100));
    // Read again, it comes: a failure isn't kept. A piece shorter than asked is one.
    page.read(3, 1, 0, 0, 10);
    let ask = page.asks.pop_front().expect("asked again");
    page.offers
        .bytes(ask.id, Ok(FileBytes(vec![0; 9])), page.now);
    page.settle();
    assert_eq!(page.done.remove(&3), Some(Err(())));
}

#[test]
fn an_offer_ends_and_another_goes_on() {
    let mut page = Page::new(&[file("a", 1 << 20)]);
    page.offers.offer(2, &[file("b", 1 << 20)]);
    let generation = page.offers.generation();
    page.read(1, 1, 0, 0, 10);
    page.read(2, 2, 0, 0, 10);
    page.offers.end(1);
    page.settle();
    assert_eq!(page.done.remove(&1), Some(Err(())));
    assert_ne!(page.offers.generation(), generation);
    assert!(page.asks.iter().all(|a| a.offer == 2), "asks taken back");
    page.serve();
    assert_eq!(page.got(2), bytes(0, 10));
    page.read(3, 1, 0, 0, 10);
    assert_eq!(page.done.remove(&3), Some(Err(())));
}

#[test]
fn a_read_fails_when_nothing_comes_and_not_while_something_does() {
    let mut page = Page::new(&[file("a", 1 << 30)]);
    page.read(1, 1, 0, 0, (2 * PIECE) as u32);
    let first = page.asks.pop_front().expect("asked");
    page.now += TIMEOUT - Duration::from_secs(1);
    page.offers.tick(page.now);
    page.answer(&first);
    page.now += TIMEOUT - Duration::from_secs(1);
    page.offers.tick(page.now);
    page.settle();
    assert!(page.done.is_empty(), "bytes came meanwhile");
    page.now += Duration::from_secs(1);
    assert_eq!(page.offers.deadline(), Some(page.now));
    page.offers.tick(page.now);
    page.settle();
    assert_eq!(page.done.remove(&1), Some(Err(())));
    assert!(page.asks.is_empty() && page.offers.deadline().is_none());
}

#[test]
fn a_forgotten_read_is_not_answered() {
    let mut page = Page::new(&[file("a", 1 << 30)]);
    page.read(1, 1, 0, 1 << 29, 10);
    page.read(2, 1, 0, 0, 10);
    page.offers.forget(|token| token == 1, page.now);
    page.settle();
    page.serve();
    assert!(!page.done.contains_key(&1));
    assert_eq!(page.got(2), bytes(0, 10));
}

#[test]
fn names_are_legal_for_windows() {
    for (name, want) in [
        ("ünï 名.txt", "ünï 名.txt"),
        ("it's.txt", "it's.txt"),
        ("a\"b<c>:d|e?f*.txt", "a_b_c__d_e_f_.txt"),
        ("back\\slash", "back_slash"),
        ("dots...", "dots"),
        ("space ", "space"),
        ("..", "_"),
        ("", "_"),
        ("con", "_con"),
        ("NUL.tar.gz", "_NUL.tar.gz"),
        ("aux .txt", "_aux .txt"),
        ("console.log", "console.log"),
        ("gpj\u{202e}.exe", "gpj_.exe"),
        ("tab\there\0", "tab_here_"),
        (".profile", ".profile"),
    ] {
        assert_eq!(legal(name), want, "{name:?}");
    }
}

fn placed(files: &[(&str, bool)]) -> Vec<Option<String>> {
    there(files.iter().copied())
}

#[test]
fn paths_stay_apart_and_inside_their_folders() {
    let paths = placed(&[
        ("a:b", true),
        ("a?b/x.txt", false),
        ("a:b/x.txt", false),
        ("a:b/X.TXT", false),
        ("a:b/sub/../y", false),
        ("new/deep/z", false),
        ("new", true),
        ("same.tar", false),
        ("same.tar", false),
    ]);
    let paths: Vec<&str> = paths
        .iter()
        .map(|p| p.as_deref().expect("placed"))
        .collect();
    assert_eq!(
        paths,
        [
            "a_b",
            "a_b (2)\\x.txt",
            "a_b\\x.txt",
            "a_b\\X (2).TXT",
            "a_b\\sub\\_\\y",
            "new\\deep\\z",
            "new",
            "same.tar",
            "same (2).tar",
        ]
    );
}

#[test]
fn a_long_name_is_cut_and_keeps_its_ending() {
    let long = format!("{}.docx", "😀".repeat(200));
    let paths = placed(&[(&long, false), (&long, false)]);
    for (path, end) in paths.iter().zip(["😀.docx", "😀 (2).docx"]) {
        let path = path.as_deref().expect("placed");
        assert!(units(path) <= 255 && path.ends_with(end), "{path}");
    }
    let deep = format!("{}/x", vec!["folder"; 50].join("/"));
    assert_eq!(placed(&[(&deep, false)]), [None]);
}
