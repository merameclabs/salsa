//! Salsa's fuzz targets: the bodies of the five libFuzzer targets, as
//! functions the replay tests call too. Each `pub fn NAME(data: &[u8])` panics only on a finding:
//! a panic in the code under test, or its oracle's `assert!`.
//!
//! | Target | Input | Oracle |
//! |---|---|---|
//! | [`swp`] | one WebSocket message from a browser | what decodes encodes again to an equal value |
//! | [`vt`] | a 3-byte geometry header, then the target's output | no fault and no diff outside the restricted subset |
//! | [`rfb`] | byte 0's low bit (agent), then everything a VNC server sends | every rect inside the framebuffer |
//! | [`gfx`] | length-prefixed graphics-channel messages, as a `.sgfx` holds them | salsa frame's model takes what the relay emits |
//! | [`rdpdr`] | records: a length-prefixed RDPDR message of the host's, or a step of the page's | every answer encodes; what the drive keeps stays within its bounds |
//!
//! See README.md for running them, and for how a finding becomes a regression file.

use salsa_adapter::rdp::drive::fuzzing::Session as DriveSession;
use salsa_adapter::rdp::gfx::fuzzing::Channel;
use salsa_adapter::vnc::fuzzing::serve;
use salsa_frame::model::Model;
use salsa_proto::channel::{
    self, CLIPBOARD, CONTROL, CURSOR, DISPLAY, FEEDBACK, INPUT, TERMINAL, decode_message,
};
use salsa_proto::display::{
    CODEC_ALPHA, CODEC_AVC420, CODEC_AVC444, CODEC_AVC444V2, CODEC_CLEARCODEC, CODEC_PROGRESSIVE,
    DisplayMessage,
};
use salsa_proto::frame::{
    Frame, Reassembler, StreamDecoder, decode_datagram, decode_frame, decode_frames,
};
use salsa_term::differential::Session;

/// Each target's `-max_len`.
pub const MAX_LEN_SWP: usize = 131_072;
pub const MAX_LEN_VT: usize = 65_536;
pub const MAX_LEN_RFB: usize = 262_144;
pub const MAX_LEN_GFX: usize = 524_288;
pub const MAX_LEN_RDPDR: usize = 65_536;

/// The channels a browser sends on (the edge's `messages()`).
const CLIENT_CHANNELS: [u64; 5] = [CONTROL, TERMINAL, INPUT, CLIPBOARD, FEEDBACK];

/// The edge's reassembly limits for those channels (`salsa-edge/src/swp.rs`).
fn edge_limit(channel: u64) -> usize {
    match channel {
        TERMINAL => salsa_proto::terminal::MAX_PASTE + 32,
        CLIPBOARD => salsa_proto::clipboard::MAX_TEXT + 32,
        FEEDBACK => 1024,
        _ => 64 * 1024,
    }
}

/// The lengths of the pieces a WebTransport stream delivers the same bytes in, in turn.
const STREAM_PIECES: [usize; 4] = [1, 7, 64, 4096];

/// SWP: `data` as one WebSocket message (`decode_frames`, each client channel's frames through
/// its own reassembler, each whole message decoded), as a WebTransport stream cut in pieces, and
/// as a datagram. Every frame and message that decodes encodes again to an equal value.
pub fn swp(data: &[u8]) {
    // A WebSocket message: whole frames only, every one on a client channel.
    if let Ok(frames) = decode_frames(data) {
        let mut ws = Channels::new();
        for frame in frames {
            if ws.frame(frame).is_err() {
                break;
            }
        }
    }
    // The same bytes as a stream, in pieces of 1, 7, 64 and 4,096 bytes in turn.
    let mut stream = StreamDecoder::default();
    let mut wt = Channels::new();
    let mut at = 0;
    'stream: for len in STREAM_PIECES.iter().cycle() {
        if at >= data.len() {
            break;
        }
        let end = (at + len).min(data.len());
        stream.push(&data[at..end]);
        at = end;
        loop {
            match stream.next_frame() {
                Ok(Some(frame)) => {
                    if wt.frame(frame).is_err() {
                        break 'stream;
                    }
                }
                Ok(None) => break,
                Err(_) => break 'stream,
            }
        }
    }
    // A datagram.
    if let Ok(frame) = decode_datagram(data) {
        frame_roundtrips(&frame);
        assert!(!frame.more(), "a datagram with MORE decoded");
        if let Ok(message) = decode_message(frame.channel, &frame.payload) {
            message_roundtrips(frame.channel, &message);
        }
    }
}

/// One reassembler per client channel, as the edge keeps them.
struct Channels(Vec<(u64, Reassembler)>);

impl Channels {
    fn new() -> Self {
        Self(
            CLIENT_CHANNELS
                .iter()
                .map(|&c| (c, Reassembler::new(edge_limit(c))))
                .collect(),
        )
    }

    /// A frame: checked to encode again, then on a client channel reassembled, and each whole
    /// message decoded. `Err` where the edge would end the connection.
    fn frame(&mut self, frame: Frame) -> Result<(), ()> {
        frame_roundtrips(&frame);
        let channel = frame.channel;
        let Some((_, reassembler)) = self.0.iter_mut().find(|(c, _)| *c == channel) else {
            return Err(());
        };
        match reassembler.push(frame) {
            Ok(Some(payload)) => {
                if let Ok(message) = decode_message(channel, &payload) {
                    message_roundtrips(channel, &message);
                }
                Ok(())
            }
            Ok(None) => Ok(()),
            Err(_) => Err(()),
        }
    }
}

fn frame_roundtrips(frame: &Frame) {
    let mut wire = Vec::new();
    frame.encode(&mut wire);
    let again = decode_frame(&wire).map(|(f, used)| (f, used == wire.len()));
    assert_eq!(
        again,
        Ok((frame.clone(), true)),
        "a frame on channel {} doesn't decode again from its own encoding",
        frame.channel
    );
}

fn message_roundtrips(channel: u64, message: &channel::Message) {
    let wire = message.encode();
    assert_eq!(
        decode_message(channel, &wire).as_ref(),
        Ok(message),
        "a message on channel {channel} doesn't decode again from its own encoding"
    );
}

/// VT: bytes 0–2 a header (cols = 2 + b0 % 199, rows = 1 + b1 % 60, chunk = 1 + b2), the rest the
/// target's output, fed to a differential session in chunks, each followed by a diff. Feeding
/// and diffing succeed, and every diff stays in the restricted subset.
pub fn vt(data: &[u8]) {
    let [b0, b1, b2, rest @ ..] = data else {
        return;
    };
    let cols = 2 + u16::from(*b0) % 199;
    let rows = 1 + u16::from(*b1) % 60;
    let chunk = 1 + usize::from(*b2);
    let mut session = Session::new(cols, rows, VT_SCROLLBACK)
        .unwrap_or_else(|e| panic!("a {cols} x {rows} session: {e}"));
    session.check_subset = true;
    for piece in rest.chunks(chunk) {
        session
            .feed(piece)
            .unwrap_or_else(|e| panic!("feed at {cols} x {rows}: {e}"));
        session
            .sync()
            .unwrap_or_else(|e| panic!("sync at {cols} x {rows}: {e}"));
        assert!(
            session.result.violations.is_empty(),
            "a diff outside the restricted subset at {cols} x {rows}: {:?}",
            session.result.violations
        );
    }
}

/// The scrollback of the `vt` target's terminals: `salsa-dev fuzz term`'s.
const VT_SCROLLBACK: usize = 1000;

/// RFB: byte 0's low bit is agent mode; the rest is everything the server sends. The handshake
/// (password `fuzz`) and the update loop run to the stream's end; every rect the loop hands on
/// lies inside the framebuffer that ServerInit or the last DesktopSize announced.
pub fn rfb(data: &[u8]) {
    let Some((first, server)) = data.split_first() else {
        return;
    };
    let run = serve(server, first & 1 == 1);
    let Some(connected) = run.connected else {
        assert!(
            run.display.is_empty(),
            "display messages without a handshake"
        );
        return;
    };
    let (mut width, mut height) = (u32::from(connected.width), u32::from(connected.height));
    let inside = |x: u16, y: u16, w: u16, h: u16, fw: u32, fh: u32| {
        u32::from(x) + u32::from(w) <= fw && u32::from(y) + u32::from(h) <= fh
    };
    for out in &run.display {
        if out.channel == CURSOR {
            continue;
        }
        assert_eq!(out.channel, DISPLAY, "a display message on another channel");
        let m = DisplayMessage::decode(&out.message)
            .unwrap_or_else(|e| panic!("a display message that doesn't decode: {e:?}"));
        match &m {
            DisplayMessage::CreateSurface {
                width: w,
                height: h,
                ..
            } => (width, height) = (u32::from(*w), u32::from(*h)),
            DisplayMessage::Codec(c) => assert!(
                inside(c.x, c.y, c.width, c.height, width, height),
                "a tile at ({}, {}) of {} x {} outside the {width} x {height} framebuffer",
                c.x,
                c.y,
                c.width,
                c.height
            ),
            DisplayMessage::SurfaceToSurface { rect, points, .. } => {
                let [sx, sy, w, h] = *rect;
                assert!(
                    inside(sx, sy, w, h, width, height),
                    "a copy's source {rect:?} outside the {width} x {height} framebuffer"
                );
                for p in points.chunks(2) {
                    let [x, y] = p else {
                        panic!("a copy's destination with an odd number of coordinates");
                    };
                    assert!(
                        inside(*x, *y, w, h, width, height),
                        "a copy to ({x}, {y}) of {w} x {h} outside the {width} x {height} \
                         framebuffer"
                    );
                }
            }
            _ => {}
        }
    }
}

/// GFX: records (a u32 little-endian length, then one graphics-channel message), through one
/// ZGFX history and one translator, as the relay runs them; every display message they emit goes
/// into one salsa frame model, AVC payloads skipped. The model takes each, but for rule 6 on a
/// clearcodec, progressive or alpha payload, which only its decoder can check: the product ends
/// the session on one it can't decode.
pub fn gfx(data: &[u8]) {
    let mut channel = Channel::default();
    let mut model = Model::default();
    let mut rest = data;
    let mut out = Vec::new();
    while let Some((length, after)) = rest.split_first_chunk::<4>() {
        let length = u32::from_le_bytes(*length) as usize;
        let Some((message, after)) = after.split_at_checked(length) else {
            break;
        };
        rest = after;
        out.clear();
        let fed = channel.message(message, &mut out);
        for m in &out {
            if matches!(m, DisplayMessage::Codec(c)
                if [CODEC_AVC420, CODEC_AVC444, CODEC_AVC444V2].contains(&c.codec))
            {
                continue;
            }
            // Through SWP's codec, as the edge checks it.
            let m = DisplayMessage::decode(&m.encode())
                .unwrap_or_else(|e| panic!("{m:?} doesn't decode again: {e:?}"));
            match model.apply(&m) {
                Ok(_) => {}
                Err(e) if e.rule == 6 => {
                    let opaque = matches!(&m, DisplayMessage::Codec(c)
                        if [CODEC_CLEARCODEC, CODEC_PROGRESSIVE, CODEC_ALPHA].contains(&c.codec));
                    assert!(opaque, "salsa frame refused {m:?}: {e:?}");
                }
                Err(e) => panic!("salsa frame refused {m:?}: {e:?}"),
            }
        }
        if fed.is_err() {
            break;
        }
    }
}

/// The RDP drive: a host that has taken it, then records. A record is a u16 little-endian length
/// and that many bytes, an RDPDR message of the host's; length 0 is followed by two bytes, a step
/// of the page's or the clock's. No message fails the session, every answer encodes, and the
/// opens, the requests that wait and the bytes held stay within their bounds
/// (`rdp::drive::fuzzing::Session`).
pub fn rdpdr(data: &[u8]) {
    let mut session = DriveSession::default();
    let mut rest = data;
    while let Some((length, after)) = rest.split_first_chunk::<2>() {
        let length = usize::from(u16::from_le_bytes(*length));
        if length == 0 {
            let Some(([what, with], after)) = after.split_first_chunk::<2>() else {
                break;
            };
            session.page(*what, *with);
            rest = after;
            continue;
        }
        let Some((message, after)) = after.split_at_checked(length) else {
            break;
        };
        session.message(message);
        rest = after;
    }
}
