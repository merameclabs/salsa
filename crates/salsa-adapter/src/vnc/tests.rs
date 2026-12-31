//! The VNC session against fake RFB servers: a TCP listener on loopback that plays the server's
//! side, byte by byte.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use salsa_ipc::{FromAdapter, PointerInput, RecordingMode, WheelStep};
use salsa_proto::channel::{CURSOR, DISPLAY, Message, decode_message};
use salsa_proto::cursor::{CursorMessage, CursorShape};
use salsa_proto::display::{CODEC_JPEG, CODEC_ZSTD_RAW, Codec, DisplayMessage, EpochReason};
use salsa_rec::DataKey;

use super::rfb::{self, Connected};
use super::*;
use crate::recorder::tests::{ID, KEY, capture_hooks, recording, until};

const WAIT: Duration = Duration::from_secs(5);

fn pair() -> (TcpStream, TcpStream) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(l.local_addr().unwrap()).unwrap();
    let (server, _) = l.accept().unwrap();
    (client, server)
}

/// The server's side of the connection.
struct Server(TcpStream);

impl Server {
    fn read(&mut self, n: usize) -> Vec<u8> {
        self.0.set_read_timeout(Some(WAIT)).unwrap();
        let mut buf = vec![0; n];
        self.0.read_exact(&mut buf).expect("the client's bytes");
        buf
    }

    fn write(&mut self, bytes: &[u8]) {
        self.0.write_all(bytes).unwrap();
    }

    /// The next client message, whatever it is: its type and body.
    fn message(&mut self) -> (u8, Vec<u8>) {
        let ty = self.read(1)[0];
        let len = match ty {
            3 => 9,
            4 => 7,
            5 => 5,
            // QEMU's client message: its Extended Key Event (submessage 0).
            255 => 11,
            // EnableContinuousUpdates.
            150 => 9,
            // SetEncodings: padding, the count, and that many encodings.
            2 => {
                let mut body = self.read(3);
                let count = u16::from_be_bytes([body[1], body[2]]);
                body.extend(self.read(usize::from(count) * 4));
                return (ty, body);
            }
            // Fence: three bytes of padding, the flags, the payload's length, and the payload.
            248 => {
                let mut body = self.read(8);
                body.extend(self.read(usize::from(body[7])));
                return (ty, body);
            }
            // ClientCutText: three bytes of padding, the length, and the text. An Extended
            // Clipboard message's length is negative.
            6 => {
                let mut body = self.read(7);
                let len = i32::from_be_bytes([body[3], body[4], body[5], body[6]]);
                body.extend(self.read(len.unsigned_abs() as usize));
                return (ty, body);
            }
            // SetDesktopSize: its head, then its screens.
            251 => {
                let mut body = self.read(7);
                body.extend(self.read(usize::from(body[5]) * rfb::SCREEN_BYTES));
                return (ty, body);
            }
            other => panic!("an unexpected client message {other}"),
        };
        (ty, self.read(len))
    }

    /// A SetDesktopSize of one screen: (width, height, the screen's id, x, y, width, height,
    /// flags).
    fn set_desktop_size(&mut self) -> (u16, u16, u32, [u16; 4], u32) {
        let (ty, b) = self.message();
        assert_eq!(ty, 251, "a SetDesktopSize, not message {ty}: {b:?}");
        assert_eq!(b.len(), 7 + 16, "one screen: {b:?}");
        let u16_at = |i: usize| u16::from_be_bytes([b[i], b[i + 1]]);
        let u32_at = |i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        (
            u16_at(1),
            u16_at(3),
            u32_at(7),
            [u16_at(11), u16_at(13), u16_at(15), u16_at(17)],
            u32_at(19),
        )
    }

    /// Sends a ServerCutText of `latin1`.
    fn cut_text(&mut self, latin1: &[u8]) {
        let mut m = vec![3, 0, 0, 0];
        m.extend_from_slice(&(latin1.len() as u32).to_be_bytes());
        m.extend_from_slice(latin1);
        self.write(&m);
    }

    /// The client's next message, which is an Extended Clipboard one: its flags and its data.
    fn extended(&mut self) -> (u32, Vec<u8>) {
        let (ty, b) = self.message();
        assert_eq!(ty, 6, "a cut text, not message {ty}: {b:?}");
        let len = i32::from_be_bytes([b[3], b[4], b[5], b[6]]);
        assert!(len <= -4, "an Extended Clipboard message, not {len} bytes");
        (
            u32::from_be_bytes([b[7], b[8], b[9], b[10]]),
            b[11..].to_vec(),
        )
    }

    /// A FramebufferUpdateRequest: (incremental, width, height).
    fn request(&mut self) -> (bool, u16, u16) {
        let (ty, b) = self.message();
        assert_eq!(ty, 3, "a request, not message {ty}: {b:?}");
        assert_eq!(&b[1..5], &[0, 0, 0, 0], "for the whole framebuffer");
        (
            b[0] == 1,
            u16::from_be_bytes([b[5], b[6]]),
            u16::from_be_bytes([b[7], b[8]]),
        )
    }

    /// An EnableContinuousUpdates: (enable, width, height).
    fn continuous(&mut self) -> (bool, u16, u16) {
        let (ty, b) = self.message();
        assert_eq!(
            ty, 150,
            "an EnableContinuousUpdates, not message {ty}: {b:?}"
        );
        assert_eq!(&b[1..5], &[0, 0, 0, 0], "for the whole framebuffer");
        (
            b[0] == 1,
            u16::from_be_bytes([b[5], b[6]]),
            u16::from_be_bytes([b[7], b[8]]),
        )
    }

    /// The client's Fence: its flags and its payload.
    fn fence(&mut self) -> (u32, Vec<u8>) {
        let (ty, b) = self.message();
        assert_eq!(ty, 248, "a Fence, not message {ty}: {b:?}");
        (
            u32::from_be_bytes([b[3], b[4], b[5], b[6]]),
            b[8..].to_vec(),
        )
    }

    /// Sends a Fence of `flags` and `payload`.
    fn send_fence(&mut self, flags: u32, payload: &[u8]) {
        let mut m = vec![248, 0, 0, 0];
        m.extend_from_slice(&flags.to_be_bytes());
        m.push(payload.len() as u8);
        m.extend_from_slice(payload);
        self.write(&m);
    }

    /// Nothing arrives for `ms`.
    fn quiet(&mut self, ms: u64) {
        self.0
            .set_read_timeout(Some(Duration::from_millis(ms)))
            .unwrap();
        let mut b = [0u8; 1];
        match self.0.read(&mut b) {
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            other => panic!("expected nothing from the client, got {other:?} {b:?}"),
        }
    }
}

fn update(rects: &[Vec<u8>]) -> Vec<u8> {
    let mut m = vec![0, 0];
    m.extend_from_slice(&(rects.len() as u16).to_be_bytes());
    for r in rects {
        m.extend_from_slice(r);
    }
    m
}

fn header(x: u16, y: u16, w: u16, h: u16, encoding: i32) -> Vec<u8> {
    let mut m = Vec::new();
    for v in [x, y, w, h] {
        m.extend_from_slice(&v.to_be_bytes());
    }
    m.extend_from_slice(&encoding.to_be_bytes());
    m
}

/// A pixel pattern: R, G, B from the position, X junk.
fn pattern(w: u16, h: u16) -> Vec<u8> {
    let mut p = Vec::new();
    for y in 0..h {
        for x in 0..w {
            p.extend_from_slice(&[(x % 251) as u8, (y % 241) as u8, ((x + y) % 7) as u8, 0x5A]);
        }
    }
    p
}

fn raw(x: u16, y: u16, w: u16, h: u16) -> Vec<u8> {
    let mut m = header(x, y, w, h, 0);
    m.extend_from_slice(&pattern(w, h));
    m
}

fn copy(x: u16, y: u16, w: u16, h: u16, sx: u16, sy: u16) -> Vec<u8> {
    let mut m = header(x, y, w, h, 1);
    m.extend_from_slice(&sx.to_be_bytes());
    m.extend_from_slice(&sy.to_be_bytes());
    m
}

/// An ExtendedDesktopSize rect: `reason` and `status` in its x and y, the size, and `screens`
/// (id, flags), each the whole framebuffer.
fn extended_size(reason: u16, status: u16, w: u16, h: u16, screens: &[(u32, u32)]) -> Vec<u8> {
    let mut m = header(reason, status, w, h, rfb::encoding::EXTENDED_DESKTOP_SIZE);
    m.extend_from_slice(&[screens.len() as u8, 0, 0, 0]);
    for (id, flags) in screens {
        m.extend_from_slice(&id.to_be_bytes());
        for v in [0, 0, w, h] {
            m.extend_from_slice(&v.to_be_bytes());
        }
        m.extend_from_slice(&flags.to_be_bytes());
    }
    m
}

/// A cursor `w` × `h` with its hotspot, every pixel opaque except the last of each row.
fn cursor_rect(hx: u16, hy: u16, w: u16, h: u16) -> Vec<u8> {
    let mut m = header(hx, hy, w, h, -239);
    m.extend_from_slice(&pattern(w, h));
    let row = usize::from(w).div_ceil(8);
    for _ in 0..h {
        let mut bits = vec![0u8; row];
        for x in 0..usize::from(w) - 1 {
            bits[x / 8] |= 0x80 >> (x % 8);
        }
        m.extend_from_slice(&bits);
    }
    m
}

/// A running session on a fake server that has already shaken hands.
struct Running {
    server: Server,
    out: mpsc::Receiver<FromAdapter>,
    events: mpsc::Sender<Event>,
    thread: Option<JoinHandle<Outcome>>,
    /// The session's stopping flag, and the adapter's end of the socket: what the IPC reader
    /// holds to stop a session.
    stopping: Arc<AtomicBool>,
    socket: TcpStream,
    /// The session's dev stats.
    stats: Arc<Stats>,
}

fn start(width: u16, height: u16, recorder: Option<Recorder>) -> Running {
    let (events_tx, events_rx) = mpsc::channel();
    let (out_tx, out) = mpsc::channel();
    start_with(width, height, recorder, (events_tx, events_rx), out_tx, out)
}

fn start_with(
    width: u16,
    height: u16,
    recorder: Option<Recorder>,
    events: (mpsc::Sender<Event>, mpsc::Receiver<Event>),
    out_tx: mpsc::Sender<FromAdapter>,
    out: mpsc::Receiver<FromAdapter>,
) -> Running {
    start_as(
        width,
        height,
        recorder,
        events,
        out_tx,
        out,
        Stats::default(),
        true,
    )
}

/// A person's session on a target whose clipboard policy keeps its text there (`to-remote` or
/// `off`): `from_remote` off.
fn start_keeping_text(width: u16, height: u16) -> Running {
    let (events_tx, events_rx) = mpsc::channel();
    let (out_tx, out) = mpsc::channel();
    start_as(
        width,
        height,
        None,
        (events_tx, events_rx),
        out_tx,
        out,
        Stats::default(),
        false,
    )
}

/// An agent's session, as [`start`] is a person's.
fn start_agent(width: u16, height: u16) -> Running {
    let (events_tx, events_rx) = mpsc::channel();
    let (out_tx, out) = mpsc::channel();
    let stats = Stats {
        agent: true,
        ..Stats::default()
    };
    start_as(
        width,
        height,
        None,
        (events_tx, events_rx),
        out_tx,
        out,
        stats,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn start_as(
    width: u16,
    height: u16,
    recorder: Option<Recorder>,
    (events_tx, events_rx): (mpsc::Sender<Event>, mpsc::Receiver<Event>),
    out_tx: mpsc::Sender<FromAdapter>,
    out: mpsc::Receiver<FromAdapter>,
    stats: Stats,
    from_remote: bool,
) -> Running {
    let (client, server) = pair();
    let stopping: Arc<AtomicBool> = Arc::default();
    let socket = client.try_clone().unwrap();
    let stats = Arc::new(stats);
    let serve = Serve {
        controller: "v-ctl".into(),
        out: out_tx,
        recorder,
        stats: stats.clone(),
        stopping: stopping.clone(),
        from_remote,
    };
    let connected = Connected {
        width,
        height,
        security: "none",
        rfb: "3.8",
    };
    let events = events_tx.clone();
    let thread =
        std::thread::spawn(move || serve.run(client.into(), connected, (events_tx, events_rx)));
    Running {
        server: Server(server),
        out,
        events,
        thread: Some(thread),
        stopping,
        socket,
        stats,
    }
}

impl Running {
    /// Every display and cursor message the adapter sends within `ms`, decoded, and anything else
    /// it sent besides.
    fn collect(&self, ms: u64) -> (Vec<Message>, Vec<FromAdapter>) {
        let deadline = Instant::now() + Duration::from_millis(ms);
        let (mut display, mut other) = (Vec::new(), Vec::new());
        while let Ok(m) = self
            .out
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            match m {
                FromAdapter::Display(batch) => {
                    let bytes: usize = batch.iter().map(|d| d.message.len()).sum();
                    assert!(bytes <= salsa_ipc::MAX_DISPLAY_BATCH);
                    for d in batch {
                        assert!(d.channel == DISPLAY || d.channel == CURSOR);
                        display.push(decode_message(d.channel, &d.message).expect("decodes"));
                    }
                }
                other_message => other.push(other_message),
            }
        }
        (display, other)
    }

    /// The display messages until a `FrameEnd`, or a cursor-only batch, within 5 s.
    fn next_frame(&self) -> Vec<Message> {
        let mut got = Vec::new();
        let deadline = Instant::now() + WAIT;
        loop {
            let m = self
                .out
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("a frame in time");
            if let FromAdapter::Display(batch) = m {
                for d in batch {
                    got.push(decode_message(d.channel, &d.message).unwrap());
                }
                if matches!(
                    got.last(),
                    Some(Message::Display(DisplayMessage::FrameEnd { .. }))
                ) {
                    return got;
                }
            }
        }
    }

    fn send(&self, e: Event) {
        self.events.send(e).unwrap();
    }

    fn stop(mut self) -> Outcome {
        let _ = self.events.send(Event::Stop);
        self.thread.take().unwrap().join().unwrap()
    }

    fn outcome(mut self) -> Outcome {
        self.thread.take().unwrap().join().unwrap()
    }

    /// The opening: `Opened`, `Epoch{1, start}` and `CreateSurface`, and the first request,
    /// non-incremental.
    fn opened(&mut self, width: u16, height: u16) {
        assert!(matches!(
            self.out.recv_timeout(WAIT).unwrap(),
            FromAdapter::Opened
        ));
        let (display, _) = self.collect(50);
        assert_eq!(
            display,
            [
                Message::Display(DisplayMessage::Epoch {
                    epoch: 1,
                    reason: EpochReason::Start
                }),
                Message::Display(DisplayMessage::CreateSurface {
                    surface: 1,
                    width,
                    height
                }),
            ]
        );
        assert_eq!(self.server.request(), (false, width, height));
    }
}

/// The display rules, as a viewer that saw the whole stream applies them.
fn check_rules(stream: &[Message]) -> Result<(), String> {
    let (mut epoch, mut surface, mut frame_open, mut last_frame) = (0, None, None, 0);
    for (i, m) in stream.iter().enumerate() {
        let Message::Display(m) = m else { continue };
        let err = |rule: u8| Err(format!("rule {rule} at message {i}: {m:?}"));
        if epoch == 0 && !matches!(m, DisplayMessage::Epoch { .. }) {
            return err(1);
        }
        match m {
            DisplayMessage::Epoch { epoch: e, .. } => {
                if *e <= epoch || frame_open.is_some() {
                    return err(1);
                }
                (epoch, surface) = (*e, None);
            }
            DisplayMessage::CreateSurface {
                width,
                height,
                surface: id,
            } => {
                if surface.is_some() || frame_open.is_some() {
                    return err(2);
                }
                surface = Some((*id, *width, *height));
            }
            // A VNC epoch is single-surface: layout messages, fills and the cache break rule 2.
            DisplayMessage::Layout { .. }
            | DisplayMessage::DeleteSurface { .. }
            | DisplayMessage::MapSurfaceToOutput { .. }
            | DisplayMessage::SolidFill { .. }
            | DisplayMessage::SurfaceToCache { .. }
            | DisplayMessage::CacheToSurface { .. }
            | DisplayMessage::EvictCache { .. }
            | DisplayMessage::Packed { .. } => return err(2),
            // VNC's tiles each fit one message.
            DisplayMessage::CodecPart(_) => return err(9),
            DisplayMessage::FrameBegin { frame } => {
                if frame_open.is_some() || *frame <= last_frame {
                    return err(4);
                }
                (frame_open, last_frame) = (Some(*frame), *frame);
            }
            DisplayMessage::FrameEnd { frame } => {
                if frame_open != Some(*frame) {
                    return err(4);
                }
                frame_open = None;
            }
            DisplayMessage::Codec(c) => {
                let Some((id, w, h)) = surface else {
                    return err(5);
                };
                if frame_open.is_none() {
                    return err(3);
                }
                if c.surface != id || c.x + c.width > w || c.y + c.height > h {
                    return err(5);
                }
                let want = usize::from(c.width) * usize::from(c.height) * 4;
                match zstd::bulk::decompress(&c.payload, want) {
                    Ok(pixels) if pixels.len() == want => {}
                    _ => return err(6),
                }
            }
            DisplayMessage::SurfaceToSurface {
                source,
                rect,
                destination,
                points,
            } => {
                let Some((id, w, h)) = surface else {
                    return err(5);
                };
                if frame_open.is_none() {
                    return err(3);
                }
                if *source != id
                    || *destination != id
                    || rect[0] + rect[2] > w
                    || rect[1] + rect[3] > h
                {
                    return err(5);
                }
                for p in points.chunks(2) {
                    if p[0] + rect[2] > w || p[1] + rect[3] > h {
                        return err(5);
                    }
                }
            }
        }
    }
    Ok(())
}

fn tiles(stream: &[Message]) -> Vec<&Codec> {
    stream
        .iter()
        .filter_map(|m| match m {
            Message::Display(DisplayMessage::Codec(c)) => Some(c),
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// DES and the handshake

#[test]
fn vnc_auth_response_matches_x11vnc() {
    // F2: x11vnc accepted this response to this challenge; only `s3cret-p` counts.
    let challenge: [u8; 16] = hex("68f9ff9c463bd1d24ceca6d524902df7").try_into().unwrap();
    let want = hex("78b038e814b61499cc31e41bd0870e31");
    assert_eq!(
        rfb::vnc_auth_response(b"s3cret-pw", &challenge).to_vec(),
        want
    );
    assert_eq!(
        rfb::vnc_auth_response(b"s3cret-p", &challenge).to_vec(),
        want
    );
    assert_ne!(
        rfb::vnc_auth_response(b"s3cret-q", &challenge).to_vec(),
        want
    );
    // A shorter password is NUL-padded.
    assert_eq!(
        rfb::vnc_auth_response(b"ab", &challenge),
        rfb::vnc_auth_response(b"ab\0\0\0\0\0\0", &challenge)
    );
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// What a fake server does in the handshake.
#[derive(Clone)]
struct Script {
    greeting: &'static [u8],
    /// The security types it offers; empty is a refusal.
    offers: Vec<u8>,
    /// The password it expects for VNC authentication.
    password: &'static [u8],
    /// Its SecurityResult; `None` to check the password.
    result: Option<u32>,
    size: (u16, u16),
    /// It stops sending after the greeting.
    stall: bool,
    /// ARD: the user it expects, and the key length it announces (128).
    user: &'static str,
    ard_len: u16,
    /// ARD: its public key is 1, which no group member is.
    ard_degenerate: bool,
}

impl Default for Script {
    fn default() -> Self {
        Self {
            greeting: b"RFB 003.008\n",
            offers: vec![1],
            password: b"",
            result: None,
            size: (1024, 768),
            stall: false,
            user: "",
            ard_len: 128,
            ard_degenerate: false,
        }
    }
}

/// What the client sent the fake server.
#[derive(Debug, Default)]
struct Sent {
    version: Vec<u8>,
    chosen: Option<u8>,
    shared: Option<u8>,
    tail: Vec<u8>,
    /// ARD: the user and password the server decrypted.
    ard: Option<(Vec<u8>, Vec<u8>)>,
}

fn fake_server(script: Script) -> (TcpStream, JoinHandle<Sent>) {
    let (client, server) = pair();
    let thread = std::thread::spawn(move || {
        let mut s = Server(server);
        let mut sent = Sent::default();
        s.write(script.greeting);
        if script.stall {
            std::thread::sleep(Duration::from_millis(600));
            return sent;
        }
        let mut version = vec![0u8; 12];
        if s.0.read_exact(&mut version).is_err() {
            return sent;
        }
        sent.version = version.clone();
        // The version the client answered with is the one the server speaks. A 3.3
        // server names its first offer as the type; 3.3 and 3.7 send no SecurityResult after
        // None, and no reason after a failure.
        let (v33, v38) = (version == b"RFB 003.003\n", version == b"RFB 003.008\n");
        let chosen = if v33 {
            let ty = script.offers.first().copied().unwrap_or(0);
            s.write(&u32::from(ty).to_be_bytes());
            if ty == 0 {
                s.write(&14u32.to_be_bytes());
                s.write(b"go away\x1b[31m!!");
                return sent;
            }
            ty
        } else {
            s.write(&[script.offers.len() as u8]);
            if script.offers.is_empty() {
                s.write(&14u32.to_be_bytes());
                s.write(b"go away\x1b[31m!!");
                return sent;
            }
            s.write(&script.offers);
            let mut chosen = [0u8; 1];
            if s.0.read_exact(&mut chosen).is_err() {
                return sent;
            }
            sent.chosen = Some(chosen[0]);
            chosen[0]
        };
        let mut ok = true;
        if chosen == 2 {
            let challenge: [u8; 16] = std::array::from_fn(|i| (i * 37 + 11) as u8);
            s.write(&challenge);
            let mut response = [0u8; 16];
            if s.0.read_exact(&mut response).is_err() {
                return sent;
            }
            ok = response == rfb::vnc_auth_response(script.password, &challenge);
        }
        if chosen == rfb::SECURITY_ARD {
            match ard_server(&mut s, &script) {
                Some(login) => {
                    ok = login.0 == script.user.as_bytes() && login.1 == script.password;
                    sent.ard = Some(login);
                }
                None => return sent,
            }
        }
        let result = script.result.unwrap_or(u32::from(!ok));
        if chosen != 1 || v38 {
            s.write(&result.to_be_bytes());
        }
        if result == 1 {
            if v38 {
                s.write(&22u32.to_be_bytes());
                s.write(b"password check failed!");
            }
            return sent;
        }
        if result != 0 {
            return sent;
        }
        // A 3.3 server of a type the client refused sees it hang up here.
        let mut shared = [0u8; 1];
        if s.0.read_exact(&mut shared).is_err() {
            return sent;
        }
        sent.shared = Some(shared[0]);
        let mut init = Vec::new();
        init.extend_from_slice(&script.size.0.to_be_bytes());
        init.extend_from_slice(&script.size.1.to_be_bytes());
        init.extend_from_slice(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
        init.extend_from_slice(&4u32.to_be_bytes());
        init.extend_from_slice(b"desk");
        s.write(&init);
        if rfb::check_size(script.size.0, script.size.1).is_ok() {
            // SetPixelFormat, and SetEncodings with its count of encodings.
            let mut tail = s.read(24);
            let count = u16::from_be_bytes([tail[22], tail[23]]);
            tail.extend(s.read(usize::from(count) * 4));
            sent.tail = tail;
        }
        sent
    });
    (client, thread)
}

/// RFC 2409's 1024-bit group (Oakley group 2), generator 2: an ARD server's.
const OAKLEY2: &str = "ffffffffffffffffc90fdaa22168c234c4c6628b80dc1cd129024e088a67cc74020bbea63b139b2251\
    4a08798e3404ddef9519b3cd3a431b302b0a6df25f14374fe1356d6d51c245e485b576625e7ec6f44c42e9a637ed6b\
    0bff5cb6f406b7edee386bfb5a899fa5ae9f24117c4b1fe649286651ece65381ffffffffffffffff";

/// The fake server's ARD private exponent: fixed, as the known vector's.
fn ard_server_private() -> Vec<u8> {
    (0..32u8)
        .map(|i| i.wrapping_mul(7).wrapping_add(3))
        .collect()
}

/// The server's side of ARD: its group and key, then the client's 128 bytes and key, decrypted
/// with the shared secret's MD5. The user and password, each up to its NUL; `None` when the
/// client hung up.
fn ard_server(s: &mut Server, script: &Script) -> Option<(Vec<u8>, Vec<u8>)> {
    use aes::cipher::{BlockCipherDecrypt, KeyInit};
    use md5::Digest;
    use num_bigint::BigUint;
    let len = usize::from(script.ard_len);
    let mut prime = hex(OAKLEY2);
    prime.resize(len.max(1), 0xff);
    // A shorter or longer prime: still odd, still of its length.
    *prime.last_mut().unwrap() |= 1;
    let p = BigUint::from_bytes_be(&prime);
    let y = BigUint::from_bytes_be(&ard_server_private());
    let public = if script.ard_degenerate {
        BigUint::from(1u8)
    } else {
        BigUint::from(2u8).modpow(&y, &p)
    };
    // One write: a client that refuses the group may hang up as soon as it reads the length.
    let mut group = 2u16.to_be_bytes().to_vec();
    group.extend_from_slice(&script.ard_len.to_be_bytes());
    group.extend_from_slice(&prime);
    group.extend_from_slice(&super::ard::padded(&public, len));
    s.0.write_all(&group).ok()?;
    let mut answer = vec![0u8; 128 + len];
    s.0.read_exact(&mut answer).ok()?;
    let client = BigUint::from_bytes_be(&answer[128..]);
    let shared = super::ard::padded(&client.modpow(&y, &p), len);
    let key: [u8; 16] = md5::Md5::digest(&shared).into();
    let cipher = aes::Aes128::new(&key.into());
    let mut plain = answer[..128].to_vec();
    for block in plain.chunks_mut(16) {
        let mut b = aes::Block::try_from(&*block).unwrap();
        cipher.decrypt_block(&mut b);
        block.copy_from_slice(&b);
    }
    let field = |f: &[u8]| f[..f.iter().position(|&b| b == 0).unwrap_or(64)].to_vec();
    Some((field(&plain[..64]), field(&plain[64..])))
}

fn shake(script: Script, password: Option<&[u8]>) -> (Result<Connected, crate::Failure>, Sent) {
    shake_as(script, password, false)
}

fn shake_as(
    script: Script,
    password: Option<&[u8]>,
    agent: bool,
) -> (Result<Connected, crate::Failure>, Sent) {
    shake_with(script, rfb::Credentials::password(password), agent)
}

fn shake_with(
    script: Script,
    credentials: rfb::Credentials<'_>,
    agent: bool,
) -> (Result<Connected, crate::Failure>, Sent) {
    // The stalled handshake tests the deadline, so it is short there. Elsewhere it is the one in
    // use: a 4096-bit ARD group is four slow modpows in a debug build, which on a busy machine
    // outlast 300 ms, and a handshake that ends never waits for its deadline.
    let timeout = if script.stall {
        Duration::from_millis(300)
    } else {
        rfb::HANDSHAKE_TIMEOUT
    };
    let (client, server) = fake_server(script);
    let mut client = super::Socket::from(client);
    let result = rfb::handshake(&mut client, credentials, timeout, agent);
    drop(client);
    (result, server.join().unwrap())
}

#[test]
fn rfb_handshake_outcomes() {
    // None.
    let (result, sent) = shake(Script::default(), None);
    assert_eq!(
        result,
        Ok(Connected {
            width: 1024,
            height: 768,
            security: "none",
            rfb: "3.8",
        })
    );
    assert_eq!(sent.version, b"RFB 003.008\n");
    assert_eq!((sent.chosen, sent.shared), (Some(1), Some(1)));
    // SetPixelFormat and SetEncodings, byte for byte: a person's, with
    // ExtendedDesktopSize, the keyboard extensions, QEMU's Extended Key Event (-258)
    // and LED state (-261), Fence (-312) and ContinuousUpdates (-313), LastRect (-224) and
    // ServerIdentity (0xfffe0003) (an agent's is `vnc_agent_mode_asks_for_lossless_encodings_only`).
    let mut tail = hex("0000000020180001 00ff00ff00ff000810000000"
        .replace(' ', "")
        .as_str());
    tail.extend(hex(
        "0200000e00000007 00000010 00000001 00000000 ffffff11 fffffecc ffffff21 c0a1e5ce fffffefe fffffefb \
         fffffec8 fffffec7 ffffff20 fffe0003"
            .replace(' ', "")
            .as_str(),
    ));
    assert_eq!(sent.tail, tail);
    assert_eq!(rfb::SET_PIXEL_FORMAT.to_vec(), tail[..20]);
    assert_eq!(rfb::PERSON_ENCODINGS.to_vec(), tail[20..]);

    // VNC authentication, preferred when there is a password; 3.889 is answered with 3.8.
    let vnc = Script {
        greeting: b"RFB 003.889\n",
        offers: vec![1, 2],
        password: b"s3cret-p",
        ..Script::default()
    };
    let (result, sent) = shake(vnc.clone(), Some(b"s3cret-pw"));
    assert_eq!(result.map(|c| c.security), Ok("vnc"));
    assert_eq!(
        (sent.version.as_slice(), sent.chosen),
        (&b"RFB 003.008\n"[..], Some(2))
    );
    // Without a password, None when offered.
    let (result, _) = shake(vnc.clone(), None);
    assert_eq!(result.map(|c| c.security), Ok("none"));

    // A wrong password, and a password-only server with no password_ref: auth_failed.
    let only_vnc = Script {
        offers: vec![2],
        password: b"s3cret-p",
        ..Script::default()
    };
    let (result, _) = shake(only_vnc.clone(), Some(b"wrong-pw"));
    assert_eq!(result.unwrap_err().0, FailCode::AuthFailed);
    let (result, sent) = shake(only_vnc, None);
    assert_eq!(
        result.unwrap_err(),
        (
            FailCode::AuthFailed,
            "the VNC server asks for a password, and the target has no password_ref".into()
        )
    );
    assert_eq!(sent.chosen, None, "nothing was chosen");

    // 3.7 is answered in 3.7, 3.3 to 3.6 in 3.3, each with None and with VNC
    // authentication; a wrong password is auth_failed in each.
    for (greeting, answer, rfb) in [
        (&b"RFB 003.007\n"[..], &b"RFB 003.007\n"[..], "3.7"),
        (b"RFB 003.003\n", b"RFB 003.003\n", "3.3"),
        (b"RFB 003.005\n", b"RFB 003.003\n", "3.3"),
    ] {
        for (offers, password, security) in [
            (vec![1], None, "none"),
            (vec![2], Some(&b"s3cret-p"[..]), "vnc"),
        ] {
            let script = Script {
                greeting,
                offers,
                password: b"s3cret-p",
                ..Script::default()
            };
            let (result, sent) = shake(script.clone(), password);
            assert_eq!(
                result,
                Ok(Connected {
                    width: 1024,
                    height: 768,
                    security,
                    rfb
                }),
                "{greeting:?} {security}"
            );
            assert_eq!(sent.version, answer, "{greeting:?}");
            assert_eq!(sent.shared, Some(1), "{greeting:?} {security}");
            assert_eq!(sent.tail, tail, "{greeting:?} {security}");
            if security == "vnc" {
                let (result, _) = shake(script.clone(), Some(b"wrong-pw"));
                assert_eq!(result.unwrap_err().0, FailCode::AuthFailed, "{greeting:?}");
                let (result, _) = shake(script, None);
                assert_eq!(result.unwrap_err().0, FailCode::AuthFailed, "{greeting:?}");
            }
        }
        // A 3.3 server's refusal (type 0, with a reason), or a type Salsa doesn't speak.
        for offers in [vec![], vec![19]] {
            let script = Script {
                greeting,
                offers,
                ..Script::default()
            };
            assert_eq!(
                shake(script, Some(b"pw")).0.unwrap_err().0,
                FailCode::TargetUnsupported,
                "{greeting:?}"
            );
        }
    }

    // Below 3.3, and anything that isn't RFB: target_unsupported, unanswered.
    for greeting in [&b"RFB 003.002\n"[..], b"RFB 003.000\n", b"SSH-2.0-x\r\n\0"] {
        let script = Script {
            greeting,
            ..Script::default()
        };
        let (result, sent) = shake(script, None);
        assert_eq!(
            result.unwrap_err().0,
            FailCode::TargetUnsupported,
            "{greeting:?}"
        );
        assert!(sent.version.is_empty(), "no answer to {greeting:?}");
    }
    let (result, _) = shake(
        Script {
            greeting: b"RFB 003.002\n",
            ..Script::default()
        },
        None,
    );
    assert_eq!(
        result.unwrap_err().1,
        "the VNC server speaks RFB 3.2; Salsa speaks 3.3, 3.7 and 3.8"
    );
    let refusal = Script {
        offers: vec![],
        ..Script::default()
    };
    assert_eq!(
        shake(refusal, None).0.unwrap_err().0,
        FailCode::TargetUnsupported
    );
    let vencrypt = Script {
        offers: vec![19, 16],
        ..Script::default()
    };
    assert_eq!(
        shake(vencrypt, Some(b"pw")).0.unwrap_err().0,
        FailCode::TargetUnsupported
    );
    // A desktop over the limits.
    let huge = Script {
        size: (8193, 10),
        ..Script::default()
    };
    assert_eq!(
        shake(huge, None).0.unwrap_err().0,
        FailCode::TargetUnsupported
    );
    // A SecurityResult that is neither 0 nor 1.
    let odd = Script {
        result: Some(7),
        ..Script::default()
    };
    assert_eq!(shake(odd, None).0.unwrap_err().0, FailCode::TargetProtocol);

    // A handshake that stalls: target_unreachable, at the timeout (300 ms here, 10 s in use).
    let started = Instant::now();
    let (result, _) = shake(
        Script {
            stall: true,
            ..Script::default()
        },
        None,
    );
    assert_eq!(
        result.unwrap_err(),
        (
            FailCode::TargetUnreachable,
            "the VNC handshake timed out".into()
        )
    );
    let took = started.elapsed();
    assert!(
        took >= Duration::from_millis(290) && took < Duration::from_secs(3),
        "{took:?}"
    );
    assert_eq!(rfb::HANDSHAKE_TIMEOUT, Duration::from_secs(10));
}

#[test]
fn ard_answer_matches_known_vectors() {
    // Computed apart from this code, with Python's pow and hashlib and OpenSSL's AES-128-ECB:
    // RFC 2409's group 2, the fake server's private exponent, and fixed client exponent and fill.
    let params = ard::Params {
        generator: 2,
        prime: hex(OAKLEY2),
        server_public: hex(
            "e6bcc49e12438ddeb39524bce78ed64d7188a5d1ad1c22cee1ff2de523d50a7cb0d318da619f517b78ed7c23\
             e7af609ea07ece257678dbf97e3074b1ebb0c4c08953fc6f81307b79bf1b9be050f85a56cd02ac034021b38\
             a94b444505ea969b5c0b49b51f6d939d6547ddfaa25e13e8e57de667e7e9bcc0036ebf7a7adf01ce3",
        ),
    };
    let private: [u8; 32] = std::array::from_fn(|i| (i * 13 + 5) as u8);
    let fill: [u8; 128] = std::array::from_fn(|i| (i * 29 + 17) as u8);
    let answer = ard::answer(&params, &private, "salsa", b"s3cret-pw", &fill).unwrap();
    assert_eq!(
        answer.client_public,
        hex(
            "20a0ef3c4fce5cab42a18475aa4ca04ce6a293ad460c2d1f87c19ab4b43234fb4baff61581bc2d9de6ad5a\
             79b9793eeec4c845a9deb03c2f35582c8923fae826b7005a743a3c4b217fd0046aecb4a5fae1d70b2dfa14\
             94ff99d2a7ead109f86602f10e3e59c3ba159d010e5fe406f709d79711788eab96fff5be74446b8a0ed3"
        )
    );
    assert_eq!(
        answer.ciphertext.to_vec(),
        hex(
            "1444fa40dd4c01abe52bd4080ea3b353f4aa4e62b64877ffa5e59beae703c63ef44bd3937f54c2dae09295\
             3c03cf149f7e8a454f2ebd5a3e67dbc8ec6c16f834c509b13d77e4cc39f207fe885f0b815675e473124d31\
             8d9847d8df00ba6c22e17b08c039b21ed9da6a7db936bd87051a55fa9f6ac76703626cd58a18c34a6bd4"
        )
    );
    // The server's public key is the known one: the fake server's exponent is the vector's.
    let p = num_bigint::BigUint::from_bytes_be(&params.prime);
    let y = num_bigint::BigUint::from_bytes_be(&ard_server_private());
    assert_eq!(
        ard::padded(&num_bigint::BigUint::from(2u8).modpow(&y, &p), 128),
        params.server_public
    );

    // What no group has: target_protocol, before anything is encrypted.
    let one = |mut b: Vec<u8>| {
        b.fill(0);
        *b.last_mut().unwrap() = 1;
        b
    };
    let mut p_less_one = params.prime.clone();
    *p_less_one.last_mut().unwrap() -= 1;
    let mut even = params.prime.clone();
    *even.last_mut().unwrap() -= 1;
    let mut short = params.prime.clone();
    short[0] = 0;
    for (what, bad) in [
        (
            "generator",
            ard::Params {
                generator: 1,
                ..params.clone()
            },
        ),
        (
            "even prime",
            ard::Params {
                prime: even,
                ..params.clone()
            },
        ),
        (
            "short prime",
            ard::Params {
                prime: short,
                ..params.clone()
            },
        ),
        (
            "key 1",
            ard::Params {
                server_public: one(params.prime.clone()),
                ..params.clone()
            },
        ),
        (
            "key p - 1",
            ard::Params {
                server_public: p_less_one,
                ..params.clone()
            },
        ),
        (
            "key p",
            ard::Params {
                server_public: params.prime.clone(),
                ..params.clone()
            },
        ),
    ] {
        let err = ard::answer(&bad, &private, "salsa", b"pw", &fill).err();
        assert_eq!(err.map(|e| e.0), Some(FailCode::TargetProtocol), "{what}");
    }
    // Keys of 1024 to 4096 bits; credentials of at most 63 bytes, with no NUL.
    for (len, ok) in [
        (0, false),
        (64, false),
        (127, false),
        (128, true),
        (512, true),
        (513, false),
    ] {
        assert_eq!(ard::check_key_len(len).is_ok(), ok, "{len}");
    }
    let long = "u".repeat(64);
    for (user, password, ok) in [
        ("u", &b"p"[..], true),
        (&long[..63], &[b'p'; 63][..], true),
        (&long[..], b"p", false),
        ("u", &[b'p'; 64][..], false),
        ("u", b"p\0q", false),
    ] {
        let got = ard::check_credentials(user, password).map_err(|e| e.0);
        assert_eq!(got.is_ok(), ok, "{user:?}");
        if !ok {
            assert_eq!(got, Err(FailCode::AuthFailed));
        }
    }
}

#[test]
fn rfb_ard_authentication() {
    let login = |user, password| rfb::Credentials {
        user: Some(user),
        password: Some(password),
        ..rfb::Credentials::default()
    };
    // macOS Screen Sharing: 3.889, answered in 3.8, offering ARD among types Salsa doesn't speak.
    let mac = Script {
        greeting: b"RFB 003.889\n",
        offers: vec![33, 36, 30, 35],
        user: "ec2-user",
        password: b"s3cret pass",
        ..Script::default()
    };
    let (result, sent) = shake_with(mac.clone(), login("ec2-user", b"s3cret pass"), false);
    assert_eq!(
        result,
        Ok(Connected {
            width: 1024,
            height: 768,
            security: "ard",
            rfb: "3.8",
        })
    );
    assert_eq!(
        (sent.version.as_slice(), sent.chosen, sent.shared),
        (&b"RFB 003.008\n"[..], Some(30), Some(1))
    );
    assert_eq!(
        sent.ard,
        Some((b"ec2-user".to_vec(), b"s3cret pass".to_vec()))
    );
    assert_eq!(
        sent.tail.len(),
        20 + rfb::PERSON_ENCODINGS.len(),
        "SetPixelFormat and SetEncodings follow"
    );

    // A wrong password, or user: auth_failed, the server's reason in the log alone.
    for (user, password) in [("ec2-user", &b"wrong"[..]), ("root", b"s3cret pass")] {
        let (result, _) = shake_with(mac.clone(), login(user, password), false);
        assert_eq!(
            result.unwrap_err(),
            (
                FailCode::AuthFailed,
                "ARD authentication failed: the server refused the user or password".into()
            ),
            "{user}"
        );
    }
    // ARD is preferred over VNC authentication when the target has a user; without one, VNC
    // authentication, and None without a password.
    let both = Script {
        offers: vec![1, 2, 30],
        ..mac.clone()
    };
    let (result, sent) = shake_with(both.clone(), login("ec2-user", b"s3cret pass"), false);
    assert_eq!(
        (result.map(|c| c.security), sent.chosen),
        (Ok("ard"), Some(30))
    );
    let (result, sent) = shake(both.clone(), Some(b"s3cret pass"));
    assert_eq!(
        (result.map(|c| c.security), sent.chosen),
        (Ok("vnc"), Some(2))
    );
    let (result, sent) = shake(both, None);
    assert_eq!(
        (result.map(|c| c.security), sent.chosen),
        (Ok("none"), Some(1))
    );
    // ARD alone: a target without a user, or without a password, is auth_failed, unchosen.
    let (result, sent) = shake(mac.clone(), Some(b"s3cret pass"));
    assert_eq!(
        result.unwrap_err(),
        (
            FailCode::AuthFailed,
            "the VNC server asks for a user and a password (ARD), and the target has no user"
                .into()
        )
    );
    assert_eq!(sent.chosen, None);
    let (result, sent) = shake(mac.clone(), None);
    assert_eq!(result.unwrap_err().0, FailCode::AuthFailed);
    assert_eq!(sent.chosen, None);
    // A short account password, which macOS takes (and the vault now keeps): sent as it is.
    for short in [&b"bob12"[..], b"k"] {
        let script = Script {
            password: short,
            ..mac.clone()
        };
        let (result, sent) = shake_with(script, login("ec2-user", short), false);
        assert_eq!(result.map(|c| c.security), Ok("ard"));
        assert_eq!(sent.ard, Some((b"ec2-user".to_vec(), short.to_vec())));
    }
    // A password ARD can't carry: auth_failed, and nothing of it sent.
    let (result, sent) = shake_with(mac.clone(), login("ec2-user", &[b'p'; 64]), false);
    assert_eq!(result.unwrap_err().0, FailCode::AuthFailed);
    assert_eq!(sent.ard, None);
    // A key under 1024 bits: target_unsupported. A server key of 1: target_protocol.
    let small = Script {
        ard_len: 64,
        ..mac.clone()
    };
    let (result, sent) = shake_with(small, login("ec2-user", b"s3cret pass"), false);
    assert_eq!(result.unwrap_err().0, FailCode::TargetUnsupported);
    assert_eq!(sent.ard, None);
    let degenerate = Script {
        ard_degenerate: true,
        ..mac.clone()
    };
    let (result, sent) = shake_with(degenerate, login("ec2-user", b"s3cret pass"), false);
    assert_eq!(result.unwrap_err().0, FailCode::TargetProtocol);
    assert_eq!(sent.ard, None);
    // A 4096-bit group works too.
    let big = Script {
        ard_len: 512,
        ..mac
    };
    let (result, _) = shake_with(big, login("ec2-user", b"s3cret pass"), false);
    assert_eq!(result.map(|c| c.security), Ok("ard"));
}

// ---------------------------------------------------------------------------------------------
// Updates

#[test]
fn rfb_rejects_malformed_updates() {
    use cut::flag::{CAPS, NOTIFY, PROVIDE, TEXT};
    // Not zlib's header.
    let mut garbage = deflated(b"text\0");
    garbage[0] = 0xFF;
    let mut cut_short = update(&[header(0, 0, 4, 4, 0)]);
    cut_short.extend_from_slice(&[7; 40]);
    let cases: Vec<(&str, Vec<u8>, bool)> = vec![
        // A good rect first: nothing of the update is forwarded.
        (
            "a Raw rect outside the framebuffer",
            update(&[raw(0, 0, 2, 2), raw(60, 0, 8, 8)]),
            false,
        ),
        ("a Raw rect cut short", cut_short, true),
        (
            "a CopyRect from outside it",
            update(&[copy(0, 0, 8, 8, 60, 60)]),
            false,
        ),
        (
            "a CopyRect to outside it",
            update(&[copy(60, 60, 8, 8, 0, 0)]),
            false,
        ),
        (
            "an encoding not asked for (Hextile)",
            update(&[header(0, 0, 4, 4, 5)]),
            false,
        ),
        (
            "a cursor over 256",
            update(&[header(0, 0, 257, 1, -239)]),
            false,
        ),
        (
            "a colour map",
            vec![1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0],
            false,
        ),
        // An oversized ServerCutText was one of these until it became a `size` notice
        // (`vnc_skips_a_cut_text_too_large_to_read`). The Extended Clipboard's own:
        (
            "an Extended Clipboard message without its flags",
            vec![3, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFE, 0, 0],
            false,
        ),
        (
            "an Extended Clipboard caps without its size",
            extended(CAPS | TEXT, &[]),
            false,
        ),
        (
            "an Extended Clipboard notify with 65 bytes of data",
            extended(NOTIFY | TEXT, &[0; 65]),
            false,
        ),
        (
            "an Extended Clipboard text that doesn't inflate",
            extended(PROVIDE | TEXT, &garbage),
            false,
        ),
        (
            "an Extended Clipboard text shorter than its size",
            extended(PROVIDE | TEXT, &deflated_as(100, b"ten bytes!")),
            false,
        ),
        ("an unknown message type", vec![9, 0, 0, 0], false),
        (
            "a DesktopSize over the limits",
            update(&[header(0, 0, 0, 600, -223)]),
            false,
        ),
        (
            "an ExtendedDesktopSize over the limits",
            update(&[extended_size(0, 0, 8192, 8192, &[(0, 0)])]),
            false,
        ),
        (
            "an ExtendedDesktopSize cut short in its screens",
            {
                let mut m = update(&[extended_size(0, 0, 64, 48, &[(0, 0), (1, 0)])]);
                m.truncate(m.len() - 8);
                m
            },
            true,
        ),
    ];
    for (what, bytes, close) in cases {
        let mut s = start(64, 48, None);
        s.opened(64, 48);
        s.server.write(&bytes);
        if close {
            s.server.0.shutdown(std::net::Shutdown::Write).unwrap();
        }
        let (display, other) = s.collect(300);
        assert!(display.is_empty(), "{what}: {display:?}");
        assert!(other.is_empty(), "{what}: {other:?}");
        match s.outcome() {
            Outcome::Protocol(detail) => {
                assert!(!detail.is_empty(), "{what}");
            }
            other => panic!("{what}: {other:?}"),
        }
    }
    // The target closing between messages is not a violation.
    let mut s = start(64, 48, None);
    s.opened(64, 48);
    s.server.0.shutdown(std::net::Shutdown::Both).unwrap();
    assert_eq!(s.outcome(), Outcome::TargetClosed);
    // Nor is it resetting the connection, as a server killed with data unread does.
    let mut s = start(64, 48, None);
    s.opened(64, 48);
    let (spare, _spare) = pair();
    let server = std::mem::replace(&mut s.server.0, spare);
    let abort = nix::libc::linger {
        l_onoff: 1,
        l_linger: 0,
    };
    nix::sys::socket::setsockopt(&server, nix::sys::socket::sockopt::Linger, &abort).unwrap();
    drop(server);
    assert_eq!(s.outcome(), Outcome::TargetClosed);
}

#[test]
fn rfb_updates_translate_to_display_messages() {
    let mut s = start(1024, 768, None);
    s.opened(1024, 768);
    let mut stream = vec![
        Message::Display(DisplayMessage::Epoch {
            epoch: 1,
            reason: EpochReason::Start,
        }),
        Message::Display(DisplayMessage::CreateSurface {
            surface: 1,
            width: 1024,
            height: 768,
        }),
    ];

    // Raw: 300 × 260 at (10, 20) is four tiles of at most 256 × 256, row by row; each
    // decompresses to its pixels with alpha 255, and carries its content size.
    s.server.write(&update(&[raw(10, 20, 300, 260)]));
    let frame = s.next_frame();
    assert_eq!(
        frame.first(),
        Some(&Message::Display(DisplayMessage::FrameBegin { frame: 1 }))
    );
    assert_eq!(
        frame.last(),
        Some(&Message::Display(DisplayMessage::FrameEnd { frame: 1 }))
    );
    let rects: Vec<_> = tiles(&frame)
        .iter()
        .map(|c| (c.x, c.y, c.width, c.height))
        .collect();
    assert_eq!(
        rects,
        [
            (10, 20, 256, 256),
            (266, 20, 44, 256),
            (10, 276, 256, 4),
            (266, 276, 44, 4)
        ]
    );
    let source = pattern(300, 260);
    for c in tiles(&frame) {
        assert_eq!((c.surface, c.codec), (1, 1));
        let n = usize::from(c.width) * usize::from(c.height) * 4;
        assert_eq!(
            zstd::zstd_safe::get_frame_content_size(&c.payload).ok(),
            Some(Some(n as u64))
        );
        let pixels = zstd::bulk::decompress(&c.payload, n).unwrap();
        for row in 0..usize::from(c.height) {
            for col in 0..usize::from(c.width) {
                let (sx, sy) = (usize::from(c.x - 10) + col, usize::from(c.y - 20) + row);
                let want = &source[(sy * 300 + sx) * 4..][..3];
                let got = &pixels[(row * usize::from(c.width) + col) * 4..][..4];
                assert_eq!(&got[..3], want);
                assert_eq!(got[3], 255);
            }
        }
    }
    stream.extend(frame);
    assert_eq!(s.server.request(), (true, 1024, 768), "then incremental");

    // CopyRect, and a Cursor in the same update.
    s.server.write(&update(&[
        copy(100, 50, 40, 30, 0, 0),
        cursor_rect(3, 40, 9, 2),
    ]));
    let frame = s.next_frame();
    assert_eq!(
        frame[1],
        Message::Display(DisplayMessage::SurfaceToSurface {
            source: 1,
            rect: [0, 0, 40, 30],
            destination: 1,
            points: vec![100, 50],
        })
    );
    let Message::Cursor(CursorMessage::CursorShape(shape)) = &frame[2] else {
        panic!("{:?}", frame[2]);
    };
    // The hotspot is clamped into the shape; alpha is the mask's.
    assert_eq!(
        (shape.width, shape.height, shape.hot_x, shape.hot_y),
        (9, 2, 3, 1)
    );
    assert_eq!(&shape.pixels[..4], &[0, 0, 0, 255]);
    assert_eq!(&shape.pixels[8 * 4..9 * 4], &[0, 0, 0, 0]);
    stream.extend(frame);
    assert_eq!(s.server.request(), (true, 1024, 768));

    // An update with nothing to draw makes no frame: a hidden cursor and an empty Raw rect.
    s.server.write(&update(&[
        cursor_rect(0, 0, 0, 0)[..12].to_vec(),
        header(5, 5, 0, 0, 0),
    ]));
    let (display, _) = s.collect(200);
    assert_eq!(
        display,
        [Message::Cursor(CursorMessage::CursorShape(
            CursorShape::default()
        ))]
    );
    stream.extend(display);
    assert_eq!(s.server.request(), (true, 1024, 768));

    // DesktopSize: a new epoch and surface, and a non-incremental request for the new size.
    // A Raw rect after it in the same update is checked against the new size.
    s.server.write(&update(&[
        header(0, 0, 800, 600, -223),
        raw(700, 500, 100, 100),
    ]));
    let frame = s.next_frame();
    assert_eq!(
        frame[..3],
        [
            Message::Display(DisplayMessage::Epoch {
                epoch: 2,
                reason: EpochReason::Resize
            }),
            Message::Display(DisplayMessage::CreateSurface {
                surface: 1,
                width: 800,
                height: 600
            }),
            Message::Display(DisplayMessage::FrameBegin { frame: 3 }),
        ]
    );
    stream.extend(frame);
    assert_eq!(s.server.request(), (false, 800, 600));
    // A rect within the old size but not the new one is a violation now.
    s.server.write(&update(&[raw(900, 0, 10, 10)]));
    let (display, _) = s.collect(200);
    assert!(display.is_empty());
    assert!(matches!(s.outcome(), Outcome::Protocol(_)));

    check_rules(&stream).unwrap();
    // The checker catches a broken stream.
    let mut broken = stream.clone();
    broken.remove(0);
    assert!(check_rules(&broken).is_err());
}

// ---------------------------------------------------------------------------------------------
// ZRLE

/// A ZRLE encoder for the tests: one zlib stream across rects, as a server keeps.
struct ZrleServer(flate2::Compress);

impl ZrleServer {
    fn new() -> Self {
        Self(flate2::Compress::new(flate2::Compression::default(), true))
    }

    /// A ZRLE rect: its header, then `data` compressed and sync-flushed, with its length.
    fn rect(&mut self, x: u16, y: u16, w: u16, h: u16, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len() + 1024);
        let mut at = 0;
        loop {
            out.reserve(64 * 1024);
            let before = self.0.total_in();
            self.0
                .compress_vec(&data[at..], &mut out, flate2::FlushCompress::Sync)
                .unwrap();
            at += (self.0.total_in() - before) as usize;
            if at == data.len() && out.len() < out.capacity() {
                break;
            }
        }
        let mut m = header(x, y, w, h, 16);
        m.extend_from_slice(&(out.len() as u32).to_be_bytes());
        m.extend_from_slice(&out);
        m
    }
}

/// A tile of `tw` × `th` in ZRLE subencoding family `kind` (0 raw, 1 solid, 2, 3 and 16 packed
/// palettes, 128 plain RLE, 130 palette RLE): its pixels, and its uncompressed data.
fn zrle_tile(kind: u8, tw: usize, th: usize, seed: usize) -> (Vec<[u8; 3]>, Vec<u8>) {
    let colour = |i: usize| {
        [
            (i * 53 + seed) as u8,
            (i * 31 + 7) as u8,
            (i * 17 + seed * 3) as u8,
        ]
    };
    let n = tw * th;
    let mut data = Vec::new();
    let pixels: Vec<[u8; 3]> = match kind {
        0 => {
            data.push(0);
            let p: Vec<_> = (0..n).map(|i| colour(i % 251 + i / 97)).collect();
            p.iter().for_each(|c| data.extend_from_slice(c));
            p
        }
        1 => {
            data.push(1);
            data.extend_from_slice(&colour(seed));
            vec![colour(seed); n]
        }
        2 | 3 | 16 => {
            let size = usize::from(kind);
            data.push(kind);
            (0..size).for_each(|i| data.extend_from_slice(&colour(i)));
            let bits = match size {
                2 => 1,
                3 | 4 => 2,
                _ => 4,
            };
            let mut p = Vec::new();
            for y in 0..th {
                let mut row = vec![0u8; (tw * bits).div_ceil(8)];
                for x in 0..tw {
                    let index = (x * 3 + y + seed) % size;
                    row[x * bits / 8] |= (index as u8) << (8 - bits - (x * bits) % 8);
                    p.push(colour(index));
                }
                data.extend_from_slice(&row);
            }
            p
        }
        128 => {
            // Runs of 1, 300 (two run bytes past 255: 255, 44) and 600, until the tile is full.
            data.push(128);
            let mut p = Vec::new();
            for (i, len) in [1usize, 300, 600].iter().cycle().enumerate() {
                if p.len() == n {
                    break;
                }
                let len = (*len).min(n - p.len());
                data.extend_from_slice(&colour(i));
                let mut left = len - 1;
                while left >= 255 {
                    data.push(255);
                    left -= 255;
                }
                data.push(left as u8);
                p.extend(std::iter::repeat_n(colour(i), len));
            }
            p
        }
        130 => {
            // Five colours: single pixels, and runs of 70.
            data.push(128 + 5);
            (0..5).for_each(|i| data.extend_from_slice(&colour(i)));
            let mut p = Vec::new();
            let mut i = 0;
            while p.len() < n {
                let index = i % 5;
                if i % 2 == 0 {
                    data.push(index as u8);
                    p.push(colour(index));
                } else {
                    let len = 70.min(n - p.len());
                    data.push(0x80 | index as u8);
                    data.push((len - 1) as u8);
                    p.extend(std::iter::repeat_n(colour(index), len));
                }
                i += 1;
            }
            p
        }
        other => panic!("no tile kind {other}"),
    };
    (pixels, data)
}

/// A rect of `w` × `h` in ZRLE, each tile of a kind in turn: its pixels (R, G, B, rows top to
/// bottom), and its uncompressed data.
fn zrle_image(w: usize, h: usize) -> (Vec<[u8; 3]>, Vec<u8>) {
    let kinds = [0u8, 1, 2, 3, 16, 128, 130];
    let mut image = vec![[0u8; 3]; w * h];
    let mut data = Vec::new();
    let mut k = 0;
    for ty in (0..h).step_by(64) {
        for tx in (0..w).step_by(64) {
            let (tw, th) = ((w - tx).min(64), (h - ty).min(64));
            let (pixels, tile) = zrle_tile(kinds[k % kinds.len()], tw, th, k);
            for (i, p) in pixels.iter().enumerate() {
                image[(ty + i / tw) * w + tx + i % tw] = *p;
            }
            data.extend(tile);
            k += 1;
        }
    }
    (image, data)
}

/// The tiles' pixels, checked against `image` (a rect at `origin` of `w` wide), every alpha 255.
fn assert_tiles_show(tiles: &[&Codec], origin: (u16, u16), w: usize, image: &[[u8; 3]]) {
    let mut covered = 0;
    for c in tiles {
        assert_eq!((c.surface, c.codec), (1, 1));
        assert!(c.width <= 256 && c.height <= 256);
        let n = usize::from(c.width) * usize::from(c.height) * 4;
        let pixels = zstd::bulk::decompress(&c.payload, n).unwrap();
        for row in 0..usize::from(c.height) {
            for col in 0..usize::from(c.width) {
                let (sx, sy) = (
                    usize::from(c.x - origin.0) + col,
                    usize::from(c.y - origin.1) + row,
                );
                let got = &pixels[(row * usize::from(c.width) + col) * 4..][..4];
                assert_eq!(&got[..3], &image[sy * w + sx], "({sx}, {sy})");
                assert_eq!(got[3], 255);
            }
        }
        covered += n / 4;
    }
    assert_eq!(covered, image.len(), "the tiles cover the rect once");
}

#[test]
fn rfb_zrle_decodes_into_raw_tiles() {
    let mut s = start(1024, 768, None);
    s.opened(1024, 768);
    let mut z = ZrleServer::new();
    // 300 × 260 at (10, 20): every subencoding, tiles cut at the right and bottom edges, and
    // the same zstd-raw tiles as Raw's, of at most 256 × 256.
    let (image, data) = zrle_image(300, 260);
    s.server.write(&update(&[z.rect(10, 20, 300, 260, &data)]));
    let frame = s.next_frame();
    let rects: Vec<_> = tiles(&frame)
        .iter()
        .map(|c| (c.x, c.y, c.width, c.height))
        .collect();
    assert_eq!(
        rects,
        [
            (10, 20, 256, 256),
            (266, 20, 44, 256),
            (10, 276, 256, 4),
            (266, 276, 44, 4)
        ]
    );
    assert_tiles_show(&tiles(&frame), (10, 20), 300, &image);
    assert_eq!(s.server.request(), (true, 1024, 768));

    // The stream carries on: a second update in the same zlib stream, two rects, and one of
    // them empty (its data inflates to nothing).
    let (small, small_data) = zrle_image(70, 5);
    s.server.write(&update(&[
        z.rect(900, 700, 70, 5, &small_data),
        z.rect(0, 0, 0, 0, &[]),
    ]));
    let frame = s.next_frame();
    assert_tiles_show(&tiles(&frame), (900, 700), 70, &small);
    assert_eq!(s.server.request(), (true, 1024, 768));

    // A whole 1024 × 768 screen.
    let (screen, screen_data) = zrle_image(1024, 768);
    s.server
        .write(&update(&[z.rect(0, 0, 1024, 768, &screen_data)]));
    let frame = s.next_frame();
    assert_tiles_show(&tiles(&frame), (0, 0), 1024, &screen);
    assert_eq!(s.stop(), Outcome::Stopped);
}

#[test]
fn rfb_rejects_malformed_zrle() {
    let tile = |data: &[u8]| -> Vec<u8> {
        let mut z = ZrleServer::new();
        update(&[z.rect(0, 0, 8, 2, data)])
    };
    let solid = [1u8, 9, 9, 9];
    let mut past_tiles = solid.to_vec();
    past_tiles.push(0);
    let mut huge = update(&[header(0, 0, 8, 2, 16)]);
    huge.extend_from_slice(&(64 * 1024 * 1024u32).to_be_bytes());
    let mut not_zlib = update(&[header(0, 0, 8, 2, 16)]);
    not_zlib.extend_from_slice(&8u32.to_be_bytes());
    not_zlib.extend_from_slice(b"notzlib!");
    let mut z = ZrleServer::new();
    let outside = update(&[z.rect(60, 40, 8, 16, &solid)]);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("data that ends inside a tile", tile(&[0, 1, 2, 3])),
        ("data past the tiles", tile(&past_tiles)),
        ("an unused subencoding", tile(&[17])),
        ("subencoding 129", tile(&[129])),
        ("a packed palette index past the palette", {
            // Three colours, 2 bits an index: 3 is past them.
            let mut d = vec![3, 1, 1, 1, 2, 2, 2, 3, 3, 3];
            d.extend_from_slice(&[0b1100_0000, 0, 0, 0]);
            tile(&d)
        }),
        (
            "a palette RLE index past the palette",
            tile(&[130, 1, 1, 1, 2, 2, 2, 5]),
        ),
        ("a plain RLE run past the tile", tile(&[128, 1, 2, 3, 16])),
        (
            "a palette RLE run past the tile",
            tile(&[130, 1, 1, 1, 2, 2, 2, 0x81, 16]),
        ),
        ("a length over what its tiles can take", huge),
        ("data that isn't zlib", not_zlib),
        ("a rect outside the framebuffer", outside),
    ];
    for (what, bytes) in cases {
        let mut s = start(64, 48, None);
        s.opened(64, 48);
        s.server.write(&bytes);
        let (display, other) = s.collect(300);
        assert!(display.is_empty(), "{what}: {display:?}");
        assert!(other.is_empty(), "{what}: {other:?}");
        match s.outcome() {
            Outcome::Protocol(detail) => assert!(!detail.is_empty(), "{what}"),
            other => panic!("{what}: {other:?}"),
        }
    }
    assert!(
        super::zrle::max_compressed(Rect {
            x: 0,
            y: 0,
            width: 8192,
            height: 4096,
            encoding: 16
        }) < u64::from(u32::MAX)
    );
}

// Tight

/// A Tight encoder for the tests: four zlib streams across rects, as a server keeps.
struct TightServer([flate2::Compress; 4]);

/// A compact length: 7 bits a byte, low first, the third byte's 8.
fn compact(len: usize) -> Vec<u8> {
    assert!(len < 1 << 22);
    if len < 0x80 {
        vec![len as u8]
    } else if len < 0x4000 {
        vec![len as u8 | 0x80, (len >> 7) as u8]
    } else {
        vec![len as u8 | 0x80, (len >> 7) as u8 | 0x80, (len >> 14) as u8]
    }
}

/// A Tight filter, with what goes before the data.
enum TightFilter<'a> {
    /// No filter byte: copy.
    Plain,
    Copy,
    Palette(&'a [[u8; 3]]),
    Gradient,
}

impl TightServer {
    fn new() -> Self {
        Self(std::array::from_fn(|_| {
            flate2::Compress::new(flate2::Compression::default(), true)
        }))
    }

    /// A basic rect on `stream`, `reset` its control byte's low bits: its header, its filter,
    /// then `data` as it is (under 12 bytes) or compressed and sync-flushed, with its length.
    fn basic(
        &mut self,
        (x, y, w, h): (u16, u16, u16, u16),
        stream: usize,
        reset: u8,
        filter: TightFilter,
        data: &[u8],
    ) -> Vec<u8> {
        let explicit = !matches!(filter, TightFilter::Plain);
        let mut m = header(x, y, w, h, 7);
        if reset != 0 {
            // A server resets a stream it starts again.
            for i in 0..4 {
                if reset & (1 << i) != 0 {
                    self.0[i] = flate2::Compress::new(flate2::Compression::default(), true);
                }
            }
        }
        m.push(reset | ((stream as u8 | if explicit { 4 } else { 0 }) << 4));
        match filter {
            TightFilter::Plain => {}
            TightFilter::Copy => m.push(0),
            TightFilter::Palette(colours) => {
                m.push(1);
                m.push((colours.len() - 1) as u8);
                colours.iter().for_each(|c| m.extend_from_slice(c));
            }
            TightFilter::Gradient => m.push(2),
        }
        if data.len() < 12 {
            m.extend_from_slice(data);
            return m;
        }
        let z = &mut self.0[stream];
        let mut out = Vec::with_capacity(data.len() + 1024);
        let mut at = 0;
        loop {
            out.reserve(64 * 1024);
            let before = z.total_in();
            z.compress_vec(&data[at..], &mut out, flate2::FlushCompress::Sync)
                .unwrap();
            at += (z.total_in() - before) as usize;
            if at == data.len() && out.len() < out.capacity() {
                break;
            }
        }
        m.extend(compact(out.len()));
        m.extend_from_slice(&out);
        m
    }
}

fn tight_fill(x: u16, y: u16, w: u16, h: u16, rgb: [u8; 3]) -> Vec<u8> {
    let mut m = header(x, y, w, h, 7);
    m.push(0x80);
    m.extend_from_slice(&rgb);
    m
}

/// A real JPEG of `w` × `h` (salsa frame's encoder).
fn jpeg_of(w: u16, h: u16) -> Vec<u8> {
    let rgb: Vec<u8> = (0..usize::from(w) * usize::from(h) * 3)
        .map(|i| (i * 7) as u8)
        .collect();
    salsa_frame::jpeg::encode(&rgb, w, h, 80).unwrap()
}

/// A Tight JPEG rect at (`x`, `y`), `w` × `h`, carrying `jpeg`.
fn tight_jpeg_with(x: u16, y: u16, w: u16, h: u16, jpeg: &[u8]) -> Vec<u8> {
    let mut m = header(x, y, w, h, 7);
    m.push(0x90);
    m.extend(compact(jpeg.len()));
    m.extend_from_slice(jpeg);
    m
}

/// A Tight JPEG rect of a real JPEG of its size.
fn tight_jpeg(x: u16, y: u16, w: u16, h: u16) -> Vec<u8> {
    tight_jpeg_with(x, y, w, h, &jpeg_of(w, h))
}

/// A picture of `w` × `h` with smooth and sharp parts, R, G, B.
fn tight_image(w: usize, h: usize, seed: usize) -> Vec<[u8; 3]> {
    (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            [
                (x * 3 + seed) as u8,
                (y * 2 + x / 7) as u8,
                if (x / 5 + y / 3) % 4 == 0 {
                    250
                } else {
                    (x ^ y) as u8
                },
            ]
        })
        .collect()
}

/// Tight's gradient filter of `image`: each component less `left + above − above-left`,
/// clamped, as TigerVNC's encoder makes it.
fn gradient(w: usize, image: &[[u8; 3]]) -> Vec<u8> {
    let at = |x: usize, y: usize, c: usize| i16::from(image[y * w + x][c]);
    let mut data = Vec::new();
    for (i, p) in image.iter().enumerate() {
        let (x, y) = (i % w, i / w);
        for (c, &v) in p.iter().enumerate() {
            let left = if x > 0 { at(x - 1, y, c) } else { 0 };
            let up = if y > 0 { at(x, y - 1, c) } else { 0 };
            let corner = if x > 0 && y > 0 {
                at(x - 1, y - 1, c)
            } else {
                0
            };
            let guess = (left + up - corner).clamp(0, 255) as u8;
            data.push(v.wrapping_sub(guess));
        }
    }
    data
}

/// A palette's indices for `image` (each pixel one of `colours`): 1 bit for two colours, rows
/// padded to a byte, else a byte each.
fn indices(w: usize, image: &[[u8; 3]], colours: &[[u8; 3]]) -> Vec<u8> {
    let index = |p: &[u8; 3]| colours.iter().position(|c| c == p).unwrap() as u8;
    if colours.len() != 2 {
        return image.iter().map(index).collect();
    }
    let mut data = Vec::new();
    for row in image.chunks(w) {
        let mut bytes = vec![0u8; w.div_ceil(8)];
        for (x, p) in row.iter().enumerate() {
            bytes[x / 8] |= index(p) << (7 - x % 8);
        }
        data.extend(bytes);
    }
    data
}

fn rgb_bytes(image: &[[u8; 3]]) -> Vec<u8> {
    image.iter().flatten().copied().collect()
}

#[test]
fn rfb_tight_decodes_into_raw_tiles() {
    let mut s = start(1024, 768, None);
    s.opened(1024, 768);
    let mut t = TightServer::new();

    // Fill: 300 × 260 of one colour, in the same zstd-raw tiles as Raw's.
    s.server
        .write(&update(&[tight_fill(10, 20, 300, 260, [9, 200, 31])]));
    let frame = s.next_frame();
    let rects: Vec<_> = tiles(&frame)
        .iter()
        .map(|c| (c.x, c.y, c.width, c.height))
        .collect();
    assert_eq!(
        rects,
        [
            (10, 20, 256, 256),
            (266, 20, 44, 256),
            (10, 276, 256, 4),
            (266, 276, 44, 4)
        ]
    );
    assert_tiles_show(
        &tiles(&frame),
        (10, 20),
        300,
        &vec![[9, 200, 31]; 300 * 260],
    );
    assert_eq!(s.server.request(), (true, 1024, 768));

    // Copy, without a filter byte and with one, on two streams; bands of 256 rows.
    let image = tight_image(300, 260, 1);
    let small = tight_image(70, 5, 2);
    s.server.write(&update(&[
        t.basic(
            (10, 20, 300, 260),
            0,
            0,
            TightFilter::Plain,
            &rgb_bytes(&image),
        ),
        t.basic(
            (900, 700, 70, 5),
            1,
            0,
            TightFilter::Copy,
            &rgb_bytes(&small),
        ),
    ]));
    let frame = s.next_frame();
    let all = tiles(&frame);
    assert_tiles_show(&all[..4], (10, 20), 300, &image);
    assert_tiles_show(&all[4..], (900, 700), 70, &small);
    assert_eq!(s.server.request(), (true, 1024, 768));

    // Palettes: two colours at a bit an index (a width that isn't a whole byte), and five at a
    // byte; the gradient; the streams carry on from the rects before.
    let two = [[1, 2, 3], [200, 100, 50]];
    let five = [
        [0, 0, 0],
        [255, 255, 255],
        [10, 20, 30],
        [7, 7, 7],
        [90, 0, 90],
    ];
    let pick = |w: usize, h: usize, colours: &[[u8; 3]]| -> Vec<[u8; 3]> {
        (0..w * h)
            .map(|i| colours[(i * 7 + i / w) % colours.len()])
            .collect()
    };
    let (p2, p5) = (pick(77, 40, &two), pick(130, 33, &five));
    let smooth: Vec<[u8; 3]> = (0..200 * 300)
        .map(|i| {
            let (x, y) = (i % 200, i / 200);
            [(x + y) as u8, (x * 2) as u8, (255 - y) as u8]
        })
        .collect();
    let mut sharp = tight_image(200, 300, 3);
    sharp[0] = [255, 0, 255];
    s.server.write(&update(&[
        t.basic(
            (0, 0, 77, 40),
            2,
            0,
            TightFilter::Palette(&two),
            &indices(77, &p2, &two),
        ),
        t.basic(
            (100, 0, 130, 33),
            0,
            0,
            TightFilter::Palette(&five),
            &indices(130, &p5, &five),
        ),
        t.basic(
            (300, 0, 200, 300),
            3,
            0,
            TightFilter::Gradient,
            &gradient(200, &smooth),
        ),
        t.basic(
            (600, 0, 200, 300),
            3,
            0,
            TightFilter::Gradient,
            &gradient(200, &sharp),
        ),
    ]));
    let frame = s.next_frame();
    let all = tiles(&frame);
    assert_tiles_show(&all[..1], (0, 0), 77, &p2);
    assert_tiles_show(&all[1..2], (100, 0), 130, &p5);
    assert_tiles_show(&all[2..4], (300, 0), 200, &smooth);
    assert_tiles_show(&all[4..], (600, 0), 200, &sharp);
    assert_eq!(s.server.request(), (true, 1024, 768));

    // Data under 12 bytes comes as it is; a stream reset (its control bit) starts it again; an
    // empty rect draws nothing.
    let tiny = [[1, 2, 3], [4, 5, 6], [7, 8, 9]];
    let again = tight_image(40, 40, 4);
    s.server.write(&update(&[
        t.basic((0, 0, 3, 1), 2, 0, TightFilter::Plain, &rgb_bytes(&tiny)),
        t.basic(
            (0, 100, 40, 40),
            2,
            0b0100,
            TightFilter::Plain,
            &rgb_bytes(&again),
        ),
        t.basic((0, 0, 0, 0), 1, 0, TightFilter::Plain, &[]),
        // Empty, but with rows or columns: no data, and nothing drawn.
        t.basic((0, 0, 0, 300), 1, 0, TightFilter::Plain, &[]),
        t.basic((0, 0, 300, 0), 1, 0, TightFilter::Palette(&five), &[]),
        tight_fill(5, 5, 0, 300, [1, 2, 3]),
    ]));
    let frame = s.next_frame();
    let all = tiles(&frame);
    assert_eq!(all.len(), 2);
    assert_tiles_show(&all[..1], (0, 0), 3, &tiny);
    assert_tiles_show(&all[1..], (0, 100), 40, &again);
    let stats: serde_json::Value = serde_json::from_str(&s.stats.json()).unwrap();
    assert_eq!(stats["rects"]["tight"], 9, "{stats}");
    assert_eq!(
        stats["tight"],
        serde_json::json!({"fill": 1, "copy": 4, "palette": 2, "gradient": 2, "jpeg": 0, "jpeg_asked": false}),
        "{stats}"
    );
    assert_eq!(s.stop(), Outcome::Stopped);
}

#[test]
fn rfb_rejects_malformed_tight() {
    let one = |m: Vec<u8>| update(&[m]);
    let copy = |w: u16, h: u16, data: &[u8]| {
        let mut t = TightServer::new();
        t.basic((0, 0, w, h), 0, 0, TightFilter::Plain, data)
    };
    let three = [[1, 1, 1], [2, 2, 2], [3, 3, 3]];
    let mut huge = header(0, 0, 8, 8, 7);
    huge.push(0);
    huge.extend(compact(8000));
    let mut not_zlib = header(0, 0, 8, 8, 7);
    not_zlib.push(0);
    not_zlib.extend(compact(12));
    not_zlib.extend_from_slice(b"not zlib at!");
    let cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "compression 10 (TightPNG's)",
            one({
                let mut m = header(0, 0, 4, 4, 7);
                m.push(0xA0);
                m
            }),
        ),
        (
            "filter 3",
            one({
                let mut m = header(0, 0, 4, 4, 7);
                m.extend_from_slice(&[0x40, 3]);
                m
            }),
        ),
        ("data that ends inside its rows", one(copy(8, 8, &[7; 100]))),
        ("data past its rows", one(copy(8, 8, &[7; 200]))),
        ("a length over what its rows can take", one(huge)),
        ("data that isn't zlib", one(not_zlib)),
        ("a palette index past the palette", {
            let mut t = TightServer::new();
            one(t.basic((0, 0, 8, 8), 0, 0, TightFilter::Palette(&three), &[3; 64]))
        }),
        (
            "a JPEG the session didn't ask for",
            one(tight_jpeg(0, 0, 8, 8)),
        ),
        (
            "a rect outside the framebuffer",
            one(tight_fill(60, 40, 8, 16, [1, 2, 3])),
        ),
        ("a fill cut short", {
            let mut m = one(tight_fill(0, 0, 8, 8, [1, 2, 3]));
            m.pop();
            m
        }),
    ];
    for (what, bytes) in cases {
        let mut s = start(64, 48, None);
        s.opened(64, 48);
        s.server.write(&bytes);
        s.server.0.shutdown(std::net::Shutdown::Write).unwrap();
        let (display, other) = s.collect(300);
        assert!(display.is_empty(), "{what}: {display:?}");
        assert!(other.is_empty(), "{what}: {other:?}");
        match s.outcome() {
            Outcome::Protocol(detail) => assert!(!detail.is_empty(), "{what}"),
            other => panic!("{what}: {other:?}"),
        }
    }
    // Basic compression is 2048 wide at most; a fill may be wider.
    let mut s = start(4096, 16, None);
    s.opened(4096, 16);
    s.server
        .write(&update(&[tight_fill(0, 0, 4096, 16, [5, 5, 5])]));
    assert_eq!(tiles(&s.next_frame()).len(), 16);
    s.server.write(&update(&[copy(2049, 1, &[0; 2049 * 3])]));
    match s.outcome() {
        Outcome::Protocol(detail) => assert!(detail.contains("2048"), "{detail}"),
        other => panic!("{other:?}"),
    }
    // An agent's session never asked for Tight (ZRLE is its).
    let mut s = start_agent(64, 48);
    s.opened(64, 48);
    s.server
        .write(&update(&[tight_fill(0, 0, 8, 8, [1, 2, 3])]));
    assert!(matches!(s.outcome(), Outcome::Protocol(_)));
    assert_eq!(
        super::tight::max_compressed(u64::MAX / 2),
        super::tight::MAX_LENGTH
    );
}

/// Tight's JPEG: once the edge says so (`ToAdapter::Jpeg`), a person's session sends a new
/// SetEncodings with a quality level, and passes each JPEG rect on as it came, as one `jpeg`
/// codec; told otherwise, it sends the lossless one again, and still takes a JPEG the server
/// composed before it read that.
#[test]
fn rfb_tight_jpeg_passes_through_once_asked() {
    let mut s = start(64, 48, None);
    s.opened(64, 48);
    s.send(Event::Jpeg(true));
    assert_eq!(
        s.server.message(),
        (2, rfb::PERSON_JPEG_ENCODINGS[1..].to_vec())
    );
    assert_eq!(
        rfb::PERSON_JPEG_ENCODINGS[..rfb::PERSON_ENCODINGS.len()],
        [&[2, 0, 0, 15][..], &rfb::PERSON_ENCODINGS[4..]].concat()
    );
    assert_eq!(
        rfb::PERSON_JPEG_ENCODINGS[rfb::PERSON_ENCODINGS.len()..],
        rfb::encoding::JPEG_QUALITY.to_be_bytes()
    );
    // Said again, nothing more is sent.
    s.send(Event::Jpeg(true));
    s.server.quiet(100);

    let jpeg = jpeg_of(40, 24);
    s.server.write(&update(&[
        tight_jpeg_with(8, 4, 40, 24, &jpeg),
        tight_fill(0, 0, 8, 8, [1, 2, 3]),
    ]));
    let frame = s.next_frame();
    let codecs = tiles(&frame);
    assert_eq!(codecs.len(), 2, "{frame:?}");
    let c = codecs[0];
    assert_eq!(
        (c.codec, c.x, c.y, c.width, c.height),
        (CODEC_JPEG, 8, 4, 40, 24)
    );
    assert_eq!(c.payload, jpeg, "as the server sent it");
    assert_eq!(codecs[1].codec, CODEC_ZSTD_RAW);
    assert_eq!(s.server.request(), (true, 64, 48));
    let stats: serde_json::Value = serde_json::from_str(&s.stats.json()).unwrap();
    assert_eq!(stats["rects"]["tight"], 2, "{stats}");
    assert_eq!(stats["tight"]["jpeg"], 1, "{stats}");
    assert_eq!(stats["tight"]["jpeg_asked"], true, "{stats}");

    // Off: the lossless encodings again; a JPEG composed before the server read them passes.
    s.send(Event::Jpeg(false));
    assert_eq!(s.server.message(), (2, rfb::PERSON_ENCODINGS[1..].to_vec()));
    s.server.write(&update(&[tight_jpeg(0, 0, 16, 8)]));
    assert_eq!(tiles(&s.next_frame())[0].codec, CODEC_JPEG);
    let stats: serde_json::Value = serde_json::from_str(&s.stats.json()).unwrap();
    assert_eq!(stats["tight"]["jpeg"], 2, "{stats}");
    assert_eq!(stats["tight"]["jpeg_asked"], false, "{stats}");
    assert_eq!(s.stop(), Outcome::Stopped);
}

/// TigerVNC's updates once JPEG is on (as captured from one): a person's session asks for
/// LastRect, so an update counts 0xFFFF rects and ends at the LastRect marker (x = y = w = h = 0,
/// -224); an update counting its rects may end at one too. Unasked, TigerVNC writes that marker
/// after an update counting 0 (with JPEG of a video, the client's pointer moving), which read as
/// two empty updates and then a message of type 255. An agent's session doesn't ask for it,
/// and a LastRect rect there is a violation.
#[test]
fn rfb_last_rect_ends_an_update() {
    let marker = header(0, 0, 0, 0, rfb::encoding::LAST_RECT);
    assert_eq!(
        marker,
        hex("0000 0000 0000 0000 ffffff20".replace(' ', "").as_str())
    );
    let mut s = start(64, 48, None);
    s.opened(64, 48);
    s.send(Event::Jpeg(true));
    s.server.message();
    let mut uncounted = vec![0, 0, 0xff, 0xff];
    uncounted.extend(tight_jpeg(8, 4, 16, 8));
    uncounted.extend(tight_fill(0, 0, 8, 8, [1, 2, 3]));
    uncounted.extend(&marker);
    s.server.write(&uncounted);
    let frame = s.next_frame();
    let codecs = tiles(&frame);
    assert_eq!(codecs.len(), 2, "{frame:?}");
    assert_eq!(codecs[0].codec, CODEC_JPEG);
    assert_eq!(s.server.request(), (true, 64, 48));
    // An update of nothing but the marker (the lossless refresh's empty one), then one counting
    // three rects that ends at a marker after one, then one counted: each read whole.
    let mut nothing = vec![0, 0, 0xff, 0xff];
    nothing.extend(&marker);
    s.server.write(&nothing);
    assert_eq!(s.server.request(), (true, 64, 48));
    let mut early = vec![0, 0, 0, 3];
    early.extend(tight_fill(0, 0, 8, 8, [4, 5, 6]));
    early.extend(&marker);
    s.server.write(&early);
    let frame = s.next_frame();
    assert_eq!(tiles(&frame).len(), 1, "{frame:?}");
    assert_eq!(s.server.request(), (true, 64, 48));
    s.server.write(&update(&[raw(4, 4, 2, 2)]));
    let frame = s.next_frame();
    let codecs = tiles(&frame);
    assert_eq!(
        (codecs.len(), codecs[0].x, codecs[0].y),
        (1, 4, 4),
        "{frame:?}"
    );
    assert_eq!(s.stop(), Outcome::Stopped);

    let mut s = start_agent(64, 48);
    s.opened(64, 48);
    s.server.write(&update(&[marker]));
    assert!(matches!(s.outcome(), Outcome::Protocol(_)));
}

/// An agent's session never asks for JPEG: the edge's `Jpeg` sends its
/// server nothing, and a JPEG rect (in Tight, which it never asked for either) is a violation.
#[test]
fn vnc_agent_session_never_asks_for_jpeg() {
    let mut s = start_agent(64, 48);
    s.opened(64, 48);
    s.send(Event::Jpeg(true));
    s.server.quiet(100);
    let stats: serde_json::Value = serde_json::from_str(&s.stats.json()).unwrap();
    assert_eq!(stats["tight"]["jpeg_asked"], false, "{stats}");
    s.server.write(&update(&[tight_jpeg(0, 0, 8, 8)]));
    assert!(matches!(s.outcome(), Outcome::Protocol(_)));
}

/// A JPEG may be larger than its rect's pixels: a rect a few rows high is mostly the padding of
/// its 16 × 16 units, it carries its tables whatever its size, and at a high quality it spends
/// more than a byte a sample. TigerVNC
/// sends such rects (1000 × 6 in 24,487 bytes, 480 × 3 in 9,381), which once ended the session
/// as a protocol violation. They pass on as they came.
#[test]
fn rfb_tight_takes_a_thin_jpeg_larger_than_its_pixels() {
    for (w, h, len) in [(1000u16, 6u16, 24_487usize), (480, 3, 9_381)] {
        // A JPEG of the rect, as long as TigerVNC's was: a comment segment after its SOI makes
        // up the bytes (the adapter reads a JPEG's frame header, and passes the rest on).
        let base = jpeg_of(w, h);
        let pad = len - base.len() - 4;
        let mut jpeg = base[..2].to_vec();
        jpeg.extend([0xFF, 0xFE]);
        jpeg.extend(((pad + 2) as u16).to_be_bytes());
        jpeg.extend(std::iter::repeat_n(0x20, pad));
        jpeg.extend_from_slice(&base[2..]);
        assert_eq!(jpeg.len(), len);
        let raw = u64::from(w) * u64::from(h) * 3;
        assert!(
            jpeg.len() as u64 > super::tight::max_compressed(raw),
            "{w} × {h}: more than its pixels and deflate's overhead"
        );
        assert!(jpeg.len() as u64 <= super::tight::max_jpeg(u64::from(w), u64::from(h)));
        let mut s = start(1024, 48, None);
        s.opened(1024, 48);
        s.send(Event::Jpeg(true));
        assert_eq!(s.server.message().0, 2);
        s.server
            .write(&update(&[tight_jpeg_with(0, 0, w, h, &jpeg)]));
        let frame = s.next_frame();
        let codecs = tiles(&frame);
        assert_eq!(codecs.len(), 1, "{w} × {h}: {frame:?}");
        assert_eq!(codecs[0].codec, CODEC_JPEG);
        assert_eq!(codecs[0].payload, jpeg, "as the server sent it");
    }
    // The bound is the padded size's, and a Tight length's at most.
    assert_eq!(super::tight::max_jpeg(16, 8), 16 * 16 * 24 + 4096);
    assert_eq!(super::tight::max_jpeg(480, 3), 480 * 16 * 24 + 4096);
    assert_eq!(super::tight::max_jpeg(4096, 2160), super::tight::MAX_LENGTH);
}

/// A JPEG in a session that asked for it is checked before anything of it is forwarded: its
/// size is its rect's, its frame one the decoders take (SOF0 to SOF2 of 8 bits, 1 or 3
/// components), its length within what its rect's pixels can take.
#[test]
fn rfb_rejects_malformed_tight_jpeg() {
    let good = jpeg_of(16, 8);
    let sof = good.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
    let with = |at: usize, value: u8| {
        let mut j = good.clone();
        j[at] = value;
        j
    };
    let mut huge = header(0, 0, 16, 8, 7);
    huge.push(0x90);
    huge.extend(compact(super::tight::max_jpeg(16, 8) as usize + 1));
    let cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "a JPEG wider than its rect",
            tight_jpeg_with(0, 0, 15, 8, &good),
        ),
        (
            "a JPEG higher than its rect",
            tight_jpeg_with(0, 0, 16, 9, &good),
        ),
        (
            "a lossless JPEG",
            tight_jpeg_with(0, 0, 16, 8, &with(sof + 1, 0xC3)),
        ),
        (
            "an arithmetic JPEG",
            tight_jpeg_with(0, 0, 16, 8, &with(sof + 1, 0xC9)),
        ),
        (
            "a JPEG of 12 bits",
            tight_jpeg_with(0, 0, 16, 8, &with(sof + 4, 12)),
        ),
        (
            "a CMYK JPEG",
            tight_jpeg_with(0, 0, 16, 8, &with(sof + 9, 4)),
        ),
        (
            "not a JPEG",
            tight_jpeg_with(0, 0, 16, 8, b"\x89PNG\r\n\x1a\n"),
        ),
        ("a length over what its pixels can take", huge),
        ("a JPEG cut short", {
            let mut m = tight_jpeg_with(0, 0, 16, 8, &good);
            m.truncate(m.len() - 10);
            m
        }),
    ];
    for (what, rect) in cases {
        let mut s = start(64, 48, None);
        s.opened(64, 48);
        s.send(Event::Jpeg(true));
        assert_eq!(s.server.message().0, 2, "{what}");
        s.server.write(&update(&[rect]));
        s.server.0.shutdown(std::net::Shutdown::Write).unwrap();
        let (display, other) = s.collect(300);
        assert!(display.is_empty(), "{what}: {display:?}");
        assert!(other.is_empty(), "{what}: {other:?}");
        match s.outcome() {
            // A rect cut short ends where the reader runs out, before it is a JPEG.
            Outcome::Protocol(detail) => assert!(
                detail.contains("JPEG") || what.ends_with("cut short"),
                "{what}: {detail}"
            ),
            other => panic!("{what}: {other:?}"),
        }
    }
}

/// The edge's `NewEpoch` is a refresh: its `Epoch` and surface, then
/// `EpochAnswer{started: true}` after them, and a full update request; once.
#[test]
fn vnc_new_epoch_is_a_refresh_answered_after_its_epoch() {
    let mut s = start(64, 48, None);
    s.opened(64, 48);
    s.server
        .write(&update(&[raw(0, 0, 64, 48), cursor_rect(1, 1, 2, 2)]));
    s.next_frame();
    assert_eq!(s.server.request(), (true, 64, 48));
    s.server.quiet(150);
    s.send(Event::NewEpoch);
    // The request in flight on an idle screen: a full update, drawn in the current epoch.
    assert_eq!(s.server.request(), (false, 64, 48));
    let (display, other) = s.collect(100);
    assert!(
        display.is_empty() && other.is_empty(),
        "{display:?} {other:?}"
    );
    s.server.write(&update(&[raw(0, 0, 64, 48)]));
    s.next_frame();
    let deadline = Instant::now() + WAIT;
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        match s.out.recv_timeout(WAIT).expect("the refresh in time") {
            FromAdapter::Display(batch) => {
                for d in batch {
                    seen.push(format!(
                        "{:?}",
                        decode_message(d.channel, &d.message).unwrap()
                    ));
                }
            }
            FromAdapter::EpochAnswer { started } => {
                seen.push(format!("answer {started}"));
                break;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(
        seen[0].contains("Epoch { epoch: 2, reason: Refresh }"),
        "{seen:?}"
    );
    assert!(seen[1].contains("CreateSurface"), "{seen:?}");
    assert_eq!(
        seen.last().map(String::as_str),
        Some("answer true"),
        "{seen:?}"
    );
    assert_eq!(s.server.request(), (false, 64, 48));
    // Answered once: the next refresh has no answer.
    s.server.write(&update(&[raw(0, 0, 64, 48)]));
    s.next_frame();
    assert_eq!(s.server.request(), (true, 64, 48));
    s.send(Event::Resume("v-ctl".into()));
    assert_eq!(s.server.request(), (false, 64, 48));
    s.server.write(&update(&[raw(0, 0, 64, 48)]));
    s.next_frame();
    let (_, other) = s.collect(300);
    assert!(
        !other
            .iter()
            .any(|m| matches!(m, FromAdapter::EpochAnswer { .. })),
        "{other:?}"
    );
}

#[test]
fn vnc_requests_one_update_at_a_time() {
    let mut s = start(64, 48, None);
    s.opened(64, 48);
    // Never a second request before the update.
    s.server.quiet(150);
    s.server
        .write(&update(&[raw(0, 0, 64, 48), cursor_rect(1, 1, 2, 2)]));
    s.next_frame();
    assert_eq!(s.server.request(), (true, 64, 48));
    s.server.quiet(150);

    // A congested viewer holds the next request; one that drains, detaches or goes, doesn't.
    s.send(Event::Backpressure {
        viewer: "v-2".into(),
        queued: 70_000,
    });
    s.send(Event::Backpressure {
        viewer: "v-3".into(),
        queued: 64 * 1024,
    });
    s.server.write(&update(&[raw(0, 0, 4, 4)]));
    s.next_frame();
    s.server.quiet(150);
    s.send(Event::Backpressure {
        viewer: "v-2".into(),
        queued: 10,
    });
    s.server.quiet(100);
    s.send(Event::Detach("v-3".into()));
    assert_eq!(s.server.request(), (true, 64, 48));

    // A refresh while the server holds a request on an idle screen: after REFRESH_NUDGE the
    // pacer asks for a full update, draws it in the current epoch, then sends the refresh's
    // Epoch, its surface and the last cursor, and a non-incremental request.
    s.server.quiet(150);
    // The request has been in flight longer than REFRESH_NUDGE, so it asks at once.
    s.send(Event::AddViewer("v-4".into()));
    s.send(Event::Resume("v-ctl".into()));
    assert_eq!(s.server.request(), (false, 64, 48));
    let (display, _) = s.collect(100);
    assert!(display.is_empty(), "no epoch yet: {display:?}");
    s.server.write(&update(&[raw(0, 0, 64, 48)]));
    let frame = s.next_frame();
    assert_eq!(
        frame.first(),
        Some(&Message::Display(DisplayMessage::FrameBegin { frame: 3 }))
    );
    let (display, _) = s.collect(100);
    assert_eq!(display.len(), 3, "{display:?}");
    assert_eq!(
        display[..2],
        [
            Message::Display(DisplayMessage::Epoch {
                epoch: 2,
                reason: EpochReason::Refresh
            }),
            Message::Display(DisplayMessage::CreateSurface {
                surface: 1,
                width: 64,
                height: 48
            }),
        ]
    );
    let Message::Cursor(CursorMessage::CursorShape(shape)) = &display[2] else {
        panic!("{display:?}");
    };
    assert_eq!((shape.width, shape.height), (2, 2));
    // One refresh for both: one non-incremental request.
    assert_eq!(s.server.request(), (false, 64, 48));
    s.server.quiet(150);
    s.server.write(&update(&[raw(0, 0, 64, 48)]));
    s.next_frame();
    assert_eq!(s.server.request(), (true, 64, 48));

    // A refresh with no request in flight goes at once.
    s.send(Event::Backpressure {
        viewer: "v-2".into(),
        queued: 70_000,
    });
    s.server.write(&update(&[raw(0, 0, 4, 4)]));
    s.next_frame();
    s.send(Event::Resume("v-4".into()));
    s.server.quiet(150);
    s.send(Event::Remove("v-2".into()));
    assert_eq!(s.server.request(), (false, 64, 48));
    let (display, _) = s.collect(100);
    assert!(matches!(
        display[0],
        Message::Display(DisplayMessage::Epoch {
            epoch: 3,
            reason: EpochReason::Refresh
        })
    ));
    assert_eq!(s.stop(), Outcome::Stopped);

    // The recorder: requests are held while it has 4 MiB or more pending.
    let dir = tempfile::tempdir().unwrap();
    let (_path, file, setup) = recording(dir.path(), RecordingMode::BestEffort);
    let (hooks, _edge, _stopped) = capture_hooks();
    let (r, _done) = Recorder::start(ID, file, setup, hooks).unwrap();
    let mut s = start(64, 48, Some(r.clone()));
    s.opened(64, 48);
    r.stall(true);
    for _ in 0..5 {
        r.push(0, salsa_rec::kind::EVENT, vec![b' '; 1024 * 1024]);
    }
    assert!(r.pending_bytes() >= RECORDER_HOLD);
    s.server.write(&update(&[raw(0, 0, 4, 4)]));
    s.next_frame();
    s.server.quiet(200);
    r.stall(false);
    until("the recorder drained", || r.pending_bytes() < RECORDER_HOLD);
    assert_eq!(s.server.request(), (true, 64, 48));
    s.stop();
}

fn link_full(viewer: &str, full: bool) -> Event {
    Event::LinkFull {
        viewer: viewer.into(),
        full,
    }
}

/// The `CaughtUp` the adapter sends within a second, after any display.
fn caught_up(s: &Running) -> (u32, u64) {
    let deadline = Instant::now() + WAIT;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if let FromAdapter::CaughtUp { seq, frame } = s.out.recv_timeout(left).expect("CaughtUp") {
            return (seq, frame);
        }
    }
}

/// The floor on an agent's vnc desktop: while it holds, the next incremental request waits 500 ms
/// after the last update. Lifted, it goes at once with one for a pixel, and `CaughtUp` names the
/// frame that answered; with a request already at the server there is nothing to ask, and the
/// answer comes at once, with nothing sent.
#[test]
fn vnc_requests_are_paced_by_the_floor() {
    let mut s = start_agent(64, 48);
    s.opened(64, 48);
    s.send(Event::Paced { on: true, seq: 0 });
    // Three updates of a screen that never rests: a request each half second.
    let mut last = Instant::now();
    for n in 0..3 {
        // The adapter has the update after this, so its request goes half a second after this
        // or later: nothing until 300 ms after it, however late this thread gets there.
        let before = Instant::now();
        s.server.write(&update(&[raw(0, 0, 64, 48)]));
        s.next_frame();
        let left = (before + Duration::from_millis(300)).saturating_duration_since(Instant::now());
        if !left.is_zero() {
            s.server.quiet(left.as_millis().max(1) as u64);
        }
        assert_eq!(s.server.request(), (true, 64, 48), "update {n}");
        assert!(
            before.elapsed() >= ipc::PACED_EVERY,
            "{:?}",
            before.elapsed()
        );
        last = Instant::now();
    }
    // Lifted just after the request went: its answer may be on its way, and a pixel has it come.
    assert!(last.elapsed() < Duration::from_millis(200));
    s.send(Event::Paced { on: false, seq: 1 });
    assert_eq!(s.server.request(), (false, 1, 1));
    let (_, others) = s.collect(50);
    assert!(
        !others
            .iter()
            .any(|m| matches!(m, FromAdapter::CaughtUp { .. })),
        "{others:?}"
    );
    s.server.write(&update(&[raw(0, 0, 4, 4)]));
    assert_eq!(caught_up(&s), (1, 4));
    assert_eq!(s.server.request(), (true, 64, 48));
    // A still screen: the server has had its request for longer than a call waits.
    s.send(Event::Paced { on: true, seq: 2 });
    s.server.quiet(320);
    s.send(Event::Paced { on: false, seq: 3 });
    assert_eq!(caught_up(&s), (3, 4), "nothing to ask");
    s.server.quiet(50);

    // Lifted while a request waits.
    s.send(Event::Paced { on: true, seq: 4 });
    s.server.write(&update(&[raw(0, 0, 4, 4)]));
    s.next_frame();
    s.server.quiet(50);
    s.send(Event::Paced { on: false, seq: 5 });
    assert_eq!(s.server.request(), (true, 64, 48));
    assert_eq!(s.server.request(), (false, 1, 1));
    // A cursor alone isn't the answer: it is asked for again.
    s.server.write(&update(&[cursor_rect(0, 0, 2, 2)]));
    assert_eq!(s.server.request(), (true, 64, 48));
    assert_eq!(s.server.request(), (false, 1, 1));
    s.server.write(&update(&[raw(0, 0, 4, 4)]));
    assert_eq!(caught_up(&s), (5, 6));
    // Full rate from there: each update's request at once, the plain one alone.
    assert_eq!(s.server.request(), (true, 64, 48));
    s.server.quiet(50);

    // The floor again before the answer came: that lift is answered no more.
    s.server.write(&update(&[raw(0, 0, 4, 4)]));
    s.next_frame();
    assert_eq!(s.server.request(), (true, 64, 48));
    s.send(Event::Paced { on: true, seq: 6 });
    s.server.write(&update(&[raw(0, 0, 4, 4)]));
    s.next_frame();
    s.send(Event::Paced { on: false, seq: 7 });
    assert_eq!(s.server.request(), (true, 64, 48));
    assert_eq!(s.server.request(), (false, 1, 1));
    s.send(Event::Paced { on: true, seq: 8 });
    // The update comes once the pacer has the floor again: one that its reader took before
    // that would be the lift's answer.
    let paced = &s.stats.pacing.paced;
    let deadline = Instant::now() + WAIT;
    while !paced.load(Ordering::Relaxed) {
        assert!(Instant::now() < deadline, "the floor holds again");
        std::thread::sleep(Duration::from_millis(1));
    }
    s.server.write(&update(&[raw(0, 0, 4, 4)]));
    let (_, others) = s.collect(200);
    assert!(
        !others
            .iter()
            .any(|m| matches!(m, FromAdapter::CaughtUp { .. })),
        "{others:?}"
    );
    // A viewer's refresh waits for no floor.
    s.send(Event::AddViewer("v-w".into()));
    loop {
        if s.server.request() == (false, 64, 48) {
            break;
        }
    }
    s.stop();
}

/// Whether the server still answers: asked for a pixel whatever request it has already, and answered
/// by its next update of any kind, however late; a server that sends nothing has no answer.
#[test]
fn a_vnc_server_that_answers_is_alive() {
    let mut s = start_agent(64, 48);
    s.opened(64, 48);
    s.server.write(&update(&[raw(0, 0, 64, 48)]));
    s.next_frame();
    // Calm: it has its request, and nothing to answer it with.
    assert_eq!(s.server.request(), (true, 64, 48));
    let alive = |s: &Running, ms: u64| {
        let (_, others) = s.collect(ms);
        let seqs = others.iter().filter_map(|m| match m {
            FromAdapter::Alive { seq } => Some(*seq),
            _ => None,
        });
        seqs.collect::<Vec<_>>()
    };
    s.send(Event::Alive(7));
    assert_eq!(s.server.request(), (false, 1, 1));
    assert_eq!(alive(&s, 300), [0u32; 0], "silent");
    s.server.write(&update(&[raw(0, 0, 1, 1)]));
    assert_eq!(alive(&s, 100), [7]);
    // Once for a question, and a cursor alone is an answer too.
    assert_eq!(s.server.request(), (true, 64, 48));
    s.server.write(&update(&[raw(0, 0, 4, 4)]));
    assert_eq!(alive(&s, 100), [0u32; 0]);
    assert_eq!(s.server.request(), (true, 64, 48));
    s.send(Event::Alive(8));
    assert_eq!(s.server.request(), (false, 1, 1));
    s.server.write(&update(&[cursor_rect(0, 0, 2, 2)]));
    assert_eq!(alive(&s, 100), [8]);
    s.stop();
}

/// A closer look: told the floor again while it holds, the adapter's next two requests go as fast as
/// they are answered, and the one after them waits again. A lift ends it.
#[test]
fn a_closer_look_sends_two_requests_with_no_wait() {
    let mut s = start_agent(64, 48);
    s.opened(64, 48);
    s.send(Event::Paced { on: true, seq: 0 });
    s.server.write(&update(&[raw(0, 0, 64, 48)]));
    s.next_frame();
    for seq in 1..3 {
        s.server.quiet(50);
        s.send(Event::Paced { on: true, seq });
        let asked = Instant::now();
        for _ in 0..ipc::LOOK_UPDATES {
            assert_eq!(s.server.request(), (true, 64, 48));
            s.server.write(&update(&[raw(0, 0, 4, 4)]));
            s.next_frame();
        }
        assert!(asked.elapsed() < ipc::PACED_EVERY, "{:?}", asked.elapsed());
        s.server.quiet(300);
        assert_eq!(s.server.request(), (true, 64, 48));
        s.server.write(&update(&[raw(0, 0, 4, 4)]));
        s.next_frame();
    }
    s.stop();
}

/// A pixel asked for during a closer look takes none of its two requests: a server answers all it was
/// asked at once, so the pixel's answer may be the look's first, with nothing of what moves in it.
#[test]
fn a_question_during_a_closer_look_takes_none_of_its_requests() {
    let mut s = start_agent(64, 48);
    s.opened(64, 48);
    s.send(Event::Paced { on: true, seq: 0 });
    s.server.write(&update(&[raw(0, 0, 64, 48)]));
    s.next_frame();
    s.server.quiet(50);
    s.send(Event::Paced { on: true, seq: 1 });
    let asked = Instant::now();
    assert_eq!(s.server.request(), (true, 64, 48));
    s.send(Event::Alive(7));
    assert_eq!(s.server.request(), (false, 1, 1));
    s.server.write(&update(&[raw(0, 0, 1, 1)]));
    let (_, others) = s.collect(50);
    assert!(
        others.contains(&FromAdapter::Alive { seq: 7 }),
        "{others:?}"
    );
    for _ in 0..ipc::LOOK_UPDATES {
        assert_eq!(s.server.request(), (true, 64, 48));
        s.server.write(&update(&[raw(0, 0, 4, 4)]));
        s.next_frame();
    }
    assert!(asked.elapsed() < ipc::PACED_EVERY, "{:?}", asked.elapsed());
    s.server.quiet(300);
    assert_eq!(s.server.request(), (true, 64, 48));
    s.stop();
}

/// VNC pacing: the requests wait for the person's link. While the edge says a viewer's link is
/// full (its bytes in flight at its bandwidth-delay product), no request goes, and the next goes
/// once it says the link has room, or the viewer detached or left. On a link that never fills,
/// every update's request goes at once: nothing is held back.
#[test]
fn vnc_requests_wait_for_a_full_link() {
    let mut s = start(64, 48, None);
    s.opened(64, 48);
    // A link with room: twenty updates, each one's request straight after it.
    s.server.write(&update(&[raw(0, 0, 64, 48)]));
    s.next_frame();
    for _ in 0..20 {
        assert_eq!(s.server.request(), (true, 64, 48));
        s.server.write(&update(&[raw(0, 0, 4, 4)]));
        s.next_frame();
    }
    assert_eq!(s.server.request(), (true, 64, 48));
    let pacing = &s.stats.pacing;
    assert_eq!(pacing.link_holds.load(Ordering::Relaxed), 0);
    assert_eq!(pacing.requests.load(Ordering::Relaxed), 22);

    // The link fills while a request is in flight: its update comes, and no request follows.
    s.send(link_full("v-ctl", true));
    s.server.write(&update(&[raw(0, 0, 4, 4)]));
    s.next_frame();
    s.server.quiet(150);
    // Told again, it is one hold.
    s.send(link_full("v-ctl", true));
    s.server.quiet(50);
    s.send(link_full("v-ctl", false));
    assert_eq!(s.server.request(), (true, 64, 48));
    assert_eq!(pacing.link_holds.load(Ordering::Relaxed), 1);

    // A refresh waits for the link too, and goes once it has room.
    s.server.write(&update(&[raw(0, 0, 4, 4)]));
    s.next_frame();
    assert_eq!(s.server.request(), (true, 64, 48));
    s.send(link_full("v-ctl", true));
    s.server.write(&update(&[raw(0, 0, 4, 4)]));
    s.next_frame();
    s.send(Event::AddViewer("v-2".into()));
    s.server.quiet(150);
    let (display, _) = s.collect(50);
    assert!(display.is_empty(), "no epoch while it is held: {display:?}");
    // The viewer whose link it was detaches: nothing of its holds the session.
    s.send(Event::Detach("v-ctl".into()));
    assert_eq!(s.server.request(), (false, 64, 48));
    let (display, _) = s.collect(100);
    assert!(matches!(
        display[0],
        Message::Display(DisplayMessage::Epoch {
            epoch: 2,
            reason: EpochReason::Refresh
        })
    ));
    // A viewer that left while its link was full, too.
    s.send(link_full("v-2", true));
    s.server.write(&update(&[raw(0, 0, 64, 48)]));
    s.next_frame();
    s.server.quiet(100);
    s.send(Event::Remove("v-2".into()));
    assert_eq!(s.server.request(), (true, 64, 48));
    assert_eq!(pacing.link_holds.load(Ordering::Relaxed), 3);
    assert_eq!(s.stop(), Outcome::Stopped);
}

/// A fake server that has ContinuousUpdates and Fence, as TigerVNC: after the session's
/// SetEncodings it sends a fence request and an EndOfContinuousUpdates. The session answers the
/// fence, and enables continuous updates where its first incremental request would have gone:
/// from there the server's updates come unasked, with no request between them.
fn start_continuous(width: u16, height: u16) -> Running {
    let mut s = start(width, height, None);
    s.opened(width, height);
    // TigerVNC's first fence: a request with a payload of one zero byte.
    s.server.send_fence(rfb::fence_flag::REQUEST, &[0]);
    s.server.write(&[150]);
    assert_eq!(s.server.fence(), (0, vec![0]));
    // The first request's update is still owed: continuous updates wait for it.
    s.server.quiet(100);
    s.server.write(&update(&[raw(0, 0, width, height)]));
    s.next_frame();
    assert_eq!(s.server.continuous(), (true, width, height));
    assert!(s.stats.pacing.continuous.load(Ordering::Relaxed));
    s
}

/// VNC pacing with a server that has ContinuousUpdates and Fence: the session uses them, and
/// what paces its requests paces them too. A full link, a refresh and a new size each end them
/// first, and nothing is asked until the server's EndOfContinuousUpdates: then the hold holds,
/// the refresh's `Epoch` and the full update's request go as with any server, and continuous
/// updates start again where the next incremental request would go. A fence request is
/// answered with its payload and BlockBefore alone.
#[test]
fn vnc_continuous_updates_with_a_server_that_has_them() {
    let mut s = start_continuous(64, 48);
    let pacing = s.stats.pacing.requests.load(Ordering::Relaxed);
    assert_eq!(pacing, 1, "the first request alone");
    // Updates come unasked: no request between them.
    for _ in 0..5 {
        s.server.write(&update(&[raw(0, 0, 4, 4)]));
        s.next_frame();
    }
    s.server.quiet(100);
    // TigerVNC's ping, around an update: BlockBefore and a request, answered once the update
    // before it is translated, with BlockBefore alone; SyncNext and BlockAfter aren't kept.
    let ping = rfb::fence_flag::REQUEST | rfb::fence_flag::BLOCK_BEFORE;
    s.server.write(&update(&[raw(0, 0, 4, 4)]));
    s.server.send_fence(ping | 2 | 4, &[1, 9, 9]);
    s.next_frame();
    assert_eq!(
        s.server.fence(),
        (rfb::fence_flag::BLOCK_BEFORE, vec![1, 9, 9])
    );
    // A fence that asks for nothing, and one with no payload, get no answer and one.
    s.server.send_fence(rfb::fence_flag::BLOCK_BEFORE, &[7]);
    s.server.send_fence(rfb::fence_flag::REQUEST, &[]);
    assert_eq!(s.server.fence(), (0, vec![]));
    assert_eq!(s.stats.pacing.fences.load(Ordering::Relaxed), 3);

    // The link fills: continuous updates end, and an update the server had sent before it saw
    // that is drawn as any. After its EndOfContinuousUpdates nothing is asked while the link
    // is full.
    s.send(link_full("v-ctl", true));
    assert_eq!(s.server.continuous(), (false, 64, 48));
    assert!(!s.stats.pacing.continuous.load(Ordering::Relaxed));
    s.server.write(&update(&[raw(0, 0, 4, 4)]));
    s.next_frame();
    s.server.write(&[150]);
    s.server.quiet(150);
    // Room again: they start again.
    s.send(link_full("v-ctl", false));
    assert_eq!(s.server.continuous(), (true, 64, 48));
    s.server.write(&update(&[raw(0, 0, 4, 4)]));
    s.next_frame();

    // A link that has room again before the server's EndOfContinuousUpdates: nothing more is
    // asked until it comes.
    s.send(link_full("v-ctl", true));
    assert_eq!(s.server.continuous(), (false, 64, 48));
    s.send(link_full("v-ctl", false));
    s.server.quiet(100);
    s.server.write(&[150]);
    assert_eq!(s.server.continuous(), (true, 64, 48));

    // A refresh: they end, then the refresh's Epoch and a non-incremental request, as with a
    // server without them; they start again after its full update.
    s.send(Event::AddViewer("v-2".into()));
    assert_eq!(s.server.continuous(), (false, 64, 48));
    let (display, _) = s.collect(100);
    assert!(
        display.is_empty(),
        "no epoch before the server's end: {display:?}"
    );
    s.server.write(&[150]);
    assert_eq!(s.server.request(), (false, 64, 48));
    let (display, _) = s.collect(100);
    assert!(
        matches!(
            display[0],
            Message::Display(DisplayMessage::Epoch {
                epoch: 2,
                reason: EpochReason::Refresh
            })
        ),
        "{display:?}"
    );
    s.server.quiet(100);
    s.server.write(&update(&[raw(0, 0, 64, 48)]));
    s.next_frame();
    assert_eq!(s.server.continuous(), (true, 64, 48));

    // A new size, in an update that came unasked: they end, the new size's full update is
    // asked for, and they start again for the new framebuffer.
    s.server.write(&update(&[header(
        0,
        0,
        80,
        60,
        rfb::encoding::DESKTOP_SIZE,
    )]));
    assert_eq!(s.server.continuous(), (false, 80, 60));
    s.server.write(&[150]);
    assert_eq!(s.server.request(), (false, 80, 60));
    s.server.write(&update(&[raw(0, 0, 80, 60)]));
    s.next_frame();
    assert_eq!(s.server.continuous(), (true, 80, 60));
    assert_eq!(s.stats.pacing.continuous_starts.load(Ordering::Relaxed), 5);
    assert_eq!(s.stats.pacing.requests.load(Ordering::Relaxed), 3);

    // The page's size goes to the server with no request in flight: its answer comes unasked.
    s.server
        .write(&update(&[extended_size(0, 0, 80, 60, &[(1, 0)])]));
    s.send(Event::Resize {
        width: 100,
        height: 70,
    });
    assert_eq!(s.server.set_desktop_size().0, 100);

    // A server that ends them unasked is paced by requests from then on.
    s.server.write(&[150]);
    assert_eq!(s.server.request(), (true, 80, 60));
    s.server.write(&update(&[raw(0, 0, 4, 4)]));
    s.next_frame();
    assert_eq!(s.server.request(), (true, 80, 60));
    assert!(!s.stats.pacing.continuous.load(Ordering::Relaxed));
    assert_eq!(s.stop(), Outcome::Stopped);
}

/// The two extensions are a person's session's: an agent's asks for neither
/// (`vnc_agent_mode_asks_for_lossless_encodings_only`), so a server's EndOfContinuousUpdates or
/// Fence there is a message it wasn't asked for. A person's refuses a Fence longer than the 64
/// bytes the extension allows, before it reads it.
#[test]
fn vnc_fences_and_continuous_updates_are_checked() {
    for message in [vec![150], vec![248, 0, 0, 0, 0, 0, 0, 0, 0]] {
        let mut s = start_agent(64, 48);
        s.opened(64, 48);
        s.server.write(&message);
        assert_eq!(
            s.outcome(),
            Outcome::Protocol(format!("an unknown message type {}", message[0]))
        );
    }
    let mut s = start(64, 48, None);
    s.opened(64, 48);
    s.server.write(&[248, 0, 0, 0, 0x80, 0, 0, 0, 65]);
    assert_eq!(s.outcome(), Outcome::Protocol("a Fence of 65 bytes".into()));
}

#[test]
fn vnc_input_reaches_the_target_and_is_released() {
    let mut s = start(1024, 768, None);
    s.opened(1024, 768);
    // A pointer clamped to the framebuffer, with its buttons.
    s.send(Event::Pointer(PointerInput {
        x: 2000,
        y: 5,
        buttons: 1,
        wheel: None,
        relative: None,
    }));
    assert_eq!(s.server.message(), (5, vec![1, 3, 0xFF, 0, 5]));
    // A wheel notch: its button pressed and released, at the position.
    s.send(Event::Pointer(PointerInput {
        x: 900,
        y: 700,
        buttons: 0,
        wheel: Some(WheelStep::Down),
        relative: None,
    }));
    assert_eq!(s.server.message(), (5, vec![16, 3, 0x84, 2, 0xBC]));
    assert_eq!(s.server.message(), (5, vec![0, 3, 0x84, 2, 0xBC]));
    for (wheel, bit) in [
        (WheelStep::Up, 8),
        (WheelStep::Left, 32),
        (WheelStep::Right, 64),
    ] {
        s.send(Event::Pointer(PointerInput {
            x: 1,
            y: 2,
            buttons: 4,
            wheel: Some(wheel),
            relative: None,
        }));
        assert_eq!(s.server.message(), (5, vec![4 | bit, 0, 1, 0, 2]));
        assert_eq!(s.server.message(), (5, vec![4, 0, 1, 0, 2]));
    }
    // Keys.
    s.send(Event::KeySym {
        keysym: 0x61,
        down: true,
        code: None,
    });
    assert_eq!(s.server.message(), (4, vec![1, 0, 0, 0, 0, 0, 0x61]));
    s.send(Event::KeySym {
        keysym: 0x61,
        down: false,
        code: None,
    });
    assert_eq!(s.server.message(), (4, vec![0, 0, 0, 0, 0, 0, 0x61]));

    // Held keys and buttons: another viewer's detach releases nothing; the controller's
    // releases the keys, newest first, then the buttons at the last position.
    for keysym in [0xFFE1, 0x1_0020AC] {
        s.send(Event::KeySym {
            keysym,
            down: true,
            code: None,
        });
        s.server.message();
    }
    s.send(Event::Pointer(PointerInput {
        x: 30,
        y: 40,
        buttons: 5,
        wheel: None,
        relative: None,
    }));
    s.server.message();
    s.send(Event::Detach("v-other".into()));
    s.server.quiet(150);
    s.send(Event::Detach("v-ctl".into()));
    assert_eq!(s.server.message(), (4, vec![0, 0, 0, 0x01, 0, 0x20, 0xAC]));
    assert_eq!(s.server.message(), (4, vec![0, 0, 0, 0, 0, 0xFF, 0xE1]));
    assert_eq!(s.server.message(), (5, vec![0, 0, 30, 0, 40]));
    // Forgotten: a second detach releases only the buttons at the last position, again.
    s.send(Event::Detach("v-ctl".into()));
    assert_eq!(s.server.message(), (5, vec![0, 0, 30, 0, 40]));
    s.server.quiet(100);
    s.stop();

    // A freeze (fail_closed, N = 1 s, the spool stalled) releases what is held, and input
    // that arrives while frozen is dropped.
    let dir = tempfile::tempdir().unwrap();
    let (_path, file, mut setup) = recording(dir.path(), RecordingMode::FailClosed);
    setup.freeze_after_s = 1;
    let (events_tx, events_rx) = mpsc::channel();
    let (out_tx, out) = mpsc::channel();
    let hooks = hooks(out_tx.clone(), events_tx.clone());
    let (r, _done) = Recorder::start(ID, file, setup, hooks).unwrap();
    let mut s = start_with(
        1024,
        768,
        Some(r.clone()),
        (events_tx, events_rx),
        out_tx,
        out,
    );
    r.stall(true);
    s.opened(1024, 768);
    s.send(Event::KeySym {
        keysym: 0xFFE3,
        down: true,
        code: None,
    });
    assert_eq!(s.server.message(), (4, vec![1, 0, 0, 0, 0, 0xFF, 0xE3]));
    until("input froze", || r.frozen());
    assert_eq!(s.server.message(), (4, vec![0, 0, 0, 0, 0, 0xFF, 0xE3]));
    s.send(Event::KeySym {
        keysym: 0x62,
        down: true,
        code: None,
    });
    s.send(Event::Pointer(PointerInput {
        x: 1,
        y: 1,
        buttons: 1,
        wheel: None,
        relative: None,
    }));
    s.server.quiet(200);
    r.stall(false);
    until("input resumed", || !r.frozen());
    s.send(Event::KeySym {
        keysym: 0x63,
        down: true,
        code: None,
    });
    assert_eq!(s.server.message(), (4, vec![1, 0, 0, 0, 0, 0, 0x63]));
    s.stop();
}

/// The next message the adapter sends the edge that isn't the display stream.
fn next_other(s: &Running) -> FromAdapter {
    let deadline = Instant::now() + WAIT;
    loop {
        match s
            .out
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("a message in time")
        {
            FromAdapter::Display(_) => {}
            other => return other,
        }
    }
}

/// The text of the next `FromAdapter::Clipboard`.
fn next_clipboard(s: &Running) -> String {
    match next_other(s) {
        FromAdapter::Clipboard { text } => text.as_str().to_owned(),
        other => panic!("expected Clipboard, got {other:?}"),
    }
}

/// The controller's text is a ClientCutText in Latin-1, `?` for what
/// Latin-1 lacks, in its place among the key events; a ServerCutText is decoded from Latin-1 and
/// goes to the edge; one too large for the wire is a `size` notice; a frozen recorder drops the
/// controller's text as it does keys.
#[test]
fn vnc_cut_text_crosses_both_ways_as_latin1() {
    let mut s = start(1024, 768, None);
    s.opened(1024, 768);
    // A key, the text, a key: the server reads them in that order.
    s.send(Event::KeySym {
        keysym: 0x61,
        down: true,
        code: None,
    });
    s.send(Event::Clipboard("café €5 日本 😀\n".into()));
    s.send(Event::KeySym {
        keysym: 0x61,
        down: false,
        code: None,
    });
    assert_eq!(s.server.message(), (4, vec![1, 0, 0, 0, 0, 0, 0x61]));
    let mut want = vec![0, 0, 0, 0, 0, 0, 13];
    want.extend_from_slice(b"caf\xE9 ?5 ?? ?\n");
    assert_eq!(s.server.message(), (6, want));
    assert_eq!(s.server.message(), (4, vec![0, 0, 0, 0, 0, 0, 0x61]));
    // The exact bytes of the whole message.
    assert_eq!(
        &**cut::client_cut_text(&cut::to_latin1("hé")),
        &[6, 0, 0, 0, 0, 0, 0, 2, b'h', 0xE9]
    );
    // An empty text, the edge's clear at a take-over's end, is a lone NUL: x11vnc ignores a cut
    // text of no bytes, and reads a NUL as its empty clipboard.
    s.send(Event::Clipboard("".into()));
    assert_eq!(s.server.message(), (6, vec![0, 0, 0, 0, 0, 0, 1, 0]));

    // From the server: Latin-1, every byte a character.
    s.server.cut_text(b"na\xEFve \xA9 \xFF\n");
    assert_eq!(next_clipboard(&s), "naïve © ÿ\n");
    // 1 MiB of ASCII is 1 MiB of UTF-8, and passes; 1 MiB of é is 2 MiB, and is refused with
    // one notice, for the controller alone.
    s.server.cut_text(&vec![b'a'; 1024 * 1024]);
    match next_other(&s) {
        FromAdapter::Clipboard { text } => assert_eq!(text.len(), 1024 * 1024),
        other => panic!("{other:?}"),
    }
    s.server.cut_text(&vec![0xE9; 1024 * 1024]);
    assert_eq!(
        next_other(&s),
        FromAdapter::Notice(ipc::Notice {
            kind: "clipboard_from_remote".into(),
            allowed: false,
            count: 1,
            detail: Some("size".into()),
            controller_only: true,
        })
    );
    // One byte over 1 MiB on the wire is skipped unread, and the session goes on: its notice
    // is within the second of the one before, so the next text is what shows it.
    s.server.cut_text(&vec![b'a'; 1024 * 1024 + 1]);
    s.server.cut_text(b"after");
    assert_eq!(next_clipboard(&s), "after");
    s.stop();

    // A freeze drops the controller's text.
    let dir = tempfile::tempdir().unwrap();
    let (_path, file, mut setup) = recording(dir.path(), RecordingMode::FailClosed);
    setup.freeze_after_s = 1;
    let (events_tx, events_rx) = mpsc::channel();
    let (out_tx, out) = mpsc::channel();
    let hooks = hooks(out_tx.clone(), events_tx.clone());
    let (r, _done) = Recorder::start(ID, file, setup, hooks).unwrap();
    let mut s = start_with(
        1024,
        768,
        Some(r.clone()),
        (events_tx, events_rx),
        out_tx,
        out,
    );
    r.stall(true);
    s.opened(1024, 768);
    until("input froze", || r.frozen());
    s.send(Event::Clipboard("dropped while frozen".into()));
    s.server.quiet(200);
    // The edge's clear of a holder's text goes even then: it sends the target nothing new.
    s.send(Event::Clipboard("".into()));
    assert_eq!(s.server.message(), (6, vec![0, 0, 0, 0, 0, 0, 1, 0]));
    r.stall(false);
    until("input resumed", || !r.frozen());
    s.send(Event::Clipboard("after".into()));
    assert_eq!(
        s.server.message(),
        (6, [&[0, 0, 0, 0, 0, 0, 5][..], b"after"].concat())
    );
    s.stop();
}

/// A server's Extended Clipboard message: a ServerCutText whose length is negative, its flags
/// and its data.
fn extended(flags: u32, data: &[u8]) -> Vec<u8> {
    let mut m = vec![3, 0, 0, 0];
    m.extend_from_slice(&(-(4 + data.len() as i32)).to_be_bytes());
    m.extend_from_slice(&flags.to_be_bytes());
    m.extend_from_slice(data);
    m
}

/// A `provide`'s zlib stream: `size`, then `text`, flushed and not ended, as TigerVNC's is.
fn deflated_as(size: u32, text: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&size.to_be_bytes()).unwrap();
    z.write_all(text).unwrap();
    z.flush().unwrap();
    z.get_ref().clone()
}

fn deflated(text: &[u8]) -> Vec<u8> {
    deflated_as(text.len() as u32, text)
}

/// A server's `provide` of `text`, which is as the wire has it: CR LF and a NUL.
fn provide(text: &[u8]) -> Vec<u8> {
    extended(cut::flag::PROVIDE | cut::flag::TEXT, &deflated(text))
}

/// What a client's `provide` holds: its stream inflated, less the size, which must be right.
fn provided(flags: u32, data: &[u8]) -> Vec<u8> {
    assert_eq!(flags, cut::flag::PROVIDE | cut::flag::TEXT);
    let mut out = Vec::with_capacity(4 * 1024 * 1024);
    flate2::Decompress::new(true)
        .decompress_vec(data, &mut out, flate2::FlushDecompress::Sync)
        .expect("the client's stream inflates");
    let size = u32::from_be_bytes([out[0], out[1], out[2], out[3]]) as usize;
    assert_eq!(size, out.len() - 4, "the size before the text");
    out.split_off(4)
}

/// The `size` notice of a text from the target, for the controller alone.
fn size_notice(count: u64) -> FromAdapter {
    FromAdapter::Notice(ipc::Notice {
        kind: "clipboard_from_remote".into(),
        allowed: false,
        count,
        detail: Some("size".into()),
        controller_only: true,
    })
}

/// A ServerCutText over 1 MiB on the wire is skipped unread, with a `size` notice, and the
/// session goes on. Until the Extended Clipboard's item it was a violation that ended the
/// session, which a server with a large selection could do to a person by accident.
#[test]
fn vnc_skips_a_cut_text_too_large_to_read() {
    for len in [1024 * 1024 + 1, 2 * 1024 * 1024] {
        let mut s = start(64, 48, None);
        s.opened(64, 48);
        s.server.cut_text(&vec![b'a'; len]);
        assert_eq!(next_other(&s), size_notice(1), "{len} bytes");
        // What follows it is read from the right place.
        s.server.cut_text(b"after");
        assert_eq!(next_clipboard(&s), "after");
        s.server.write(&update(&[raw(0, 0, 4, 4)]));
        s.next_frame();
        assert_eq!(s.stop(), Outcome::Stopped);
    }
}

/// The Extended Clipboard: the caps exchange, and UTF-8 text both ways. To the server it is a
/// `notify`, in its place among the keys, and a `provide` when the server asks; from it, a
/// `request` that answers its `notify`, and its `provide`'s text. A server that sends no caps
/// keeps plain cut text (`vnc_cut_text_crosses_both_ways_as_latin1`).
#[test]
fn vnc_extended_clipboard_crosses_utf8_both_ways() {
    use cut::flag::{CAPS, NOTIFY, PEEK, PROVIDE, REQUEST, TEXT};
    const TEXT_BOTH: &str = "héllo ✓ 世界";
    let mut s = start(1024, 768, None);
    s.opened(1024, 768);
    // Before the server's caps the text can only go plain: Latin-1.
    s.send(Event::Clipboard(TEXT_BOTH.into()));
    let mut want = vec![0, 0, 0, 0, 0, 0, 10];
    want.extend_from_slice(b"h\xE9llo ? ??");
    assert_eq!(s.server.message(), (6, want));
    // TigerVNC's caps: text, every action, nothing unasked. The client answers with its own, the
    // same, and offers again the text that went in Latin-1.
    let all = TEXT | REQUEST | PEEK | NOTIFY | PROVIDE;
    s.server.write(&extended(CAPS | all, &[0, 0, 0, 0]));
    assert_eq!(s.server.extended(), (CAPS | all, vec![0, 0, 0, 0]));
    assert_eq!(s.server.extended(), (NOTIFY | TEXT, vec![]));
    assert_eq!(
        cut::client_caps(),
        [
            6, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xF8, 0x1F, 0, 0, 1, 0, 0, 0, 0
        ],
        "the exact bytes"
    );
    assert_eq!(
        cut::notify(true),
        [6, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFC, 0x08, 0, 0, 1]
    );
    // The server asks when a program there pastes: the text, in UTF-8, with its NUL.
    s.server.write(&extended(REQUEST | TEXT, &[]));
    let (flags, data) = s.server.extended();
    assert_eq!(provided(flags, &data), "héllo ✓ 世界\0".as_bytes());
    // It may ask again, and get the same.
    s.server.write(&extended(REQUEST | TEXT, &[]));
    let (flags, data) = s.server.extended();
    assert_eq!(provided(flags, &data), "héllo ✓ 世界\0".as_bytes());

    // A key, a text, a key: the server reads the notify between the keys. A lone LF is a CR LF
    // in the provide, and a CR LF stays one.
    s.send(Event::KeySym {
        keysym: 0x61,
        down: true,
        code: None,
    });
    s.send(Event::Clipboard("one\ntwo\r\n✓\n".into()));
    s.send(Event::KeySym {
        keysym: 0x61,
        down: false,
        code: None,
    });
    assert_eq!(s.server.message(), (4, vec![1, 0, 0, 0, 0, 0, 0x61]));
    assert_eq!(s.server.extended(), (NOTIFY | TEXT, vec![]));
    assert_eq!(s.server.message(), (4, vec![0, 0, 0, 0, 0, 0, 0x61]));
    s.server.write(&extended(PEEK, &[]));
    assert_eq!(s.server.extended(), (NOTIFY | TEXT, vec![]));
    s.server.write(&extended(REQUEST | TEXT, &[]));
    let (flags, data) = s.server.extended();
    assert_eq!(provided(flags, &data), "one\r\ntwo\r\n✓\r\n\0".as_bytes());

    // From the server: its notify is answered with a request, and its provide's text goes to
    // the edge, CR LF as LF, up to the NUL.
    s.server.write(&extended(NOTIFY | TEXT, &[]));
    assert_eq!(s.server.extended(), (REQUEST | TEXT, vec![]));
    assert_eq!(
        cut::request(),
        [6, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFC, 0x02, 0, 0, 1]
    );
    s.server
        .write(&provide("from héllo ✓ 世界\r\nline 2\r\n\0".as_bytes()));
    assert_eq!(next_clipboard(&s), "from héllo ✓ 世界\nline 2\n");
    // A notify that the text is gone asks for nothing; nor does a request for a format that
    // isn't text, an action from the future, or a provide of another format: the next message
    // the client sends is the answer to the peek after them.
    s.server.write(&extended(NOTIFY, &[]));
    s.server.write(&extended(REQUEST | 2, &[]));
    s.server.write(&extended(1 << 29, &[1, 2, 3]));
    s.server
        .write(&extended(PROVIDE | 2, &deflated(b"{\\rtf1 no}\0")));
    s.server.write(&extended(PEEK, &[]));
    assert_eq!(s.server.extended(), (NOTIFY | TEXT, vec![]));
    // The filter is the plain cut text's: the echo of what the session sent is dropped, as the
    // edge has it (LF), and so are an empty text and a repeat within two seconds.
    s.server.write(&provide("one\r\ntwo\r\n✓\r\n\0".as_bytes()));
    s.server.write(&provide(b"\0"));
    s.server.write(&provide("sel ✓\0".as_bytes()));
    s.server.write(&provide("sel ✓\0".as_bytes()));
    // The echo the filter waits for is what the server's provide gives: up to the NUL that ends
    // it on the wire, CR LF as LF.
    assert_eq!(*cut::echo_of("a\r\nb\nc\0d"), b"a\nb\nc");
    // Two formats, the text first: the text alone is inflated. No NUL: the size ends it.
    let two = deflated_as(
        5,
        &[&b"first"[..], &7u32.to_be_bytes(), b"{\\rtf1}"].concat(),
    );
    s.server.write(&extended(PROVIDE | TEXT | 2, &two));
    assert_eq!(next_clipboard(&s), "sel ✓");
    assert_eq!(next_clipboard(&s), "first");
    // A text that isn't UTF-8 is dropped, and a plain cut text from this server is Latin-1 still.
    s.server.write(&provide(b"caf\xE9\0"));
    s.server.cut_text(b"caf\xE9");
    assert_eq!(next_clipboard(&s), "café");
    let (_, other) = s.collect(100);
    assert!(other.is_empty(), "{other:?}");
    assert_eq!(s.stop(), Outcome::Stopped);

    // A server that takes no notify gets the provide at once, if the text is within its caps;
    // a longer one, and any text for a server whose caps have no text, goes plain.
    let mut s = start(1024, 768, None);
    s.opened(1024, 768);
    s.server
        .write(&extended(CAPS | TEXT | PROVIDE, &9u32.to_be_bytes()));
    assert_eq!(s.server.extended().0, CAPS | all);
    s.send(Event::Clipboard("✓ four".into()));
    let (flags, data) = s.server.extended();
    assert_eq!(provided(flags, &data), "✓ four\0".as_bytes());
    s.send(Event::Clipboard("✓ nine b".into()));
    assert_eq!(
        s.server.message(),
        (6, [&[0, 0, 0, 0, 0, 0, 8][..], b"? nine b"].concat())
    );
    s.server
        .write(&extended(CAPS | REQUEST | NOTIFY | PROVIDE, &[]));
    assert_eq!(s.server.extended().0, CAPS | all);
    s.send(Event::Clipboard("é".into()));
    assert_eq!(s.server.message(), (6, vec![0, 0, 0, 0, 0, 0, 1, 0xE9]));
    // What the server asks waits for the pacer once each, however often it asked: the pacer is
    // woken by the first alone.
    let mut asked = cut::Asked::default();
    assert!(asked.add(cut::Action::Peek));
    assert!(!asked.add(cut::Action::Peek));
    assert!(!asked.add(cut::Action::Notify { text: true }));
    assert!(!asked.add(cut::Action::Notify { text: false }));
    assert!(!asked.add(cut::Action::Request));
    assert_eq!(
        asked,
        cut::Asked {
            caps: None,
            request: true,
            peek: true,
            notify: Some(false)
        }
    );
    // No text is held before the first: a request has no answer, and a peek's is "none".
    let mut s = start(1024, 768, None);
    s.opened(1024, 768);
    s.server.write(&extended(CAPS | all, &[0, 0, 0, 0]));
    assert_eq!(s.server.extended().0, CAPS | all);
    s.server.write(&extended(REQUEST | TEXT, &[]));
    s.server.write(&extended(PEEK, &[]));
    assert_eq!(s.server.extended(), (NOTIFY, vec![]));
    s.stop();
}

/// The Extended Clipboard with a policy that keeps the target's text there (`to-remote`, `off`):
/// the server's `notify` gets no `request`, and the edge a `policy` notice in the text's place, at
/// most one a second; a `provide` that comes unasked is skipped uninflated, as another refusal.
/// The controller's text still goes to the server (the edge sends none when `to_remote` is off).
#[test]
fn vnc_extended_clipboard_asks_for_no_text_the_policy_keeps() {
    use cut::flag::{CAPS, NOTIFY, PEEK, PROVIDE, REQUEST, TEXT};
    let policy_notice = |count| {
        FromAdapter::Notice(ipc::Notice {
            kind: "clipboard_from_remote".into(),
            allowed: false,
            count,
            detail: Some("policy".into()),
            controller_only: true,
        })
    };
    let mut s = start_keeping_text(1024, 768);
    s.opened(1024, 768);
    let all = TEXT | REQUEST | PEEK | NOTIFY | PROVIDE;
    s.server.write(&extended(CAPS | all, &[0, 0, 0, 0]));
    assert_eq!(s.server.extended(), (CAPS | all, vec![0, 0, 0, 0]));
    // A copy on the desktop: no request, and the edge hears that a text was offered and refused.
    // The client's next message is the answer to the peek that follows: nothing came before it.
    s.server.write(&extended(NOTIFY | TEXT, &[]));
    assert_eq!(next_other(&s), policy_notice(1));
    s.server.write(&extended(PEEK, &[]));
    assert_eq!(s.server.extended(), (NOTIFY, vec![]));
    // More copies within the second, and an unasked provide (a stream that isn't even zlib: it
    // is never inflated), are counted into the next notice, and asked for no more than the first.
    s.server.write(&extended(NOTIFY | TEXT, &[]));
    s.server.write(&extended(NOTIFY, &[]));
    s.server
        .write(&extended(PROVIDE | TEXT, &[0xAA; 64 * 1024]));
    s.server.write(&extended(PEEK, &[]));
    assert_eq!(s.server.extended(), (NOTIFY, vec![]));
    // The controller's text still goes: a notify, and a provide when a program there pastes.
    s.send(Event::Clipboard("to ✓".into()));
    assert_eq!(s.server.extended(), (NOTIFY | TEXT, vec![]));
    s.server.write(&extended(REQUEST | TEXT, &[]));
    let (flags, data) = s.server.extended();
    assert_eq!(provided(flags, &data), "to ✓\0".as_bytes());
    // The reader read past the provide it skipped: the session is whole, and the next copy, a
    // second on, is the next notice, standing for the three refusals since the last.
    s.server.write(&update(&[raw(0, 0, 4, 4)]));
    s.next_frame();
    assert!(s.server.request().0, "the next incremental request");
    std::thread::sleep(crate::clipnote::NOTICE_INTERVAL);
    s.server.write(&extended(NOTIFY | TEXT, &[]));
    assert_eq!(next_other(&s), policy_notice(3));
    s.server.write(&extended(PEEK, &[]));
    assert_eq!(s.server.extended(), (NOTIFY | TEXT, vec![]));
    let (_, other) = s.collect(100);
    assert!(other.is_empty(), "{other:?}");
    assert_eq!(s.stop(), Outcome::Stopped);
}

/// The Extended Clipboard's bounds: a provide is bounded before it is inflated, by its length
/// on the wire and by the size its stream begins with, and a text over 1 MiB for the edge is
/// dropped. Each is a `size` notice, and the session goes on.
#[test]
fn vnc_extended_clipboard_is_bounded() {
    use cut::flag::{PROVIDE, TEXT};
    const MIB: usize = 1024 * 1024;
    assert_eq!(cut::MAX_PROVIDE_TEXT as usize, 2 * MIB + 1);
    // What the adapter sends the edge for each: a notice, or a text of that many bytes.
    let cases: Vec<(&str, Vec<u8>, Option<usize>)> = vec![
        (
            "a size one byte over the bound: nothing of it is inflated",
            extended(PROVIDE | TEXT, &deflated_as(cut::MAX_PROVIDE_TEXT + 1, b"")),
            None,
        ),
        (
            "16 MiB of zeros in 16 KiB",
            provide(&vec![0u8; 16 * MIB]),
            None,
        ),
        (
            // Not a zlib stream at all: inflating its first byte would be a violation.
            "a stream one byte over the wire's bound: it is skipped, not inflated",
            extended(
                PROVIDE | TEXT,
                &vec![0xAA; cut::MAX_PROVIDE_WIRE as usize + 1],
            ),
            None,
        ),
        (
            "1 MiB and a byte of text",
            provide(&[vec![b'a'; MIB + 1], vec![0]].concat()),
            None,
        ),
        (
            "1 MiB of text",
            provide(&[vec![b'a'; MIB], vec![0]].concat()),
            Some(MIB),
        ),
        (
            "1 MiB of line ends, which are 2 MiB on the wire",
            provide(&[b"\r\n".repeat(MIB), vec![0]].concat()),
            Some(MIB),
        ),
    ];
    for (what, bytes, want) in cases {
        let mut s = start(64, 48, None);
        s.opened(64, 48);
        s.server.write(&bytes);
        match (next_other(&s), want) {
            (notice, None) => assert_eq!(notice, size_notice(1), "{what}"),
            (FromAdapter::Clipboard { text }, Some(len)) => assert_eq!(text.len(), len, "{what}"),
            (other, _) => panic!("{what}: {other:?}"),
        }
        // The session goes on, and reads what follows from the right place.
        s.server.write(&provide("after ✓\0".as_bytes()));
        assert_eq!(next_clipboard(&s), "after ✓", "{what}");
        assert_eq!(s.stop(), Outcome::Stopped, "{what}");
    }
    // The client's own provide of 1 MiB, the most the edge sends: one message, whose stream
    // inflates to the text.
    let text = "é\n".repeat(MIB / 3);
    let m = cut::provide(&text);
    assert_eq!(&m[..4], &[6, 0, 0, 0]);
    assert_eq!(
        i32::from_be_bytes([m[4], m[5], m[6], m[7]]),
        -(m.len() as i32 - 8)
    );
    let flags = u32::from_be_bytes([m[8], m[9], m[10], m[11]]);
    assert_eq!(provided(flags, &m[12..]).len(), cut::wire_len(&text));
    assert_eq!(cut::wire_len(&text), text.len() + MIB / 3 + 1);
    // Text that compresses badly crosses whole too.
    let noise: String = (0..200_000u32)
        .map(|i| char::from_u32(0x4E00 + (i.wrapping_mul(2_654_435_761) >> 19)).unwrap())
        .collect();
    let m = cut::provide(&noise);
    let flags = u32::from_be_bytes([m[8], m[9], m[10], m[11]]);
    assert_eq!(provided(flags, &m[12..]), [noise.as_bytes(), &[0]].concat());
}

/// A ServerCutText is dropped when it is empty, when it equals the last
/// text this session sent, or when it equals the one before it and came within 2 s of it; the
/// same text 2 s later passes.
#[test]
fn vnc_drops_echoed_and_repeated_cut_text() {
    // The rules, with the clock in hand.
    let t0 = Instant::now();
    let at = |ms: u64| t0 + Duration::from_millis(ms);
    let mut f = cut::Filter::default();
    assert!(!f.passes(b"", at(0)), "empty");
    assert!(f.passes(b"word", at(0)));
    assert!(!f.passes(b"word", at(700)), "x11vnc's second copy");
    // The window runs from the text before it, dropped or not.
    assert!(
        !f.passes(b"word", at(2699)),
        "within 2 s of the one before it"
    );
    assert!(f.passes(b"word", at(4699)), "2 s later it passes");
    assert!(f.passes(b"other", at(4700)), "another text passes at once");
    assert!(f.passes(b"word", at(4701)), "and so does the one before it");
    // The echo of what the session sent, whenever it comes, in the bytes that were sent.
    f.sent(cut::to_latin1("pasted é €"));
    assert!(!f.passes(b"pasted \xE9 ?", at(3000)));
    assert!(
        !f.passes(b"pasted \xE9 ?", at(60_000)),
        "x11vnc's is 15 s late"
    );
    assert!(f.passes(b"pasted", at(60_001)));
    // A newer text sent replaces the one remembered.
    f.sent(cut::to_latin1("newer"));
    assert!(!f.passes(b"newer", at(70_000)));
    assert!(f.passes(b"pasted \xE9 ?", at(70_001)));

    // Through a session: the reader and the pacer share the rules.
    let mut s = start(1024, 768, None);
    s.opened(1024, 768);
    s.server.cut_text(b"");
    s.server.cut_text(b"sel1");
    s.server.cut_text(b"sel1");
    assert_eq!(next_clipboard(&s), "sel1");
    s.send(Event::Clipboard("from the browser".into()));
    assert_eq!(s.server.message().0, 6);
    s.server.cut_text(b"from the browser");
    s.server.cut_text(b"sel2");
    assert_eq!(
        next_clipboard(&s),
        "sel2",
        "the empty, the repeat and the echo were dropped"
    );
    let (_, other) = s.collect(100);
    assert!(other.is_empty(), "{other:?}");
    s.stop();
}

#[test]
fn vnc_recording_records_the_display_stream() {
    let dir = tempfile::tempdir().unwrap();
    let (path, file, mut setup) = recording(dir.path(), RecordingMode::FailClosed);
    setup.freeze_after_s = 1;
    let (events_tx, events_rx) = mpsc::channel();
    let (out_tx, out) = mpsc::channel();
    let hooks = hooks(out_tx.clone(), events_tx.clone());
    let (r, done) = Recorder::start(ID, file, setup, hooks).unwrap();
    let mut s = start_with(64, 48, Some(r.clone()), (events_tx, events_rx), out_tx, out);
    assert!(matches!(
        s.out.recv_timeout(WAIT).unwrap(),
        FromAdapter::Opened
    ));
    let mut sent = Vec::new();
    let mut take = |s: &Running, ms| {
        let deadline = Instant::now() + Duration::from_millis(ms);
        while let Ok(m) = s
            .out
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            if let FromAdapter::Display(batch) = m {
                sent.extend(batch);
            }
        }
    };
    take(&s, 50);
    assert_eq!(s.server.request(), (false, 64, 48));
    s.server.write(&update(&[
        cursor_rect(0, 0, 3, 3),
        raw(0, 0, 64, 48),
        copy(0, 0, 4, 4, 8, 8),
    ]));
    assert_eq!(s.server.request(), (true, 64, 48));
    // Keys are written to the target, and never recorded.
    s.send(Event::KeySym {
        keysym: 0x61,
        down: true,
        code: None,
    });
    s.server.message();
    // A freeze and a resume.
    r.stall(true);
    until("input froze", || r.frozen());
    r.stall(false);
    until("input resumed", || !r.frozen());
    take(&s, 100);
    assert_eq!(s.stop(), Outcome::Stopped);
    r.end(Instant::now(), &End::Closed);
    drop(r);
    done.recv_timeout(WAIT).unwrap();

    let data = std::fs::read(&path).unwrap();
    let mut records = Vec::new();
    let v = salsa_rec::verify(
        &data,
        ID,
        |_| Ok(DataKey::from_bytes(&KEY).unwrap()),
        |rec| records.push((rec.kind, rec.payload.to_vec())),
    )
    .unwrap();
    assert!(v.complete);
    let events: Vec<String> = records
        .iter()
        .filter(|(k, _)| *k == salsa_rec::kind::EVENT)
        .map(|(_, p)| {
            serde_json::from_slice::<serde_json::Value>(p).unwrap()["event"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(events, ["opened", "input_frozen", "input_resumed", "end"]);
    // `opened` first, `end` last.
    assert_eq!(records[0].0, salsa_rec::kind::EVENT);
    assert_eq!(records.last().unwrap().0, salsa_rec::kind::EVENT);
    // Kinds 32 and 33, exactly the messages sent, in order; no input record.
    let display: Vec<(u8, Vec<u8>)> = records
        .iter()
        .filter(|(k, _)| *k == salsa_rec::kind::DISPLAY || *k == salsa_rec::kind::CURSOR)
        .cloned()
        .collect();
    let want: Vec<(u8, Vec<u8>)> = sent
        .iter()
        .map(|d| {
            let k = if d.channel == CURSOR {
                salsa_rec::kind::CURSOR
            } else {
                salsa_rec::kind::DISPLAY
            };
            (k, d.message.clone())
        })
        .collect();
    assert_eq!(display, want);
    assert!(want.iter().any(|(k, _)| *k == salsa_rec::kind::CURSOR));
    assert!(records.iter().all(|(k, _)| *k != salsa_rec::kind::INPUT));
    let first_display = records
        .iter()
        .position(|(k, _)| *k == salsa_rec::kind::DISPLAY)
        .unwrap();
    assert!(first_display > 0);
}

/// An agent's session asks for exactly ZRLE, CopyRect, Raw, Cursor and
/// DesktopSize, every one lossless, and the Extended Clipboard and ServerIdentity, which draw
/// nothing.
#[test]
fn vnc_agent_mode_asks_for_lossless_encodings_only() {
    let (result, sent) = shake_as(Script::default(), None, true);
    assert!(result.is_ok(), "{result:?}");
    let want = hex(
        "0200000700000010 00000001 00000000 ffffff11 ffffff21 c0a1e5ce fffe0003"
            .replace(' ', "")
            .as_str(),
    );
    assert_eq!(sent.tail[20..], want);
    // The message's encodings, one by one.
    let encodings: Vec<i32> = sent.tail[24..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|e| i32::from_be_bytes(*e))
        .collect();
    assert_eq!(u16::from_be_bytes([sent.tail[22], sent.tail[23]]), 7);
    assert_eq!(
        encodings,
        [
            rfb::encoding::ZRLE,
            rfb::encoding::COPY_RECT,
            rfb::encoding::RAW,
            rfb::encoding::CURSOR,
            rfb::encoding::DESKTOP_SIZE,
            rfb::encoding::EXTENDED_CLIPBOARD,
            rfb::encoding::SERVER_IDENTITY
        ]
    );
    assert_eq!(rfb::encoding::EXTENDED_CLIPBOARD, -1_063_131_698);
    assert_eq!(rfb::set_encodings(true), want);
    // A person's session asks for Tight first (lossless: no JPEG quality level), then the same and
    // ExtendedDesktopSize, before DesktopSize: the page sizes a person's desktop, never
    // an agent's. Then the keyboard extensions, which an agent's keysyms don't use, and Fence
    // and ContinuousUpdates, which pace a person's session to a link an agent's doesn't have.
    let (_, person) = shake_as(Script::default(), None, false);
    let person_want = hex(
        "0200000e00000007 00000010 00000001 00000000 ffffff11 fffffecc ffffff21 c0a1e5ce fffffefe fffffefb \
         fffffec8 fffffec7 ffffff20 fffe0003"
            .replace(' ', "")
            .as_str(),
    );
    assert_eq!(person.tail[20..], person_want);
    assert_eq!(rfb::set_encodings(false), person_want);
    assert_eq!(rfb::encoding::EXTENDED_DESKTOP_SIZE, -308);
    assert_eq!(
        (rfb::encoding::FENCE, rfb::encoding::CONTINUOUS_UPDATES),
        (-312, -313)
    );
}

/// In agent mode the edge's call records (kinds 16–19) go into the
/// recording by the exec adapter's rules, and anything else is refused; without it they are
/// ignored. RDP's reader routes them through the same function.
#[test]
fn desktop_agent_sessions_record_calls() {
    use salsa_rec::kind as k;
    let dir = tempfile::tempdir().unwrap();
    let (path, file, setup) = recording(dir.path(), RecordingMode::BestEffort);
    let (hooks, _seen, _stopped) = capture_hooks();
    let (r, done) = Recorder::start(ID, file, setup, hooks).unwrap();
    for (kind, payload) in calls() {
        assert!(record(true, Some(&r), kind, payload));
    }
    // Refused by the exec adapter's rules: another kind, and one over MAX_RECORD.
    record(true, Some(&r), k::JOB_OUTPUT, calls()[0].1.clone());
    record(true, Some(&r), k::DISPLAY, b"not a call".to_vec());
    record(
        true,
        Some(&r),
        k::CALL,
        vec![b'x'; salsa_rec::MAX_RECORD as usize + 1],
    );
    // A person's session ignores it; it takes only an admin's unlisted watch's mark (invisible
    // monitoring), of at most 1 KiB, and an Ask's guide's marks.
    assert!(!record(false, Some(&r), k::CALL, calls()[0].1.clone()));
    let watched = br#"{"event":"watched","by":"u-1","unlisted":true}"#.to_vec();
    assert!(record(false, Some(&r), k::EVENT, watched.clone()));
    let guided = br#"{"event":"mark","by":"ru-1/for:u-1","id":1,"type":"circle"}"#.to_vec();
    assert!(record(false, Some(&r), k::EVENT, guided.clone()));
    let ended = br#"{"event":"mark_ended","ids":[1],"why":"expired"}"#.to_vec();
    assert!(record(false, Some(&r), k::EVENT, ended.clone()));
    assert!(!record(
        false,
        Some(&r),
        k::EVENT,
        br#"{"event":"evidence"}"#.to_vec()
    ));
    assert!(!record(
        false,
        Some(&r),
        k::EVENT,
        br#"{"event":"lease"}"#.to_vec()
    ));
    let mut long = br#"{"event":"watched","by":""#.to_vec();
    long.extend([b'x'; 1024]);
    long.extend(br#""}"#);
    assert!(!record(false, Some(&r), k::EVENT, long));
    // Either takes the audit track's records, of its shapes only.
    let audit = [vec![1, 0, 64, 0, 32], vec![2, 1, 0, 0, 1, 0x65], vec![4]];
    assert!(record(true, Some(&r), k::AUDIT, audit[0].clone()));
    assert!(record(false, Some(&r), k::AUDIT, audit[1].clone()));
    assert!(record(false, Some(&r), k::AUDIT, audit[2].clone()));
    assert!(!record(false, Some(&r), k::AUDIT, vec![2, 1]));
    assert!(!record(true, Some(&r), k::AUDIT, vec![3]));
    let mut over = vec![2, 1];
    over.resize(salsa_rec::MAX_RECORD as usize + 1, 0);
    assert!(!record(true, Some(&r), k::AUDIT, over));
    // And the display checkpoints' parts, of their layout only.
    let shot = salsa_rec::checkpoint::Part {
        form: salsa_rec::checkpoint::KEY,
        run: 1,
        seq: 0,
        part: 0,
        last: true,
        width: 64,
        height: 64,
        blobs: vec![b"zstd"],
        tiles: vec![(0, 0)],
    }
    .encode();
    assert!(record(false, Some(&r), k::CHECKPOINT, shot.clone()));
    assert!(!record(true, Some(&r), k::CHECKPOINT, vec![1, 2, 3]));
    // No recording: nothing to do.
    assert!(record(true, None, k::CALL, b"unrecorded".to_vec()));
    r.end(Instant::now(), &End::Closed);
    drop(r);
    done.recv_timeout(WAIT).unwrap();

    let data = std::fs::read(&path).unwrap();
    let mut records = Vec::new();
    salsa_rec::verify(
        &data,
        ID,
        |_| Ok(DataKey::from_bytes(&KEY).unwrap()),
        |rec| records.push((rec.kind, rec.payload.to_vec())),
    )
    .unwrap();
    let marks: Vec<&Vec<u8>> = records
        .iter()
        .filter(|(kind, p)| *kind == k::EVENT && p.starts_with(br#"{"event":"watched""#))
        .map(|(_, p)| p)
        .collect();
    assert_eq!(marks, [&watched]);
    let guide: Vec<&Vec<u8>> = records
        .iter()
        .filter(|(kind, p)| *kind == k::EVENT && p.starts_with(br#"{"event":"mark"#))
        .map(|(_, p)| p)
        .collect();
    assert_eq!(guide, [&guided, &ended]);
    let audits: Vec<Vec<u8>> = records
        .iter()
        .filter(|(kind, _)| *kind == k::AUDIT)
        .map(|(_, p)| p.clone())
        .collect();
    assert_eq!(audits, audit);
    let shots: Vec<&Vec<u8>> = records
        .iter()
        .filter(|(kind, _)| *kind == k::CHECKPOINT)
        .map(|(_, p)| p)
        .collect();
    assert_eq!(shots, [&shot]);
    let calls: Vec<(u8, Vec<u8>)> = records
        .into_iter()
        .filter(|(kind, _)| *kind != k::EVENT && *kind != k::AUDIT && *kind != k::CHECKPOINT)
        .collect();
    assert_eq!(calls, self::calls());
}

/// kind 7 from the edge is recorded only as a lease mark (a JSON object
/// whose `event` is `lease`, at most 1,024 bytes), by the exec adapter's rules that both desktop
/// adapters share; kinds 16–19 as before; kind 20 is refused.
#[test]
fn recorders_take_lease_marks_and_no_other_events() {
    use salsa_rec::kind as k;
    let dir = tempfile::tempdir().unwrap();
    let (path, file, setup) = recording(dir.path(), RecordingMode::BestEffort);
    let (hooks, _seen, _stopped) = capture_hooks();
    let (r, done) = Recorder::start(ID, file, setup, hooks).unwrap();
    let mark = |op: &str, pad: usize| {
        serde_json::to_vec(&serde_json::json!({
            "event": "lease", "op": op, "state": "paused", "epoch": 1, "by": "dev", "job": null,
            "pad": "x".repeat(pad),
        }))
        .unwrap()
    };
    let small = mark("pause", 0);
    let fits = {
        let base = mark("hand_back", 0).len();
        mark("hand_back", crate::exec::MAX_LEASE_MARK - base)
    };
    assert_eq!(fits.len(), crate::exec::MAX_LEASE_MARK);
    let over = mark(
        "take_over",
        crate::exec::MAX_LEASE_MARK + 1 - mark("take_over", 0).len(),
    );
    assert_eq!(over.len(), crate::exec::MAX_LEASE_MARK + 1);
    // The desktop adapters' path and the exec adapter's own.
    assert!(record(true, Some(&r), k::EVENT, small.clone()));
    crate::exec::take_record(Some(&r), k::EVENT, fits.clone());
    // Refused: one over 1,024 bytes, another event, an event that isn't an object, not JSON.
    record(true, Some(&r), k::EVENT, over);
    record(true, Some(&r), k::EVENT, br#"{"event":"started"}"#.to_vec());
    crate::exec::take_record(Some(&r), k::EVENT, br#"["lease"]"#.to_vec());
    crate::exec::take_record(Some(&r), k::EVENT, b"lease".to_vec());
    // Kinds 16-19 as before; kind 20 refused.
    for (kind, payload) in calls() {
        crate::exec::take_record(Some(&r), kind, payload);
    }
    crate::exec::take_record(Some(&r), 20, b"{}".to_vec());
    r.end(Instant::now(), &End::Closed);
    drop(r);
    done.recv_timeout(WAIT).unwrap();

    let data = std::fs::read(&path).unwrap();
    let mut records = Vec::new();
    salsa_rec::verify(
        &data,
        ID,
        |_| Ok(DataKey::from_bytes(&KEY).unwrap()),
        |rec| records.push((rec.kind, rec.payload.to_vec())),
    )
    .unwrap();
    let marks: Vec<Vec<u8>> = records
        .iter()
        .filter(|(kind, p)| {
            *kind == k::EVENT
                && serde_json::from_slice::<serde_json::Value>(p)
                    .is_ok_and(|v| v["event"] == "lease")
        })
        .map(|(_, p)| p.clone())
        .collect();
    assert_eq!(marks, vec![small, fits]);
    // The recorder's own events (its end) are its own; the edge's other event wasn't taken.
    let events: Vec<String> = records
        .iter()
        .filter(|(kind, _)| *kind == k::EVENT)
        .filter_map(|(_, p)| {
            serde_json::from_slice::<serde_json::Value>(p).ok()?["event"]
                .as_str()
                .map(str::to_owned)
        })
        .collect();
    assert!(!events.iter().any(|e| e == "started"), "{events:?}");
    let others: Vec<(u8, Vec<u8>)> = records
        .into_iter()
        .filter(|(kind, _)| *kind != k::EVENT)
        .collect();
    assert_eq!(others, calls());
}

/// From the edge, `evidence` and `approval` events (and `secret_typed`, and
/// `secret_field_gone`, where its blank ended, and `mark` and `mark_ended`) of at most 16,384
/// bytes, `secret_blanks` of at most 65,536, and `image` pieces of 41 to 65,576 bytes are
/// recorded, by both desktop adapters' path and the exec adapter's; larger ones, shorter images
/// and other events are refused.
#[test]
fn recorders_take_evidence_approvals_and_images() {
    use salsa_rec::kind as k;
    let dir = tempfile::tempdir().unwrap();
    let (path, file, setup) = recording(dir.path(), RecordingMode::BestEffort);
    let (hooks, _seen, _stopped) = capture_hooks();
    let (r, done) = Recorder::start(ID, file, setup, hooks).unwrap();
    let event = |name: &str, len: usize| {
        let base = serde_json::to_vec(&serde_json::json!({"event": name, "pad": ""}))
            .unwrap()
            .len();
        let v =
            serde_json::to_vec(&serde_json::json!({"event": name, "pad": "x".repeat(len - base)}))
                .unwrap();
        assert_eq!(v.len(), len);
        v
    };
    let max = crate::exec::MAX_EVIDENCE_EVENT;
    let evidence = event("evidence", 200);
    let approval_fits = event("approval", max);
    let typed = event("secret_typed", 160);
    let gone = event("secret_field_gone", 120);
    let mark = event("mark", 1500);
    let mark_ended = event("mark_ended", 60);
    let blanks_max = salsa_rec::blanks::MAX_BLANKS_EVENT;
    let screen = event("secret_blanks", blanks_max);
    let image = |len: usize| {
        let mut p = vec![7u8; 32];
        p.extend_from_slice(&0u64.to_be_bytes());
        p.extend(std::iter::repeat_n(9u8, len - 40));
        p
    };
    let (image_min, image_max) = (image(41), image(65_576));
    // Taken: both desktop adapters' path and the exec adapter's own.
    assert!(record(true, Some(&r), k::EVENT, evidence.clone()));
    crate::exec::take_record(Some(&r), k::EVENT, approval_fits.clone());
    crate::exec::take_record(Some(&r), k::EVENT, typed.clone());
    assert!(record(true, Some(&r), k::EVENT, gone.clone()));
    assert!(record(true, Some(&r), k::EVENT, mark.clone()));
    crate::exec::take_record(Some(&r), k::EVENT, mark_ended.clone());
    assert!(record(true, Some(&r), k::EVENT, screen.clone()));
    crate::exec::take_record(Some(&r), k::IMAGE, image_min.clone());
    assert!(record(true, Some(&r), k::IMAGE, image_max.clone()));
    // Refused: events over 16,384 bytes, a lease mark over 1,024, another event, an image
    // without a piece or over 65,536 bytes of one.
    crate::exec::take_record(Some(&r), k::EVENT, event("evidence", max + 1));
    crate::exec::take_record(Some(&r), k::EVENT, event("approval", max + 1));
    crate::exec::take_record(Some(&r), k::EVENT, event("secret_typed", max + 1));
    crate::exec::take_record(Some(&r), k::EVENT, event("secret_field_gone", max + 1));
    crate::exec::take_record(Some(&r), k::EVENT, event("mark", max + 1));
    crate::exec::take_record(Some(&r), k::EVENT, event("secret_blanks", blanks_max + 1));
    crate::exec::take_record(Some(&r), k::EVENT, event("lease", 1025));
    crate::exec::take_record(Some(&r), k::EVENT, event("approved", 100));
    crate::exec::take_record(Some(&r), k::IMAGE, image(40));
    crate::exec::take_record(Some(&r), k::IMAGE, image(65_577));
    r.end(Instant::now(), &End::Closed);
    drop(r);
    done.recv_timeout(WAIT).unwrap();

    let data = std::fs::read(&path).unwrap();
    let mut records = Vec::new();
    salsa_rec::verify(
        &data,
        ID,
        |_| Ok(DataKey::from_bytes(&KEY).unwrap()),
        |rec| records.push((rec.kind, rec.payload.to_vec())),
    )
    .unwrap();
    let edge: Vec<(u8, Vec<u8>)> = records
        .into_iter()
        .filter(|(kind, p)| {
            *kind == k::IMAGE
                || serde_json::from_slice::<serde_json::Value>(p).is_ok_and(|v| {
                    matches!(
                        v["event"].as_str(),
                        Some(
                            "evidence"
                                | "approval"
                                | "secret_typed"
                                | "secret_field_gone"
                                | "mark"
                                | "mark_ended"
                                | "secret_blanks"
                                | "lease"
                                | "approved"
                        )
                    )
                })
        })
        .collect();
    assert_eq!(
        edge,
        [
            (k::EVENT, evidence),
            (k::EVENT, approval_fits),
            (k::EVENT, typed),
            (k::EVENT, gone),
            (k::EVENT, mark),
            (k::EVENT, mark_ended),
            (k::EVENT, screen),
            (k::IMAGE, image_min),
            (k::IMAGE, image_max),
        ]
    );
}

/// An observe call's four records.
fn calls() -> Vec<(u8, Vec<u8>)> {
    use salsa_rec::kind as k;
    let call = serde_json::json!({
        "call": 1, "api": "mcp", "method": "POST", "path": "/mcp", "tool": "observe",
        "rpc_id": 4, "run_id": null, "traceparent": null, "bytes": 30,
    });
    let reply = serde_json::json!({
        "call": 1, "status": 200, "content_type": "application/json", "bytes": 5,
        "complete": true,
    });
    vec![
        (k::CALL, serde_json::to_vec(&call).unwrap()),
        (
            k::REQUEST,
            salsa_rec::data_payload(1, b"{\"handle\":\"sh-1\"}"),
        ),
        (k::REPLY_DATA, salsa_rec::data_payload(1, b"\x89PNG")),
        (k::REPLY, serde_json::to_vec(&reply).unwrap()),
    ]
}

#[test]
fn vnc_shutdown_ends_the_session_as_stopped() {
    // The IPC reader's `Shutdown` at its worst: the socket is shut down before the pacer takes
    // the Stop, so the reader sees it closed first. The session was stopped, not closed by the
    // target: a recording that ended `target_closed` here fails `24.vnc.recording`.
    let mut s = start(64, 48, None);
    s.opened(64, 48);
    s.stopping.store(true, Ordering::SeqCst);
    s.socket.shutdown(std::net::Shutdown::Both).unwrap();
    assert_eq!(s.outcome(), Outcome::Stopped);
}

/// A server that sends updates and stops reading what the client sends doesn't hold the session
/// for good: each update is answered with a request, the socket fills, and the pacer's write,
/// which nothing else can end, gives up after [`SEND_TIMEOUT`]. The session then ends as closed
/// by the target.
#[test]
fn vnc_server_that_stops_reading_ends_the_session() {
    let mut s = start(64, 48, None);
    s.opened(64, 48);
    let thread = s.thread.take().unwrap();
    let deadline = Instant::now() + SEND_TIMEOUT + 4 * WAIT;
    let empty = update(&[]).repeat(1024);
    while !thread.is_finished() {
        assert!(Instant::now() < deadline, "the session goes on");
        // Updates of no rects, never reading the requests they are answered with.
        if s.server.0.write_all(&empty).is_err() {
            break;
        }
    }
    assert_eq!(thread.join().unwrap(), Outcome::TargetClosed);
}

/// A `Sync` in a vnc session whose server never reported its LED state (x11vnc's) sends nothing
/// to the server and ends nothing, and the session goes on taking keys. The IPC reader hands it
/// to the pacer: it is no longer an RDP session's alone
/// (`vnc_led_state_keeps_the_lock_keys_in_sync`).
#[test]
fn vnc_ignores_sync() {
    for locks in 0..=15 {
        assert!(!rdp_only(&ToAdapter::Sync { locks }), "{locks}");
    }
    // Input a vnc session takes isn't caught with it.
    assert!(!rdp_only(&ToAdapter::KeySym {
        keysym: 0x61,
        down: true,
        code: None,
    }));
    assert!(!rdp_only(&ToAdapter::Clipboard { text: "x".into() }));
    assert!(!rdp_only(&ToAdapter::Shutdown));
    // The session, around the Syncs, takes keys as before: the server sees the keys and nothing
    // between them, a key with its scancode as a KeyEvent too (no Extended Key Event confirmed).
    let mut s = start(1024, 768, None);
    s.opened(1024, 768);
    for locks in [0, 4, 7, 15] {
        s.send(Event::Sync(locks));
    }
    s.send(Event::KeySym {
        keysym: 0x61,
        down: true,
        code: Some(0x1E),
    });
    assert_eq!(s.server.message(), (4, vec![1, 0, 0, 0, 0, 0, 0x61]));
    s.server.quiet(100);
    s.send(Event::KeySym {
        keysym: 0x61,
        down: false,
        code: None,
    });
    assert_eq!(s.server.message(), (4, vec![0, 0, 0, 0, 0, 0, 0x61]));
    let keyboard = &s.stats.keyboard;
    assert!(!keyboard.qemu_keys.load(Ordering::Relaxed));
    assert_eq!(keyboard.leds.load(Ordering::Relaxed), 0, "no LED state");
    assert_eq!(keyboard.lock_toggles.load(Ordering::Relaxed), 0);
    s.stop();
}

/// A key `Event`.
fn key(keysym: u32, down: bool, code: Option<u16>) -> Event {
    Event::KeySym { keysym, down, code }
}

/// QEMU's Extended Key Event (the VNC keyboard extensions): no key goes as one before the server
/// confirms it with its rect (TigerVNC's empty, QEMU's the screen's size, in an update of its own
/// or among drawing rects); after it, a key with its scancode goes as QEMU's message with the
/// keysym and the XT scancode, and one without as a KeyEvent. A release at the controller's
/// detach goes as its press did. An agent's session, which never asks for it, ends on the rect.
#[test]
fn vnc_qemu_key_events_after_the_servers_confirmation() {
    let mut s = start(64, 48, None);
    s.opened(64, 48);
    s.send(key(0x61, true, Some(0x1E)));
    assert_eq!(s.server.message(), (4, vec![1, 0, 0, 0, 0, 0, 0x61]));
    s.send(key(0x61, false, Some(0x1E)));
    assert_eq!(s.server.message(), (4, vec![0, 0, 0, 0, 0, 0, 0x61]));
    // QEMU's confirmation: an update of its own, the rect the screen's size.
    s.server.write(&update(&[header(
        0,
        0,
        64,
        48,
        rfb::encoding::QEMU_KEY_EVENT,
    )]));
    assert_eq!(s.server.request(), (true, 64, 48));
    s.send(key(0x61, true, Some(0x1E)));
    assert_eq!(
        s.server.message(),
        (255, vec![0, 0, 1, 0, 0, 0, 0x61, 0, 0, 0, 0x1E])
    );
    // The stats say so by now: the pacer took the confirmation before this key (the reader
    // queued it before it asked for the next update, which only says the reader has).
    assert!(s.stats.keyboard.qemu_keys.load(Ordering::Relaxed));
    // Left Arrow, 0xE04B: XT 0xCB.
    s.send(key(0xFF51, true, Some(0xE04B)));
    assert_eq!(
        s.server.message(),
        (255, vec![0, 0, 1, 0, 0, 0xFF, 0x51, 0, 0, 0, 0xCB])
    );
    // Composed text has no scancode.
    s.send(key(0xE9, true, None));
    assert_eq!(s.server.message(), (4, vec![1, 0, 0, 0, 0, 0, 0xE9]));
    // The controller leaves: what it holds is released, newest first, each as it was pressed.
    s.send(Event::Detach("v-ctl".into()));
    assert_eq!(s.server.message(), (4, vec![0, 0, 0, 0, 0, 0, 0xE9]));
    assert_eq!(
        s.server.message(),
        (255, vec![0, 0, 0, 0, 0, 0xFF, 0x51, 0, 0, 0, 0xCB])
    );
    assert_eq!(
        s.server.message(),
        (255, vec![0, 0, 0, 0, 0, 0, 0x61, 0, 0, 0, 0x1E])
    );
    assert_eq!(
        s.stats.keyboard.qemu_key_events.load(Ordering::Relaxed),
        2,
        "the presses sent as QEMU's"
    );
    s.stop();

    // TigerVNC's: an empty rect among drawing ones.
    let mut s = start(64, 48, None);
    s.opened(64, 48);
    s.server.write(&update(&[
        raw(0, 0, 8, 8),
        header(0, 0, 0, 0, rfb::encoding::QEMU_KEY_EVENT),
    ]));
    let frame = s.next_frame();
    assert_eq!(tiles(&frame).len(), 1);
    assert_eq!(s.server.request(), (true, 64, 48));
    s.send(key(0x71, true, Some(0x10)));
    assert_eq!(
        s.server.message(),
        (255, vec![0, 0, 1, 0, 0, 0, 0x71, 0, 0, 0, 0x10])
    );
    s.stop();

    // An agent's session never asked for it.
    let mut s = start_agent(64, 48);
    s.opened(64, 48);
    s.server.write(&update(&[header(
        0,
        0,
        0,
        0,
        rfb::encoding::QEMU_KEY_EVENT,
    )]));
    match s.outcome() {
        Outcome::Protocol(detail) => assert!(detail.contains("-258"), "{detail}"),
        other => panic!("{other:?}"),
    }
}

/// A ServerIdentity rect: its text's length for a width, and no height.
fn identity(name: &[u8]) -> Vec<u8> {
    let length = u16::try_from(name.len()).unwrap();
    let mut r = header(0, 0, length, 0, rfb::encoding::SERVER_IDENTITY);
    r.extend(name);
    r
}

/// A server that names LibVNCServer gets a shifted Tab as ISO_Left_Tab, from a person's session
/// and an agent's; one that names something else, or nothing, gets a Tab. When the controller
/// leaves with it held, what was sent is released.
#[test]
fn vnc_shifted_tab_goes_as_the_server_takes_it() {
    let shift = |down: bool| (4, vec![u8::from(down), 0, 0, 0, 0, 0xFF, 0xE1]);
    let tab = |down: bool, sym: [u8; 2]| (4, vec![u8::from(down), 0, 0, 0, 0, sym[0], sym[1]]);
    let (plain, back) = ([0xFF, 0x09], [0xFE, 0x20]);
    for (name, want) in [
        (&b"unknown (LibVNCServer 0.9.15)\0"[..], back),
        (b"SomeOtherServer 1.0", plain),
        (b"", plain),
    ] {
        for agent in [false, true] {
            let mut s = if agent {
                start_agent(64, 48)
            } else {
                start(64, 48, None)
            };
            s.opened(64, 48);
            s.server.write(&update(&[identity(name)]));
            assert_eq!(s.server.request(), (true, 64, 48));
            s.send(key(0xFFE1, true, None));
            s.send(key(0xFF09, true, None));
            assert_eq!(s.server.message(), shift(true));
            assert_eq!(s.server.message(), tab(true, want), "agent: {agent}");
            s.send(Event::Detach("v-ctl".into()));
            assert_eq!(s.server.message(), tab(false, want), "agent: {agent}");
            assert_eq!(s.server.message(), shift(false));
        }
    }
}

/// A ServerIdentity too long, or with a height, ends the session as any malformed rect does, and
/// its text is in no error.
#[test]
fn vnc_a_malformed_identity_ends_the_session() {
    let long = vec![b'x'; usize::from(rfb::MAX_IDENTITY) + 1];
    let mut tall = header(0, 0, 4, 1, rfb::encoding::SERVER_IDENTITY);
    tall.extend(b"xxxx");
    for rect in [identity(&long), tall] {
        let mut s = start(64, 48, None);
        s.opened(64, 48);
        s.server.write(&update(&[rect]));
        match s.outcome() {
            Outcome::Protocol(detail) => {
                assert!(detail.contains("ServerIdentity of"), "{detail}");
                assert!(!detail.contains("xx"), "{detail}");
            }
            other => panic!("{other:?}"),
        }
    }
}

/// An LED state rect: the server's lock states.
fn leds(state: u8) -> Vec<u8> {
    let mut r = header(0, 0, 0, 0, rfb::encoding::LED_STATE);
    r.push(state);
    r
}

/// QEMU's LED state (the VNC keyboard extensions): the server's lock states reach the session
/// (its stats' `keyboard.leds`), and the page's `Sync` sets them, by toggling each lock that
/// differs with its key, pressed and released: at the `Sync`, and before the controller's next
/// key once the server's changed under it. The controller's own Caps Lock toggles both sides, and
/// isn't toggled back; the server's report from before it is ignored once. With QEMU's Extended
/// Key Event confirmed the toggles go by their scancodes. An agent's session ends on the rect.
#[test]
fn vnc_led_state_keeps_the_lock_keys_in_sync() {
    let caps = |down: bool| (4, vec![u8::from(down), 0, 0, 0, 0, 0xFF, 0xE5]);
    let leds_now = |s: &Running| s.stats.keyboard.leds.load(Ordering::Relaxed).checked_sub(1);
    // The server's report reaches the stats once the pacer takes it: the reader queues it for the
    // pacer before it asks for the next update, so that request says only that the reader has.
    // A report that changes the state is waited for, within the deadline.
    let leds_become = |s: &Running, want: Option<u64>| {
        let deadline = Instant::now() + WAIT;
        while leds_now(s) != want && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(leds_now(s), want);
    };
    let mut s = start(64, 48, None);
    s.opened(64, 48);
    // Caps Lock is on on the server; the page's Sync has none on.
    s.server.write(&update(&[leds(4)]));
    assert_eq!(s.server.request(), (true, 64, 48));
    leds_become(&s, Some(4));
    s.send(Event::Sync(0));
    assert_eq!(s.server.message(), caps(true));
    assert_eq!(s.server.message(), caps(false));
    assert_eq!(leds_now(&s), Some(0));
    s.server.write(&update(&[leds(0)]));
    assert_eq!(s.server.request(), (true, 64, 48));
    s.send(key(0x61, true, None));
    assert_eq!(s.server.message(), (4, vec![1, 0, 0, 0, 0, 0, 0x61]));
    // Someone else turns Caps Lock on, with Num Lock: the page's next press turns both back off
    // first, Caps Lock first. A release toggles nothing.
    s.server.write(&update(&[leds(4 | 2)]));
    assert_eq!(s.server.request(), (true, 64, 48));
    s.send(key(0x61, false, None));
    assert_eq!(s.server.message(), (4, vec![0, 0, 0, 0, 0, 0, 0x61]));
    s.send(key(0x62, true, None));
    assert_eq!(s.server.message(), caps(true));
    assert_eq!(s.server.message(), caps(false));
    assert_eq!(s.server.message(), (4, vec![1, 0, 0, 0, 0, 0xFF, 0x7F]));
    assert_eq!(s.server.message(), (4, vec![0, 0, 0, 0, 0, 0xFF, 0x7F]));
    assert_eq!(s.server.message(), (4, vec![1, 0, 0, 0, 0, 0, 0x62]));
    assert_eq!(leds_now(&s), Some(0));
    // The controller's own Caps Lock: on, on both sides, and not toggled back, even when the
    // server's report from before the press comes after it.
    s.send(key(0xFFE5, true, None));
    s.send(key(0xFFE5, false, None));
    assert_eq!(s.server.message(), caps(true));
    assert_eq!(s.server.message(), caps(false));
    s.server.write(&update(&[leds(0)]));
    assert_eq!(s.server.request(), (true, 64, 48));
    s.send(key(0x63, true, None));
    assert_eq!(s.server.message(), (4, vec![1, 0, 0, 0, 0, 0, 0x63]));
    // Read after the next key, which the pacer takes after the report: it changed nothing.
    assert_eq!(leds_now(&s), Some(4));
    // The next report is believed: Caps Lock went off on the server, and the page's next press
    // turns it on, by its scancode now that the server takes QEMU's Extended Key Event.
    s.server.write(&update(&[
        header(0, 0, 0, 0, rfb::encoding::QEMU_KEY_EVENT),
        leds(0),
    ]));
    assert_eq!(s.server.request(), (true, 64, 48));
    leds_become(&s, Some(0));
    s.send(key(0x64, true, Some(0x20)));
    assert_eq!(
        s.server.message(),
        (255, vec![0, 0, 1, 0, 0, 0xFF, 0xE5, 0, 0, 0, 0x3A])
    );
    assert_eq!(
        s.server.message(),
        (255, vec![0, 0, 0, 0, 0, 0xFF, 0xE5, 0, 0, 0, 0x3A])
    );
    assert_eq!(
        s.server.message(),
        (255, vec![0, 0, 1, 0, 0, 0, 0x64, 0, 0, 0, 0x20])
    );
    assert_eq!(leds_now(&s), Some(4));
    assert_eq!(s.stats.keyboard.lock_toggles.load(Ordering::Relaxed), 4);
    s.stop();

    // An agent's session never asked for it.
    let mut s = start_agent(64, 48);
    s.opened(64, 48);
    s.server.write(&update(&[leds(4)]));
    match s.outcome() {
        Outcome::Protocol(detail) => assert!(detail.contains("-261"), "{detail}"),
        other => panic!("{other:?}"),
    }
}
/// A vnc session has no sound, so the controller's `AudioDelay` is dropped
/// as an RDP session's other messages are: it sends nothing to the server and ends nothing, and
/// the session goes on taking keys.
#[test]
fn vnc_ignores_audio_delay() {
    for ms in [0, 85, 2000] {
        assert!(rdp_only(&ToAdapter::AudioDelay { ms }), "{ms}");
    }
    let mut s = start(1024, 768, None);
    s.opened(1024, 768);
    s.send(Event::KeySym {
        keysym: 0x62,
        down: true,
        code: None,
    });
    assert_eq!(s.server.message(), (4, vec![1, 0, 0, 0, 0, 0, 0x62]));
    s.server.quiet(100);
    s.send(Event::KeySym {
        keysym: 0x62,
        down: false,
        code: None,
    });
    assert_eq!(s.server.message(), (4, vec![0, 0, 0, 0, 0, 0, 0x62]));
    s.stop();
}

/// A server that never sent an ExtendedDesktopSize rect (x11vnc's, or one that asked for
/// DesktopSize alone) can't be resized, so a vnc session's `DesktopResize` sends it nothing and
/// ends nothing, and the session goes on taking keys. The IPC reader hands it to the pacer: it
/// is no longer an RDP session's alone.
#[test]
fn vnc_ignores_desktop_resize() {
    for (width, height, scale) in [(200, 200, 100), (1600, 900, 150), (8192, 8192, 500)] {
        assert!(
            !rdp_only(&ToAdapter::DesktopResize {
                width,
                height,
                scale
            }),
            "{width}x{height}@{scale}"
        );
    }
    let mut s = start(1024, 768, None);
    s.opened(1024, 768);
    // A plain DesktopSize says nothing of SetDesktopSize.
    s.server.write(&update(&[header(0, 0, 800, 600, -223)]));
    let _ = s.collect(100);
    assert_eq!(s.server.request(), (false, 800, 600));
    s.send(Event::Resize {
        width: 1280,
        height: 720,
    });
    s.server.quiet(150);
    s.send(Event::KeySym {
        keysym: 0x63,
        down: true,
        code: None,
    });
    assert_eq!(s.server.message(), (4, vec![1, 0, 0, 0, 0, 0, 0x63]));
    s.server.quiet(100);
    s.send(Event::KeySym {
        keysym: 0x63,
        down: false,
        code: None,
    });
    assert_eq!(s.server.message(), (4, vec![0, 0, 0, 0, 0, 0, 0x63]));
    s.stop();
}

/// Once the server has sent an ExtendedDesktopSize, the page's size goes to it as a
/// SetDesktopSize of one screen (the server's first's id and flags): one at a time, the newest
/// once it answered, never the size it is, one it refused, or one over the limits. Its answer,
/// or its own change, starts an epoch at the new size when the size changed, and nothing when it
/// didn't; a refusal changes nothing.
#[test]
fn vnc_desktop_resize_asks_the_server_one_size_at_a_time() {
    let mut s = start(1024, 768, None);
    s.opened(1024, 768);
    // Before the server says it takes one, a size waits.
    s.send(Event::Resize {
        width: 1280,
        height: 720,
    });
    s.server.quiet(150);
    // Its announcement, at the size it is: no epoch, no frame.
    s.server.write(&update(&[extended_size(
        0,
        0,
        1024,
        768,
        &[(7, 3), (9, 0)],
    )]));
    assert_eq!(s.server.request(), (true, 1024, 768));
    assert_eq!(
        s.server.set_desktop_size(),
        (1280, 720, 7, [0, 0, 1280, 720], 3)
    );
    let (display, other) = s.collect(100);
    assert!(display.is_empty(), "{display:?}");
    assert!(other.is_empty(), "{other:?}");
    // Two more while it is asked: the newest goes once it answers.
    s.send(Event::Resize {
        width: 1400,
        height: 800,
    });
    s.send(Event::Resize {
        width: 1500,
        height: 900,
    });
    s.server.quiet(150);
    s.server
        .write(&update(&[extended_size(1, 0, 1280, 720, &[(7, 3)])]));
    assert_eq!(s.server.request(), (false, 1280, 720));
    assert_eq!(
        s.server.set_desktop_size(),
        (1500, 900, 7, [0, 0, 1500, 900], 3)
    );
    let (display, _) = s.collect(100);
    assert_eq!(
        display,
        [
            Message::Display(DisplayMessage::Epoch {
                epoch: 2,
                reason: EpochReason::Resize
            }),
            Message::Display(DisplayMessage::CreateSurface {
                surface: 1,
                width: 1280,
                height: 720
            }),
        ]
    );
    // It refuses (1: prohibited) with its own size: nothing changes, and that size isn't asked
    // again, nor the size it is, nor one over the limits; another is.
    s.server
        .write(&update(&[extended_size(1, 1, 1280, 720, &[(7, 3)])]));
    assert_eq!(s.server.request(), (true, 1280, 720));
    let (display, _) = s.collect(100);
    assert!(display.is_empty(), "{display:?}");
    for (width, height) in [(1500, 900), (1280, 720), (8192, 8192)] {
        s.send(Event::Resize { width, height });
    }
    s.server.quiet(150);
    s.send(Event::Resize {
        width: 1300,
        height: 700,
    });
    assert_eq!(
        s.server.set_desktop_size(),
        (1300, 700, 7, [0, 0, 1300, 700], 3)
    );
    // The server's own change, before it answers: an epoch at its size; the pointer is clamped
    // to it.
    s.server.write(&update(&[
        extended_size(0, 0, 800, 600, &[(7, 3)]),
        raw(0, 0, 8, 8),
    ]));
    let frame = s.next_frame();
    assert_eq!(
        frame[..2],
        [
            Message::Display(DisplayMessage::Epoch {
                epoch: 3,
                reason: EpochReason::Resize
            }),
            Message::Display(DisplayMessage::CreateSurface {
                surface: 1,
                width: 800,
                height: 600
            }),
        ]
    );
    assert_eq!(s.server.request(), (false, 800, 600));
    s.send(move_to(5000, 5000, 0, None));
    assert_eq!(s.server.message(), (5, vec![0, 3, 31, 2, 87]));
    s.stop();
}

/// The pacer's loop runs `pace` and then `resize`. When the reader ends an update between the
/// two, the request it left due goes before the size: `resize` waits for the `UpdateDone`, and
/// that turn sends both in order. A request that backpressure holds doesn't hold the size.
#[test]
fn vnc_desktop_resize_waits_for_the_request_an_update_left_due() {
    let (client, server) = pair();
    let mut server = Server(server);
    let (out, _out_rx) = mpsc::channel();
    let shared = Arc::new(Mutex::new(State {
        epoch: 1,
        width: 1280,
        height: 720,
        cursor: None,
        // The update ended after `pace` looked: no request in flight, none in progress.
        in_update: false,
        in_flight: None,
        updated: None,
        frame: 0,
        catching_up: None,
        alive: None,
        next_full: false,
        screen: Some(rfb::Screen { id: 7, flags: 3 }),
        answered: None,
        fences: 0,
        jpeg: false,
    }));
    let mut pacer = Pacer {
        write: Socket::Tcp(client),
        cut: Arc::default(),
        asked: Arc::default(),
        caps: None,
        text: None,
        shared,
        emit: Emit {
            out,
            recorder: None,
            stats: Arc::new(Stats::default()),
        },
        controller: "person".into(),
        congested: HashSet::new(),
        full: HashSet::new(),
        continuous: Continuous::Unknown,
        refresh: false,
        nudged: false,
        epoch_asked: false,
        paced: false,
        looks: 0,
        look_asked: false,
        catch_up: None,
        held: Vec::new(),
        keyboard: keyboard::Keyboard::default(),
        at: None,
        wanted: Some((1500, 900)),
        sizing: None,
        refused: None,
        refusals: crate::clipnote::Refusals::default(),
    };
    pacer.resize().unwrap();
    server.quiet(50);
    pacer.pace().unwrap();
    pacer.resize().unwrap();
    assert_eq!(server.request(), (true, 1280, 720));
    assert_eq!(
        server.set_desktop_size(),
        (1500, 900, 7, [0, 0, 1500, 900], 3)
    );
    // Held by a congested viewer, the request waits and the size doesn't.
    lock(&pacer.shared).in_flight = None;
    pacer.sizing = None;
    pacer.wanted = Some((1400, 800));
    pacer.congested.insert("viewer".into());
    pacer.pace().unwrap();
    pacer.resize().unwrap();
    assert_eq!(
        server.set_desktop_size(),
        (1400, 800, 7, [0, 0, 1400, 800], 3)
    );
    server.quiet(50);
}

/// An agent's desktop keeps its size. Its session never asks for ExtendedDesktopSize,
/// so a `DesktopResize` sends the server nothing, and an ExtendedDesktopSize rect is a violation,
/// as any encoding not asked for.
#[test]
fn vnc_agent_session_is_never_resized() {
    let mut s = start_agent(1024, 768);
    s.opened(1024, 768);
    s.send(Event::Resize {
        width: 1280,
        height: 720,
    });
    s.server.quiet(150);
    s.server
        .write(&update(&[extended_size(0, 0, 1024, 768, &[(7, 3)])]));
    let (display, _) = s.collect(100);
    assert!(display.is_empty(), "{display:?}");
    match s.outcome() {
        Outcome::Protocol(detail) => assert!(detail.contains("-308"), "{detail}"),
        other => panic!("{other:?}"),
    }
}

fn move_to(x: u16, y: u16, buttons: u8, wheel: Option<WheelStep>) -> Event {
    Event::Pointer(PointerInput {
        x,
        y,
        buttons,
        wheel,
        relative: None,
    })
}

/// A move records its clamped position; a press or a wheel notch at the same
/// place records nothing, and neither does a key.
#[test]
fn vnc_pointer_positions_are_recorded_when_they_move() {
    let dir = tempfile::tempdir().unwrap();
    let (path, file, setup) = recording(dir.path(), RecordingMode::BestEffort);
    let (hooks, _edge, _stopped) = capture_hooks();
    let (r, done) = Recorder::start(ID, file, setup, hooks).unwrap();
    let mut s = start(1024, 768, Some(r.clone()));
    s.opened(1024, 768);
    s.send(move_to(10, 20, 0, None));
    assert_eq!(s.server.message(), (5, vec![0, 0, 10, 0, 20]));
    // A press, a release and a wheel notch where it is: no new position.
    s.send(move_to(10, 20, 1, None));
    s.server.message();
    s.send(move_to(10, 20, 0, None));
    s.server.message();
    s.send(move_to(10, 20, 0, Some(WheelStep::Down)));
    s.server.message();
    s.server.message();
    s.send(Event::KeySym {
        keysym: 0x61,
        down: true,
        code: None,
    });
    s.server.message();
    // Clamped to the framebuffer; the same clamped place again records nothing.
    s.send(move_to(2000, 900, 0, None));
    assert_eq!(s.server.message(), (5, vec![0, 3, 0xFF, 2, 0xFF]));
    s.send(move_to(1500, 800, 0, None));
    s.server.message();
    s.send(move_to(30, 40, 4, None));
    s.server.message();
    assert_eq!(s.stop(), Outcome::Stopped);
    r.end(Instant::now(), &End::Closed);
    drop(r);
    done.recv_timeout(WAIT).unwrap();
    assert_eq!(
        crate::recorder::tests::recorded_pointers(&path),
        [(10, 20), (1023, 767), (30, 40)]
    );
}

/// Input while input is frozen goes nowhere, and records no pointer; a move
/// after the resume does.
#[test]
fn frozen_input_records_no_pointer() {
    let dir = tempfile::tempdir().unwrap();
    let (path, file, mut setup) = recording(dir.path(), RecordingMode::FailClosed);
    setup.freeze_after_s = 1;
    let (events_tx, events_rx) = mpsc::channel();
    let (out_tx, out) = mpsc::channel();
    let hooks = hooks(out_tx.clone(), events_tx.clone());
    let (r, done) = Recorder::start(ID, file, setup, hooks).unwrap();
    let mut s = start_with(
        1024,
        768,
        Some(r.clone()),
        (events_tx, events_rx),
        out_tx,
        out,
    );
    s.opened(1024, 768);
    s.send(move_to(5, 6, 0, None));
    s.server.message();
    r.stall(true);
    until("input froze", || r.frozen());
    // The freeze releases the buttons where the pointer is: no new position.
    assert_eq!(s.server.message(), (5, vec![0, 0, 5, 0, 6]));
    for (x, y) in [(50, 60), (70, 80)] {
        s.send(move_to(x, y, 1, None));
    }
    s.server.quiet(200);
    r.stall(false);
    until("input resumed", || !r.frozen());
    s.send(move_to(90, 100, 0, None));
    assert_eq!(s.server.message(), (5, vec![0, 0, 90, 0, 100]));
    assert_eq!(s.stop(), Outcome::Stopped);
    r.end(Instant::now(), &End::Closed);
    drop(r);
    done.recv_timeout(WAIT).unwrap();
    assert_eq!(
        crate::recorder::tests::recorded_pointers(&path),
        [(5, 6), (90, 100)]
    );

    // RDP's pointer path, frozen: no events and no record.
    let dir = tempfile::tempdir().unwrap();
    let (path, file, mut setup) = recording(dir.path(), RecordingMode::FailClosed);
    setup.freeze_after_s = 1;
    let (hooks, _edge, _stopped) = capture_hooks();
    let (r, done) = Recorder::start(ID, file, setup, hooks).unwrap();
    let mut controls = crate::rdp::test_controls();
    let p = PointerInput {
        x: 7,
        y: 8,
        buttons: 0,
        wheel: None,
        relative: None,
    };
    r.stall(true);
    // A record the stalled spool holds back, so the lag grows.
    r.event(Instant::now(), serde_json::json!({"event": "opened"}));
    until("input froze", || r.frozen());
    assert!(crate::rdp::pointer_input(&mut controls, Some(&r), p).is_empty());
    r.stall(false);
    until("input resumed", || !r.frozen());
    assert_eq!(
        crate::rdp::pointer_input(&mut controls, Some(&r), p).len(),
        1
    );
    r.end(Instant::now(), &End::Closed);
    drop(r);
    done.recv_timeout(WAIT).unwrap();
    assert_eq!(crate::recorder::tests::recorded_pointers(&path), [(7, 8)]);
}

/// The edge's clear of a holder's text at a session's end:
/// the empty text queued before the stop reaches the server before the socket closes, as
/// a lone NUL in plain cut text, and as a `notify` of no formats with the Extended Clipboard,
/// which empties the server's clipboard with no `request` to wait for.
#[test]
fn vnc_the_clear_before_a_stop_reaches_the_server_first() {
    use cut::flag::{CAPS, NOTIFY, PEEK, PROVIDE, REQUEST, TEXT};
    let mut s = start(64, 48, None);
    s.opened(64, 48);
    s.send(Event::Clipboard("".into()));
    s.send(Event::Stop);
    assert_eq!(s.server.message(), (6, vec![0, 0, 0, 0, 0, 0, 1, 0]));
    let mut rest = Vec::new();
    s.server.0.read_to_end(&mut rest).expect("the end");
    assert_eq!(rest, b"", "nothing after the clear: the socket closed");
    assert_eq!(s.outcome(), Outcome::Stopped);

    let mut s = start(64, 48, None);
    s.opened(64, 48);
    let all = TEXT | REQUEST | PEEK | NOTIFY | PROVIDE;
    s.server.write(&extended(CAPS | all, &[0, 0, 0, 0]));
    assert_eq!(s.server.extended(), (CAPS | all, vec![0, 0, 0, 0]));
    s.send(Event::Clipboard("".into()));
    s.send(Event::Stop);
    assert_eq!(s.server.extended(), (NOTIFY, vec![]));
    let mut rest = Vec::new();
    s.server.0.read_to_end(&mut rest).expect("the end");
    assert_eq!(rest, b"");
    assert_eq!(s.outcome(), Outcome::Stopped);
}
