//! The computer's screen in another process: how the Windows service's client, which holds the
//! link and every session, reads the screen and types through the helper in the console's session
//! ([`crate::service`]). Windows ends the console's session, and every process in it, as it moves
//! the console to another (a sign-in to an account that is signed in already over RDP, a sign-out):
//! the helper goes and a new one comes, and the sessions stay, on the picture they had meanwhile.
//!
//! - **The pipe** ([`Pipe`]; the tests' is a socket) carries [`REQUEST`]-byte requests one way: an
//!   op, the number of the session's screen, and the op's own bytes. Only a capture is answered:
//!   with the rows that changed since that screen's last answer, or all of them where the asker
//!   has no such picture.
//! - **The client's end** ([`Helper`]) is one for the process, taken by one session at a time. A
//!   failure drops the connection, and the next capture takes the next helper's.
//! - **While no helper answers** a session keeps its last picture and its input goes nowhere, for
//!   [`GONE`] at most: then it ends, since what it shows is no longer the computer's.

use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::desktop::{Frame, Screen};

/// How long a session goes on with no helper to read its screen, and a new one waits for its first.
pub const GONE: Duration = Duration::from_secs(30);

/// A request's length: the op, the screen's number (LE), and six bytes of the op's own.
const REQUEST: usize = 11;
const CAPTURE: u8 = 1;
const KEY: u8 = 2;
const POINTER: u8 = 3;
const CLOSE: u8 = 4;

/// A capture's answer: whether it was read, then the screen's width and height, and the first row
/// and the number of rows that follow, each a LE u16. A failure's is its message's length alone.
const ANSWER: usize = 9;
/// A side no screen exceeds: Salsa's own limit.
const MAX_SIDE: u16 = 8192;

/// A connection's bytes, whole or not at all.
pub trait Pipe: Send {
    fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()>;
    fn write_all(&mut self, buf: &[u8]) -> io::Result<()>;
}

/// The next helper's connection, waiting for it up to the time given.
type Accept = Box<dyn FnMut(Duration) -> io::Result<Box<dyn Pipe>> + Send>;

struct State {
    accept: Accept,
    pipe: Option<Box<dyn Pipe>>,
    /// Which connection this is, so that a screen knows its helper is another one.
    nth: u64,
}

impl State {
    /// The connection, taking the next helper's within `wait` when there is none.
    fn pipe(&mut self, wait: Duration) -> io::Result<(&mut Box<dyn Pipe>, u64)> {
        if self.pipe.is_none() {
            self.pipe = Some((self.accept)(wait)?);
            self.nth += 1;
        }
        let nth = self.nth;
        self.pipe
            .as_mut()
            .map(|pipe| (pipe, nth))
            .ok_or_else(|| io::ErrorKind::NotConnected.into())
    }
}

/// The helper, as the client's sessions reach it.
#[derive(Clone)]
pub struct Helper(Arc<Mutex<State>>);

impl Helper {
    pub fn new(accept: impl FnMut(Duration) -> io::Result<Box<dyn Pipe>> + Send + 'static) -> Self {
        Self(Arc::new(Mutex::new(State {
            accept: Box::new(accept),
            pipe: None,
            nth: 0,
        })))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A session's screen.
    pub fn screen(&self) -> Remote {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        Remote {
            helper: self.clone(),
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            shows: None,
            gone: None,
        }
    }
}

/// A session's screen, read and driven through the [`Helper`].
pub struct Remote {
    helper: Helper,
    id: u32,
    /// The connection whose last answer the session's picture is.
    shows: Option<u64>,
    /// Since when no helper answers.
    gone: Option<Instant>,
}

impl Remote {
    fn request(&self, op: u8, rest: [u8; 6]) -> [u8; REQUEST] {
        let mut out = [0; REQUEST];
        out[0] = op;
        out[1..5].copy_from_slice(&self.id.to_le_bytes());
        out[5..].copy_from_slice(&rest);
        out
    }

    /// Input goes to the helper there is, or nowhere: typed later it would reach another desktop.
    fn send(&self, op: u8, rest: [u8; 6]) {
        let request = self.request(op, rest);
        let mut state = self.helper.lock();
        if let Some(pipe) = &mut state.pipe
            && pipe.write_all(&request).is_err()
        {
            state.pipe = None;
        }
    }

    fn read(&mut self, frame: &mut Frame, wait: Duration) -> io::Result<()> {
        let mut state = self.helper.lock();
        let (pipe, nth) = state.pipe(wait)?;
        let whole = self.shows != Some(nth);
        self.shows = None;
        let request = self.request(CAPTURE, [u8::from(whole), 0, 0, 0, 0, 0]);
        match answer(pipe.as_mut(), &request, whole, frame) {
            Ok(Ok(())) => {
                self.shows = Some(nth);
                Ok(())
            }
            // The helper couldn't read the screen; it is there.
            Ok(Err(why)) => Err(io::Error::other(why)),
            Err(e) => {
                state.pipe = None;
                Err(e)
            }
        }
    }
}

/// Asks for a capture and puts the answer into `frame`: the inner `Err` is the helper's own.
fn answer(
    pipe: &mut dyn Pipe,
    request: &[u8],
    whole: bool,
    frame: &mut Frame,
) -> io::Result<Result<(), String>> {
    pipe.write_all(request)?;
    let mut head = [0; ANSWER];
    pipe.read_exact(&mut head)?;
    let at = |i: usize| u16::from_le_bytes([head[1 + 2 * i], head[2 + 2 * i]]);
    let (width, height, first, rows) = (at(0), at(1), at(2), at(3));
    if head[0] == 0 {
        let mut why = vec![0; usize::from(width)];
        pipe.read_exact(&mut why)?;
        return Ok(Err(String::from_utf8_lossy(&why).into_owned()));
    }
    let same = (frame.width, frame.height) == (width, height);
    let all = (first, rows) == (0, height);
    if !(1..=MAX_SIDE).contains(&width)
        || !(1..=MAX_SIDE).contains(&height)
        || u32::from(first) + u32::from(rows) > u32::from(height)
        || !all && (whole || !same)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let row = usize::from(width);
    let mut bytes = vec![0; 4 * row * usize::from(rows)];
    pipe.read_exact(&mut bytes)?;
    frame.resize(width, height);
    let start = row * usize::from(first);
    for (pixel, bytes) in frame.pixels[start..]
        .iter_mut()
        .zip(bytes.as_chunks::<4>().0)
    {
        *pixel = u32::from_le_bytes(*bytes);
    }
    Ok(Ok(()))
}

impl Screen for Remote {
    fn capture(&mut self, frame: &mut Frame) -> io::Result<()> {
        let first = frame.pixels.is_empty();
        // A session that opens waits for the helper; one that has a picture looks again soon.
        let wait = if first { GONE } else { Duration::ZERO };
        match self.read(frame, wait) {
            Ok(()) => {
                self.gone = None;
                Ok(())
            }
            Err(e) if first => Err(e),
            Err(e) => {
                let since = *self.gone.get_or_insert_with(Instant::now);
                if since.elapsed() < GONE {
                    Ok(())
                } else {
                    Err(e)
                }
            }
        }
    }

    fn key(&mut self, keysym: u32, down: bool) {
        let [a, b, c, d] = keysym.to_le_bytes();
        self.send(KEY, [a, b, c, d, u8::from(down), 0]);
    }

    fn pointer(&mut self, mask: u8, x: u16, y: u16) {
        let ([a, b], [c, d]) = (x.to_le_bytes(), y.to_le_bytes());
        self.send(POINTER, [mask, a, b, c, d, 0]);
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.send(CLOSE, [0; 6]);
    }
}

/// A session's screen in the helper: its picture now, and the one last answered.
struct Served {
    screen: Box<dyn Screen>,
    now: Frame,
    sent: Frame,
}

/// The helper's end: serves the screens the client asks for, each opened by `open` at its first
/// request, until the connection ends.
pub fn serve(
    pipe: &mut dyn Pipe,
    mut open: impl FnMut() -> io::Result<Box<dyn Screen>>,
) -> io::Error {
    let mut screens: HashMap<u32, Served> = HashMap::new();
    let mut request = [0; REQUEST];
    loop {
        if let Err(e) = pipe.read_exact(&mut request) {
            return e;
        }
        let [op, a, b, c, d, rest @ ..] = request;
        let id = u32::from_le_bytes([a, b, c, d]);
        if op == CLOSE {
            screens.remove(&id);
            continue;
        }
        let opened = match screens.entry(id) {
            std::collections::hash_map::Entry::Occupied(e) => Ok(e.into_mut()),
            std::collections::hash_map::Entry::Vacant(e) => open().map(|screen| {
                e.insert(Served {
                    screen,
                    now: Frame::default(),
                    sent: Frame::default(),
                })
            }),
        };
        let answered = match (op, opened) {
            (CAPTURE, Ok(served)) => match served.screen.capture(&mut served.now) {
                Ok(()) => {
                    let out = changed(&served.now, &served.sent, rest[0] != 0);
                    served.sent.clone_from(&served.now);
                    pipe.write_all(&out)
                }
                Err(e) => pipe.write_all(&failure(&e)),
            },
            (CAPTURE, Err(e)) => pipe.write_all(&failure(&e)),
            (KEY, Ok(served)) => {
                let keysym = u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]);
                served.screen.key(keysym, rest[4] != 0);
                Ok(())
            }
            (POINTER, Ok(served)) => {
                let x = u16::from_le_bytes([rest[1], rest[2]]);
                let y = u16::from_le_bytes([rest[3], rest[4]]);
                served.screen.pointer(rest[0], x, y);
                Ok(())
            }
            _ => Ok(()),
        };
        if let Err(e) = answered {
            return e;
        }
    }
}

/// The answer for a screen that couldn't be read.
fn failure(e: &io::Error) -> Vec<u8> {
    let why = e.to_string();
    let why = &why.as_bytes()[..why.len().min(1024)];
    let mut out = vec![0; ANSWER];
    out[1..3].copy_from_slice(&(why.len() as u16).to_le_bytes());
    out.extend_from_slice(why);
    out
}

/// The answer that takes a picture from `sent` to `now`: from the first row that differs to the
/// last, or every row (`whole`, or another size).
fn changed(now: &Frame, sent: &Frame, whole: bool) -> Vec<u8> {
    let row = usize::from(now.width).max(1);
    let (first, end) = if whole || (now.width, now.height) != (sent.width, sent.height) {
        (0, usize::from(now.height))
    } else {
        let differs = |(a, b): (&[u32], &[u32])| a != b;
        let mut rows = now.pixels.chunks(row).zip(sent.pixels.chunks(row));
        match rows.clone().position(differs) {
            None => (0, 0),
            Some(first) => (first, rows.rposition(differs).unwrap_or(first) + 1),
        }
    };
    let pixels = &now.pixels[first * row..end * row];
    let mut out = Vec::with_capacity(ANSWER + 4 * pixels.len());
    out.push(1);
    for n in [now.width, now.height, first as u16, (end - first) as u16] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    for pixel in pixels {
        out.extend_from_slice(&pixel.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    use std::sync::mpsc;

    impl Pipe for TcpStream {
        fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()> {
            std::io::Read::read_exact(self, buf)
        }
        fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
            std::io::Write::write_all(self, buf)
        }
    }

    /// A console: its picture, and the input it got.
    #[derive(Clone, Default)]
    struct Console(Arc<Mutex<(Frame, Vec<String>)>>);

    impl Screen for Console {
        fn capture(&mut self, frame: &mut Frame) -> io::Result<()> {
            let shown = &self.0.lock().unwrap().0;
            if shown.width == 0 {
                return Err(io::Error::other("no picture"));
            }
            *frame = shown.clone();
            Ok(())
        }
        fn key(&mut self, keysym: u32, down: bool) {
            self.0
                .lock()
                .unwrap()
                .1
                .push(format!("key {keysym:#x} {down}"));
        }
        fn pointer(&mut self, mask: u8, x: u16, y: u16) {
            self.0
                .lock()
                .unwrap()
                .1
                .push(format!("pointer {mask} {x},{y}"));
        }
    }

    fn solid(width: u16, height: u16, colour: u32) -> Frame {
        Frame {
            width,
            height,
            pixels: vec![colour; usize::from(width) * usize::from(height)],
        }
    }

    /// A helper that serves `console`, and the connection to end it by.
    fn helper(at: std::net::SocketAddr, console: &Console) -> TcpStream {
        let stream = TcpStream::connect(at).unwrap();
        let (mut mine, console) = (stream.try_clone().unwrap(), console.clone());
        std::thread::spawn(move || serve(&mut mine, || Ok(Box::new(console.clone()))));
        stream
    }

    fn listen() -> (std::net::SocketAddr, Helper) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let at = listener.local_addr().unwrap();
        let accept = move |wait: Duration| -> io::Result<Box<dyn Pipe>> {
            let until = Instant::now() + wait;
            loop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_nonblocking(false)?;
                        return Ok(Box::new(stream));
                    }
                    Err(e) if Instant::now() >= until => return Err(e),
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        };
        (at, Helper::new(accept))
    }

    #[test]
    fn a_session_goes_on_when_the_console_moves() {
        let (at, client) = listen();
        let before = Console::default();
        before.0.lock().unwrap().0 = solid(8, 6, 1);
        let first = helper(at, &before);
        let (mut screen, mut frame) = (client.screen(), Frame::default());
        screen.capture(&mut frame).unwrap();
        assert_eq!(frame, solid(8, 6, 1));
        screen.key(0x61, true);
        // Only the rows that changed come, into the same picture.
        before.0.lock().unwrap().0.pixels[3 * 8 + 2] = 7;
        screen.capture(&mut frame).unwrap();
        assert_eq!(frame, before.0.lock().unwrap().0);
        assert_eq!(before.0.lock().unwrap().1, ["key 0x61 true"]);

        // The console moves: the helper ends, and the session keeps its picture. What is typed
        // meanwhile goes nowhere.
        first.shutdown(std::net::Shutdown::Both).unwrap();
        let stood = frame.clone();
        screen.capture(&mut frame).unwrap();
        screen.key(0x62, true);
        screen.capture(&mut frame).unwrap();
        assert_eq!(frame, stood);

        // The next helper's console is the same session's, whole and of its own size.
        let after = Console::default();
        after.0.lock().unwrap().0 = solid(10, 4, 2);
        let _second = helper(at, &after);
        let until = Instant::now() + Duration::from_secs(10);
        while frame == stood && Instant::now() < until {
            screen.capture(&mut frame).unwrap();
        }
        assert_eq!(frame, solid(10, 4, 2));
        screen.pointer(1, 3, 2);
        screen.capture(&mut frame).unwrap();
        assert_eq!(after.0.lock().unwrap().1, ["pointer 1 3,2"]);
    }

    #[test]
    fn a_session_with_no_helper_ends_in_time() {
        let (at, client) = listen();
        let console = Console::default();
        console.0.lock().unwrap().0 = solid(2, 2, 1);
        let first = helper(at, &console);
        let (mut screen, mut frame) = (client.screen(), Frame::default());
        screen.capture(&mut frame).unwrap();
        first.shutdown(std::net::Shutdown::Both).unwrap();
        screen.capture(&mut frame).unwrap();
        screen.gone = Instant::now().checked_sub(GONE);
        assert!(screen.capture(&mut frame).is_err());
    }

    #[test]
    fn two_sessions_have_their_own_pictures_and_a_failure_is_said() {
        let (at, client) = listen();
        let console = Console::default();
        let _helper = helper(at, &console);
        let (mut one, mut two) = (client.screen(), client.screen());
        let (mut a, mut b) = (Frame::default(), Frame::default());
        assert_eq!(one.capture(&mut a).unwrap_err().to_string(), "no picture");
        console.0.lock().unwrap().0 = solid(4, 4, 1);
        one.capture(&mut a).unwrap();
        console.0.lock().unwrap().0.pixels[5] = 9;
        two.capture(&mut b).unwrap();
        one.capture(&mut a).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.pixels[5], 9);
    }

    #[test]
    fn an_answer_that_doesn_t_fit_drops_the_connection() {
        let (at, client) = listen();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut stream = TcpStream::connect(at).unwrap();
            let mut request = [0; REQUEST];
            stream.read_exact(&mut request).unwrap();
            // A part of a picture the asker doesn't have.
            stream.write_all(&[1, 4, 0, 4, 0, 1, 0, 1, 0]).unwrap();
            let _ = tx.send(std::io::Read::read(&mut stream, &mut request));
        });
        let mut frame = Frame::default();
        assert!(client.screen().capture(&mut frame).is_err());
        assert_eq!(frame, Frame::default());
        assert_eq!(rx.recv().unwrap().unwrap(), 0);
    }
}
