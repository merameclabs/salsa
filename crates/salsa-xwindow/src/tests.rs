//! The X11 reads of [`super`]: the setup and property replies' parsing, and the window walk
//! against a fake X server on a socket pair.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;

use super::*;

const ROOT: u32 = 0x100;
const NET_WM_NAME: u32 = 300;
const UTF8_STRING: u32 = 301;
const COMPOUND_TEXT: u32 = 302;
const ATOMS: Atoms = Atoms {
    net_wm_name: NET_WM_NAME,
    utf8: UTF8_STRING,
    compound: COMPOUND_TEXT,
};

/// The `WM_NAME` xterm 411 writes for `-T 'Submit Wyślij Отправить 漢字 Ελληνικά CHG0001'` in a
/// UTF-8 locale (read from its window on Xvfb): Latin-2, ISO 8859-5, JIS X 0208 and ISO 8859-7.
const XTERM_TITLE: &[u8] = b"Submit Wy\x1b-B\xb6lij \x1b-L\xbe\xe2\xdf\xe0\xd0\xd2\xd8\xe2\xec \x1b$(B4A;z\x1b(B \x1b-F\xc5\xeb\xeb\xe7\xed\xe9\xea\xdc CHG0001";

/// A setup reply with `vendor`, `formats` pixmap formats and one screen whose root is `root`.
fn setup(vendor: &str, formats: usize, root: u32) -> Vec<u8> {
    let mut extra = vec![0u8; 32];
    extra[16..18].copy_from_slice(&(vendor.len() as u16).to_le_bytes());
    extra[20] = 1;
    extra[21] = formats as u8;
    extra.extend(vendor.as_bytes());
    extra.resize(32 + pad4(vendor.len()), 0);
    extra.extend(vec![0u8; 8 * formats]);
    let mut screen = vec![0u8; 40];
    screen[..4].copy_from_slice(&root.to_le_bytes());
    extra.extend(screen);
    let mut r = vec![1, 0, 11, 0, 0, 0];
    r.extend(((extra.len() / 4) as u16).to_le_bytes());
    r.extend(extra);
    r
}

/// A reply of `seq` whose 24 bytes after its header are `body`, and `more` after.
fn reply(seq: u16, byte1: u8, body: &[u8], more: &[u8]) -> Vec<u8> {
    let mut r = vec![1, byte1];
    r.extend(seq.to_le_bytes());
    r.extend(((pad4(more.len()) / 4) as u32).to_le_bytes());
    let mut b = body.to_vec();
    b.resize(24, 0);
    r.extend(b);
    r.extend(more);
    r.resize(32 + pad4(more.len()), 0);
    r
}

fn error(seq: u16) -> Vec<u8> {
    let mut r = vec![0, 3];
    r.extend(seq.to_le_bytes());
    r.resize(32, 0);
    r
}

/// A property reply: `kind`, format 8, `value`.
fn property(seq: u16, kind: u32, value: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend(kind.to_le_bytes());
    body.extend(0u32.to_le_bytes());
    body.extend((value.len() as u32).to_le_bytes());
    reply(seq, 8, &body, value)
}

#[test]
fn setup_root_skips_the_vendor_and_the_formats() {
    assert_eq!(
        setup_root(&setup("The X.Org Foundation", 7, 0x42b)),
        Ok(0x42b)
    );
    assert_eq!(setup_root(&setup("", 0, 7)), Ok(7));
    let mut refused = vec![0, 11, 11, 0, 0, 0, 4, 0];
    refused.extend(b"No protocol\0\0\0\0\0");
    assert_eq!(
        setup_root(&refused).unwrap_err(),
        "the X server refused the connection: No protocol"
    );
    assert_eq!(
        setup_root(&[2, 0, 0, 0, 0, 0, 0, 0]).unwrap_err(),
        "the X server wants authorization"
    );
}

#[test]
fn property_text_reads_utf8_and_latin1() {
    let utf8 = property(1, UTF8_STRING, "CHG0001 · Change desk".as_bytes());
    assert_eq!(
        property_text(&utf8, &ATOMS),
        Ok(Some("CHG0001 · Change desk".into()))
    );
    let latin1 = property(1, STRING, b"caf\xe9");
    assert_eq!(property_text(&latin1, &ATOMS), Ok(Some("café".into())));
    let none = property(1, 0, b"");
    assert_eq!(property_text(&none, &ATOMS), Ok(None));
    // Another type is UTF-8, or no text: never a mojibake.
    let other = property(1, 999, "Wyślij".as_bytes());
    assert_eq!(property_text(&other, &ATOMS), Ok(Some("Wyślij".into())));
    let other = property(1, 999, b"Wy\xb6lij");
    assert!(property_text(&other, &ATOMS).is_err());
}

#[test]
fn property_text_reads_compound_text_in_one_byte_sets() {
    // xterm's title less its Japanese: Latin-2, Cyrillic, Greek, each in the right half.
    let mut bytes = XTERM_TITLE.to_vec();
    let jis = bytes.windows(4).position(|w| w == b"\x1b$(B").unwrap();
    bytes.drain(jis..jis + 11);
    let reply = property(1, COMPOUND_TEXT, &bytes);
    assert_eq!(
        property_text(&reply, &ATOMS),
        Ok(Some("Submit Wyślij Отправить  Ελληνικά CHG0001".into()))
    );
    // Latin-1 first and after ESC - A, a UTF-8 segment, a direction.
    let mixed = b"caf\xe9 \x1b-L\xb4\x1b-A\xe9 \x1b%G\xe6\xbc\xa2\x1b%@ \x9b2]\xe9\x9b]";
    assert_eq!(text::compound_text(mixed), Ok("café Дé 漢 é".into()));
    // A UTF-8 segment with no end runs to the value's end.
    assert_eq!(text::compound_text(b"a\x1b%G\xc3\xa9"), Ok("aé".into()));
}

#[test]
fn compound_text_in_a_set_of_two_bytes_is_no_text() {
    let reply = property(1, COMPOUND_TEXT, XTERM_TITLE);
    let e = property_text(&reply, &ATOMS).unwrap_err();
    assert_eq!(e, "a character set not decoded (ESC $(B)");
    // A position a part has no character at, an unknown part, a cut escape.
    assert!(text::compound_text(b"\x1b-F\xae").is_err());
    assert!(text::compound_text(b"\x1b-Z\xe9").is_err());
    assert!(text::compound_text(b"abc\x1b").is_err());
    assert!(text::compound_text(b"\x1b%G\xff\x1b%@").is_err());
}

#[test]
fn clean_makes_controls_spaces_and_cuts() {
    assert_eq!(clean("a\nb\tc\u{7f}"), "a b c ");
    let long = "é".repeat(MAX_TITLE + 10);
    assert_eq!(clean(&long).chars().count(), MAX_TITLE);
}

/// A fake X server's windows: each one's parent, children and properties.
#[derive(Default, Clone)]
struct World {
    focus: u32,
    /// What QueryPointer finds under the pointer.
    under_pointer: u32,
    /// The top-level windows' rectangles (x, y, width, height), the topmost first.
    rects: Vec<((u16, u16, u16, u16), u32)>,
    parents: HashMap<u32, u32>,
    children: HashMap<u32, Vec<u32>>,
    names: HashMap<(u32, u32), (u32, Vec<u8>)>,
    /// Send an event before each reply, as a server may.
    events: bool,
    /// The `MIT-MAGIC-COOKIE-1` the server wants, when it wants one.
    cookie: Option<Vec<u8>>,
    /// A slow link's round trip: the answers to the requests that came together wait this long.
    rtt: Option<std::time::Duration>,
}

impl World {
    fn window(mut self, w: u32, parent: u32) -> Self {
        self.parents.insert(w, parent);
        self.children.entry(parent).or_default().push(w);
        self
    }

    fn named(self, w: u32, property: u32, kind: u32, title: &str) -> Self {
        let bytes = if kind == STRING {
            title.chars().map(|c| c as u8).collect()
        } else {
            title.as_bytes().to_vec()
        };
        self.named_bytes(w, property, kind, &bytes)
    }

    fn named_bytes(mut self, w: u32, property: u32, kind: u32, bytes: &[u8]) -> Self {
        self.names.insert((w, property), (kind, bytes.to_vec()));
        self
    }

    /// A top-level window at (x, y), width × height, above those placed before.
    fn at(mut self, w: u32, rect: (u16, u16, u16, u16)) -> Self {
        self.rects.insert(0, (rect, w));
        self.window(w, ROOT)
    }

    /// Serves one connection on `s` until it closes.
    fn serve(self, mut s: UnixStream) {
        let Some((name, data)) = hello(&mut s) else {
            return;
        };
        if let Some(cookie) = &self.cookie
            && (name != MIT_MAGIC_COOKIE || data != *cookie)
        {
            let mut refused = vec![0, 11, 11, 0, 0, 0, 4, 0];
            refused.extend(b"No protocol\0\0\0\0\0");
            s.write_all(&refused).unwrap();
            return;
        }
        s.write_all(&setup("fake", 2, ROOT)).unwrap();
        let mut seq: u16 = 0;
        let mut link = Link {
            s,
            got: Vec::new(),
            batch: Vec::new(),
            rtt: self.rtt,
        };
        loop {
            let Some(head) = link.take(4) else {
                return;
            };
            let len = usize::from(u16::from_le_bytes([head[2], head[3]])) * 4;
            let body = link.take(len - 4).unwrap();
            seq += 1;
            let word = |i: usize| u32::from_le_bytes(body[i..i + 4].try_into().unwrap());
            let answer = match head[0] {
                16 => {
                    let n = usize::from(u16::from_le_bytes([body[0], body[1]]));
                    let atom = match &body[4..4 + n] {
                        b"_NET_WM_NAME" => NET_WM_NAME,
                        b"UTF8_STRING" => UTF8_STRING,
                        b"COMPOUND_TEXT" => COMPOUND_TEXT,
                        _ => 0,
                    };
                    reply(seq, 0, &atom.to_le_bytes(), &[])
                }
                43 => reply(seq, 0, &self.focus.to_le_bytes(), &[]),
                40 => {
                    assert_eq!((word(0), word(4)), (ROOT, ROOT));
                    let half = |i: usize| u16::from_le_bytes([body[i], body[i + 1]]);
                    let (x, y) = (half(8), half(10));
                    let child = self
                        .rects
                        .iter()
                        .find(|((rx, ry, w, h), _)| {
                            (*rx..rx + w).contains(&x) && (*ry..ry + h).contains(&y)
                        })
                        .map_or(0, |(_, w)| *w);
                    reply(seq, 1, &child.to_le_bytes(), &[])
                }
                38 => {
                    let mut b = ROOT.to_le_bytes().to_vec();
                    b.extend(self.under_pointer.to_le_bytes());
                    reply(seq, 1, &b, &[])
                }
                15 => {
                    let w = word(0);
                    match self.parents.get(&w).copied().or((w == ROOT).then_some(0)) {
                        None => error(seq),
                        Some(parent) => {
                            let kids = self.children.get(&w).cloned().unwrap_or_default();
                            let mut b = ROOT.to_le_bytes().to_vec();
                            b.extend(parent.to_le_bytes());
                            b.extend((kids.len() as u16).to_le_bytes());
                            let more: Vec<u8> = kids.iter().flat_map(|k| k.to_le_bytes()).collect();
                            reply(seq, 0, &b, &more)
                        }
                    }
                }
                20 => {
                    let (w, p) = (word(0), word(4));
                    if !self.parents.contains_key(&w) {
                        error(seq)
                    } else {
                        match self.names.get(&(w, p)) {
                            Some((kind, v)) => property(seq, *kind, v),
                            None => property(seq, 0, b""),
                        }
                    }
                }
                op => panic!("an unexpected request {op}"),
            };
            if self.events {
                let mut event = vec![12u8, 0];
                event.extend(seq.to_le_bytes());
                event.resize(32, 0);
                link.batch.extend(event);
            }
            link.batch.extend(answer);
        }
    }
}

/// A fake server's side of the connection: the requests read and not yet taken, and the answers
/// not yet sent, which go when the client has sent all it had (it waits for them), after `rtt`.
struct Link {
    s: UnixStream,
    got: Vec<u8>,
    batch: Vec<u8>,
    rtt: Option<std::time::Duration>,
}

impl Link {
    /// The next `n` bytes the client sent; `None` when it went away.
    fn take(&mut self, n: usize) -> Option<Vec<u8>> {
        let mut buf = [0u8; 4096];
        while self.got.len() < n {
            self.s.set_nonblocking(true).unwrap();
            let read = self.s.read(&mut buf);
            self.s.set_nonblocking(false).unwrap();
            let k = match read {
                Ok(0) => return None,
                Ok(k) => k,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    // Nothing more for now: the client waits for the answers.
                    if !self.batch.is_empty() {
                        if let Some(rtt) = self.rtt {
                            std::thread::sleep(rtt);
                        }
                        self.s.write_all(&std::mem::take(&mut self.batch)).ok()?;
                    }
                    match self.s.read(&mut buf) {
                        Ok(0) | Err(_) => return None,
                        Ok(k) => k,
                    }
                }
                Err(_) => return None,
            };
            self.got.extend(&buf[..k]);
        }
        Some(self.got.drain(..n).collect())
    }
}

/// A connection setup's request read from `s`: its authorization's name and data. `None` when the
/// client went away first.
fn hello(s: &mut UnixStream) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut head = [0u8; 12];
    s.read_exact(&mut head).ok()?;
    assert_eq!(head[..4], [b'l', 0, 11, 0]);
    let (n, d) = (
        usize::from(u16::from_le_bytes([head[6], head[7]])),
        usize::from(u16::from_le_bytes([head[8], head[9]])),
    );
    let mut auth = vec![0u8; pad4(n) + pad4(d)];
    s.read_exact(&mut auth).ok()?;
    Some((auth[..n].to_vec(), auth[pad4(n)..pad4(n) + d].to_vec()))
}

/// Our end of a socket pair, as the reader takes it.
fn ours(s: UnixStream) -> tokio::net::UnixStream {
    s.set_nonblocking(true).unwrap();
    tokio::net::UnixStream::from_std(s).unwrap()
}

/// The title `world` gives an act that starts at `at`, read with `cookie`.
async fn read_with(world: World, cookie: Option<&[u8]>, at: Option<(u16, u16)>) -> Result<String> {
    let (theirs, mine) = UnixStream::pair().unwrap();
    let server = std::thread::spawn(move || world.serve(theirs));
    let title = title(ours(mine), cookie, at, Instant::now() + DEADLINE).await;
    server.join().unwrap();
    title
}

/// The title `world` gives an act that starts at `at`.
async fn read_in(world: World, at: Option<(u16, u16)>) -> Result<String> {
    read_with(world, None, at).await
}

/// The title of the window with the focus in `world`.
async fn title_in(world: World) -> String {
    read_in(world, None).await.unwrap()
}

#[tokio::test]
async fn an_act_that_starts_at_a_point_is_in_the_window_there() {
    // The focus (and the pointer) on a terminal; the act clicks in the browser's window beside it.
    let world = World {
        focus: FOCUS_POINTER_ROOT,
        under_pointer: 0x200,
        ..World::default()
    }
    .at(0x300, (0, 0, 1280, 800))
    .named(
        0x300,
        NET_WM_NAME,
        UTF8_STRING,
        "Submit CHG0001 for approval",
    )
    .at(0x200, (900, 600, 300, 100))
    .named(0x200, WM_NAME, STRING, "env");
    assert_eq!(title_in(world.clone()).await, "env");
    assert_eq!(
        read_in(world.clone(), Some((640, 400))).await.unwrap(),
        "Submit CHG0001 for approval"
    );
    // The topmost window at a point: the terminal over the browser.
    assert_eq!(
        read_in(world.clone(), Some((950, 650))).await.unwrap(),
        "env"
    );
    // With a window manager's focus elsewhere too.
    let focused = World {
        focus: 0x200,
        ..world.clone()
    };
    assert_eq!(
        read_in(focused, Some((10, 10))).await.unwrap(),
        "Submit CHG0001 for approval"
    );
    // A point on no window: the root, no title.
    let bare = World::default()
        .at(0x200, (0, 0, 100, 100))
        .named(0x200, WM_NAME, STRING, "x");
    assert_eq!(read_in(bare, Some((500, 500))).await.unwrap(), "");
}

#[tokio::test]
async fn a_title_that_isn_t_text_is_no_title() {
    // xterm's Japanese title: no text, not its parent's title nor a mojibake.
    let world = World {
        focus: 0x201,
        ..World::default()
    }
    .window(0x200, ROOT)
    .named(0x200, NET_WM_NAME, UTF8_STRING, "Parent")
    .window(0x201, 0x200)
    .named_bytes(0x201, WM_NAME, COMPOUND_TEXT, XTERM_TITLE);
    let e = read_in(world, None).await.unwrap_err();
    assert!(e.contains("not decoded"), "{e}");
}

#[tokio::test]
async fn the_focus_window_s_own_title() {
    let world = World {
        focus: 0x200,
        ..World::default()
    }
    .window(0x200, ROOT)
    .named(
        0x200,
        NET_WM_NAME,
        UTF8_STRING,
        "Submit CHG0001 · Change desk - Chromium",
    )
    .named(0x200, WM_NAME, STRING, "old");
    assert_eq!(
        title_in(world).await,
        "Submit CHG0001 · Change desk - Chromium"
    );
}

#[tokio::test]
async fn with_the_focus_on_the_pointer_the_window_under_it() {
    for focus in [FOCUS_POINTER_ROOT, ROOT] {
        let world = World {
            focus,
            under_pointer: 0x300,
            events: true,
            ..World::default()
        }
        .window(0x200, ROOT)
        .named(0x200, NET_WM_NAME, UTF8_STRING, "xterm")
        .window(0x300, ROOT)
        .named(0x300, WM_NAME, STRING, "café");
        assert_eq!(title_in(world).await, "café");
    }
}

#[tokio::test]
async fn a_child_window_takes_its_ancestor_s_title() {
    let world = World {
        focus: 0x202,
        ..World::default()
    }
    .window(0x200, ROOT)
    .named(0x200, NET_WM_NAME, UTF8_STRING, "Top")
    .window(0x201, 0x200)
    .window(0x202, 0x201);
    assert_eq!(title_in(world).await, "Top");
}

#[tokio::test]
async fn a_frame_takes_its_client_s_title() {
    // A window manager's frame under the pointer, the client's window inside it.
    let world = World {
        focus: FOCUS_POINTER_ROOT,
        under_pointer: 0x400,
        ..World::default()
    }
    .window(0x400, ROOT)
    .window(0x401, 0x400)
    .window(0x402, 0x400)
    .named(0x402, NET_WM_NAME, UTF8_STRING, "Client");
    assert_eq!(title_in(world).await, "Client");
}

#[tokio::test]
async fn a_frame_s_client_is_found_in_a_few_round_trips_over_a_slow_link() {
    // A window manager's frame with 30 decorations, and the client inside one of them, at the
    // point: 200 ms a round trip. One request at a time, it would take 90 round trips (18 s).
    let mut world = World {
        focus: FOCUS_POINTER_ROOT,
        rtt: Some(std::time::Duration::from_millis(200)),
        ..World::default()
    }
    .at(0x400, (0, 0, 1280, 800));
    for d in 0..30 {
        world = world.window(0x500 + d, 0x400);
    }
    world = world.window(0x600, 0x400).window(0x601, 0x600).named(
        0x601,
        NET_WM_NAME,
        UTF8_STRING,
        "Submit CHG0001 for approval",
    );
    let started = Instant::now();
    assert_eq!(
        read_in(world, Some((10, 10))).await,
        Ok("Submit CHG0001 for approval".into())
    );
    // Setup, the atoms, the point, the frame, then two levels: six round trips.
    assert!(
        started.elapsed() < std::time::Duration::from_millis(1500),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn no_focus_no_window_or_a_gone_one_is_empty() {
    let none = World {
        focus: FOCUS_NONE,
        ..World::default()
    };
    assert_eq!(title_in(none).await, "");
    let root_only = World {
        focus: FOCUS_POINTER_ROOT,
        under_pointer: 0,
        ..World::default()
    };
    assert_eq!(title_in(root_only).await, "");
    let gone = World {
        focus: 0x999,
        ..World::default()
    };
    assert_eq!(title_in(gone).await, "");
}

#[tokio::test]
async fn a_server_that_wants_a_cookie_is_read_with_it() {
    let cookie = b"0123456789abcdef".to_vec();
    let world = World {
        focus: 0x200,
        cookie: Some(cookie.clone()),
        ..World::default()
    }
    .window(0x200, ROOT)
    .named(0x200, WM_NAME, STRING, "Locked");
    assert_eq!(
        read_with(world.clone(), Some(&cookie), None).await,
        Ok("Locked".into())
    );
    assert_eq!(
        read_with(world.clone(), None, None).await.unwrap_err(),
        "the X server refused the connection: No protocol"
    );
    assert!(
        read_with(world, Some(b"fedcba9876543210"), None)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_silent_server_is_given_up_at_the_deadline() {
    let (_theirs, mine) = UnixStream::pair().unwrap();
    let started = Instant::now();
    let e = title(ours(mine), None, None, started + Duration::from_millis(200))
        .await
        .unwrap_err();
    assert_eq!(e, "no answer by the read's deadline");
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[tokio::test]
async fn a_reply_longer_than_the_most_is_refused_unread() {
    // A peer on the display's socket says its reply is 16 GiB long: an error, not an allocation.
    let (mine, mut theirs) = UnixStream::pair().unwrap();
    let server = std::thread::spawn(move || {
        hello(&mut theirs).unwrap();
        theirs.write_all(&setup("fake", 0, ROOT)).unwrap();
        let mut request = [0u8; 4];
        theirs.read_exact(&mut request).unwrap();
        let mut huge = reply(1, 0, &[], &[]);
        huge[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        theirs.write_all(&huge).unwrap();
    });
    let mut x = Conn::setup(ours(mine), None, Instant::now() + DEADLINE)
        .await
        .unwrap();
    let e = x.ask(&[43, 0, 1, 0]).await.unwrap_err();
    assert!(e.contains("at most 1048576"), "{e}");
    server.join().unwrap();
}
