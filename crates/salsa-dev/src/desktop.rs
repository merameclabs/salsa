//! `salsa-dev probe desktop`: open a desktop session, wait for its first
//! frame, optionally type into it, hold it, close it, and report what came: frames, display
//! bytes, epochs, the surface, cursor shapes, notices and the end. It applies no display rule.
//!
//! `--egress` sends `Open.egress`, and the counts take either egress:
//! frames are `FrameEnd`s and `VideoFrame`s, epochs `Epoch`s and `VideoConfig`s, and the bytes
//! are channel 16's and 17's. It decodes no video, but checks video rules 1–3 (README §6c), and
//! fails on a stream that breaks one.
//!
//! `--with-shift` holds Left Shift around each character that needs it on a
//! US layout, as a person's typing does; `--clipboard-send` sends a
//! clipboard `Text` once the session is open, before any key; `--until-clipboard N` ends the hold
//! once N `Text`s have arrived; and the JSON lists each `Text` received (`clipboard`) and each
//! notice's `detail`. The rich clipboard: `--clipboard-send-html`
//! makes it a `Rich`, and a `Rich` received is listed with its `formats`
//! and each format's bytes.
//!
//! With `--egress passthrough` the probe is a passthrough client. It applies
//! every channel-16 message to `salsa frame`'s model, on a thread of its own ([`crate::drawing`]),
//! and after each `FrameEnd` it applied sends `Presented{frame}` (unless `--no-present`). Its JSON gains `composite` (the
//! model's picture) and `presented` (the count sent); `egress` is `passthrough` for a layout
//! epoch. A broken display rule ends it with an error naming the rule.
//!
//! A passthrough probe sends `Received{frame}` as each `FrameEnd` arrives,
//! before it applies it (unless `--no-received`), and counts the display stream's messages since
//! its `Epoch` (`display_seq`). Timed by the first frame: `--drop-at-ms` drops the connection
//! without `Close` and resumes after `--drop-for-ms`, with its `display_seq` (none with
//! `--drop-fresh`), continuing its picture over passthrough or following V; `--hide-at-ms`,
//! `--away-at-ms` and `--show-at-ms` send `Visibility`, and the probe keeps applying and
//! presenting, as a hidden page does; `--lost-at-ms` sends `Lost`. The JSON gains `received`,
//! `display_seq`, `egresses` (the egresses the picture came over, in order), `resumed` and
//! `visibility`.
//!
//! `display_seq` counts a passthrough stream across its `Epoch`s (a
//! later `Epoch` adds one, but for the first after a `Lost`, which is 1 again; a `VideoConfig` or a
//! fresh start makes it 0); after a V picture an
//! `Epoch` then a `Layout` make the probe compose passthrough again, with `Received` and
//! `Presented` for the new stream; and the JSON gains `egress_ms`, for each of `egresses` the ms
//! since the first frame at which its first picture came.
//!
//! `--pointer X,Y,BUTTONS,SEQ,VIA` sends numbered `Pointer`s once the first
//! frame has come, `--pointer-gap-ms` apart, each on the stream or as a datagram (WebTransport
//! only, refused before connecting over WSS); `--raw-datagram HEX` sends bytes as one datagram;
//! `--expect-close CODE` succeeds only if the server closes the connection with CODE, and the
//! JSON gains `close_code`. `--audio` sends `audio: "opus"` with `Open`; `--drop-audio-every N`
//! discards every N-th channel-7 datagram first, as a lossy link would; `--audio-delay MS` sends
//! one `AudioDelay` after the first `OpusFrame`; and the JSON gains `audio` ([`crate::sound`]).
//!
//! `--scale` sends `Open.scale`; `--resize WxH@S` sends `Resize`s once the
//! first frame has come, after the pointers and before the typing, `--resize-gap-ms` apart, or
//! with `--resize-wait` each once the one before has been shown (or 10 s after it), the hold then
//! counting from the last one's showing. The JSON gains `sizes`, each change of the desktop's size
//! (a `Layout`, or a `VideoConfig`'s picture) with when it came, and `resizes`, each `Resize` sent
//! and when it was first shown: the first `FrameEnd` after a `Layout` of its size, or the first
//! `VideoFrame` of a stream of its size.
//!
//! `--attend X,Y,MS` sends a `Pointer` that doesn't move every MS ms through the
//! hold, as a person at the controls gives the edge input ([`Attend`]).
//!
//! `--video-received` sends `VideoReceived{frame, at_us}` for each `VideoFrame` as it
//! arrives, on the probe's own clock, as a page does, and says so in its `Hello`
//! (`Hello.video_received`, which `main` sets for the process); `--link-kbps N` reads the display and video
//! channels at no more than N kbit/s, as a link of that rate carries them (a message has arrived
//! once the link would have carried it), so the connection's buffers fill and back up to the
//! server; `--link-lifts-ms MS` lifts that limit MS after the first frame. The JSON gains
//! `video_received` (the count sent), `link_kbps`, and `arrivals_ms`, each `VideoFrame`'s arrival
//! in ms since the first frame, and `key_frames`, each key frame's `at_ms` (the same) and `bytes`. The link carries the picture's frames as they are read, so the
//! chunks of a message the server cuts up (WSS) count before the message is whole.
//!
//! `--ping-every-ms MS` sends a `Ping` every MS ms from
//! the first frame on, and the JSON gains `pongs_ms`, each answered one's `[sent, round trip]` in
//! ms (sent since the first frame): how long a control message waits behind the picture; and
//! `--key-every-ms MS` goes `away` and back to `visible` every MS ms, which brings a V slot a key
//! frame, a large access unit (`keys_asked` counts them).
//!
//! Edge-restart survival: `--resume-on-loss` resumes a connection the server lost during the hold
//! (its edge was killed) as a page does, trying again until another edge answers, and the JSON's
//! `losses` lists each, with how long its resume took and its picture's start (its first key
//! frame, its first `Epoch`).

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use salsa_proto::audio::AudioMessage;
use salsa_proto::channel::DISPLAY;
use salsa_proto::clipboard::ClipboardMessage;
use salsa_proto::control::{AudioCodec, AuthAnswer, ControlMessage, Egress, Open};
use salsa_proto::cursor::CursorMessage;
use salsa_proto::display::DisplayMessage;
use salsa_proto::feedback::{FeedbackMessage, Visibility};
use salsa_proto::input::{InputMessage, Pointer};
use salsa_proto::video::VideoMessage;
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::client::{Client, Event, Transport};
use crate::drawing::Drawing;
use crate::ticket::Launch;

/// How long `Opened` or `Error` may take after `Open`.
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);
/// How long the first `FrameEnd` or `VideoFrame`, or `Closed`, may take after `Opened`.
const FRAME_TIMEOUT: Duration = Duration::from_secs(10);
/// How long `Closed` may take after `Close`.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
/// How often a wait against a [`Deadline`] looks at the clock: a pause shows as a late look.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// A look this late means this process didn't run around it.
const PAUSED_PAST: Duration = Duration::from_secs(1);

/// A limit on the server's answer that a pause of this process doesn't spend.
///
/// The reference machine's host stops the whole VM for about 15 s, and the machine's clock counts
/// the stop: the server and its adapter stop too,
/// and `OPEN_TIMEOUT` ran out in one with the session about to open, so the check failed as
/// "neither Opened nor Error". A wait looks at least every [`LOOK_EVERY`], and a look over
/// [`PAUSED_PAST`] late was paused: the deadline moves on by its lateness, as the adapter's VNC
/// handshake (`rfb.rs`'s `Deadline`) and the page (`liveness.ts`) count a pause as no one's
/// silence.
struct Deadline {
    at: Instant,
}

impl Deadline {
    fn after(timeout: Duration) -> Self {
        Self {
            at: Instant::now() + timeout,
        }
    }

    fn passed(&self) -> bool {
        Instant::now() >= self.at
    }

    /// When a wait begun at `now` next looks: at the deadline, or [`LOOK_EVERY`] on if sooner.
    fn look(&self, now: Instant) -> Instant {
        self.at.min(now + LOOK_EVERY)
    }

    /// A look due at `due` came at `now`: the lateness, if over [`PAUSED_PAST`], which the
    /// deadline moves on by.
    fn looked(&mut self, due: Instant, now: Instant) -> Option<Duration> {
        let late = now.saturating_duration_since(due);
        if late < PAUSED_PAST {
            return None;
        }
        self.at += late;
        Some(late)
    }
}

/// Return's keysym.
pub const RETURN: u32 = 0xFF0D;
/// Left Shift's keysym (Shift_L).
pub const SHIFT_KEYSYM: u32 = 0xFFE1;
/// A received `Text` longer than this is reported by its size and hash alone.
const REPORTED_TEXT_BYTES: usize = 1024;
/// Return's and Left Shift's set-1 scancodes.
pub const RETURN_SCANCODE: u16 = 0x1C;
pub const SHIFT_SCANCODE: u16 = 0x2A;

pub struct Options {
    pub url: String,
    pub insecure: bool,
    pub target: String,
    pub hold_ms: u64,
    pub type_text: Option<String>,
    /// `--type-at-ms N`: the keys go N ms after the first frame, not as the session opens.
    pub type_at_ms: Option<u64>,
    pub session_file: Option<PathBuf>,
    pub expect_error: Option<String>,
    /// `Open.egress`, if any.
    pub egress: Option<Egress>,
    /// `--scancodes`: type as set-1 scancodes, for an rdp target.
    pub scancodes: bool,
    /// `--size`: `Open.size`.
    pub size: Option<[u16; 2]>,
    /// `--keyboard`: `Open.keyboard`, sent as it is.
    pub keyboard: Option<String>,
    /// `--sync`: `Sync`s, sent in order once the session is open, before
    /// `clipboard_send` and `type_text`.
    pub syncs: Vec<u8>,
    /// `--with-shift`: with `type_text` as keysyms, Left Shift is held around each
    /// character that needs Shift on a US layout.
    pub with_shift: bool,
    /// `--codes-of TEXT` (the VNC keyboard extensions): `type_text`'s keysyms carry the US
    /// scancodes of TEXT's characters ([`keysyms_with_codes`]).
    pub codes_of: Option<String>,
    /// `--clipboard-send`: a clipboard `Text`, sent once
    /// the session is open and before `type_text`'s keys.
    pub clipboard_send: Option<String>,
    /// `--clipboard-send-html` (the rich clipboard): the clipboard goes as a `Rich` with this
    /// HTML.
    pub clipboard_send_html: Option<String>,
    /// `--until-clipboard N`: the hold ends once N `Text`s have arrived.
    pub until_clipboard: Option<u64>,
    /// `--end-file FILE`: the hold ends once FILE exists, looked for every [`END_FILE_POLL`].
    pub end_file: Option<PathBuf>,
    /// `--no-present`: a passthrough probe sends no `Presented`.
    pub no_present: bool,
    /// `--no-received`: a passthrough probe sends no `Received`.
    pub no_received: bool,
    /// `--present-delay-ms`: each `Presented` goes this long after its frame is applied.
    pub present_delay: Duration,
    /// `--drop-at-ms`: drop the connection and resume.
    pub drop: Option<Drop>,
    /// `--resume-on-loss` (edge-restart survival): a connection the server lost during the hold
    /// is resumed as a page does, again every [`RESUME_EVERY`] for up to [`RESUME_FOR`].
    pub resume_on_loss: bool,
    /// `--hide-at-ms`, `--away-at-ms`, `--show-at-ms` and `--lost-at-ms`.
    pub hide_at_ms: Option<u64>,
    pub away_at_ms: Option<u64>,
    pub show_at_ms: Option<u64>,
    pub lost_at_ms: Option<u64>,
    /// `--pointer`: numbered `Pointer`s, sent in order once the first frame has come,
    /// before `type_text`'s keys, `pointer_gap` apart.
    pub pointers: Vec<PointerStep>,
    /// `--pointer-gap-ms`.
    pub pointer_gap: Duration,
    /// `--raw-datagram`: bytes sent as one datagram each, after the pointers.
    pub raw_datagrams: Vec<Vec<u8>>,
    /// `--expect-close`: the probe succeeds only if the server closes with this code.
    pub expect_close: Option<u16>,
    /// `--audio`: `Open.audio`.
    pub audio: bool,
    /// `--drop-audio-every N`: every N-th channel-7 datagram is discarded, first; 0 none.
    pub drop_audio_every: u64,
    /// `--audio-delay MS`: one `AudioDelay`, after the first `OpusFrame`.
    pub audio_delay: Option<u16>,
    /// `--scale`: `Open.scale`.
    pub scale: Option<u16>,
    /// `--resize`: `Resize`s, sent in order once the first frame has come, after the
    /// pointers and before `type_text`'s keys.
    pub resizes: Vec<ResizeStep>,
    /// `--resize-gap-ms`.
    pub resize_gap: Duration,
    /// `--resize-wait`: each `Resize` after the one before was shown, or [`RESIZE_WAIT`].
    pub resize_wait: bool,
    /// `--attend X,Y,MS`: a person at the controls through the hold.
    pub attend: Option<Attend>,
    /// `--video-received`: a `VideoReceived` for each `VideoFrame` as it arrives.
    pub video_received: bool,
    /// `--link-kbps N`: what the server sends is read at no more than N kbit/s.
    pub link_kbps: Option<u64>,
    /// `--link-lifts-ms MS`: from MS after the first frame, it is read as it comes.
    pub link_lifts: Option<Duration>,
    /// `--ping-every-ms MS`: a `Ping` every MS ms from the first frame on, each one's round trip
    /// noted.
    pub ping_every: Option<Duration>,
    /// `--key-every-ms MS`: every MS ms from the first frame on, `Visibility` `away` then
    /// `visible`, which brings a V slot a key frame: a large access unit, often.
    pub key_every: Option<Duration>,
    /// `--answers`: a sign-in round's answers, round by round, as `probe term`'s.
    pub answers: Vec<Vec<String>>,
    /// `--prompts-out`: one JSON line per control message from Open to its outcome.
    pub prompts_out: Option<PathBuf>,
}

/// How often a hold looks for `--end-file`'s file.
const END_FILE_POLL: Duration = Duration::from_millis(20);

/// How long `--resize-wait` waits for a `Resize` to be shown before it sends the next.
pub const RESIZE_WAIT: Duration = Duration::from_secs(10);

/// One `--resize WxH@S`: a `Resize` as the wire takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResizeStep {
    pub width: u16,
    pub height: u16,
    pub scale: u16,
}

impl std::str::FromStr for ResizeStep {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let bad = || format!("{s:?} isn't WxH@S");
        let (size, scale) = s.split_once('@').ok_or_else(bad)?;
        let (w, h) = size.split_once('x').ok_or_else(bad)?;
        let num = |v: &str| v.parse::<u16>().map_err(|_| bad());
        Ok(Self {
            width: num(w)?,
            height: num(h)?,
            scale: num(scale)?,
        })
    }
}

/// A `Resize` the probe sent, and when it was first shown.
struct Resized {
    step: ResizeStep,
    sent: Instant,
    shown: Option<Instant>,
}

/// One `--pointer X,Y,BUTTONS,SEQ,VIA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointerStep {
    pub pointer: Pointer,
    /// Sent as a datagram rather than on the stream.
    pub datagram: bool,
}

impl std::str::FromStr for PointerStep {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let parts: Vec<&str> = s.split(',').collect();
        let [x, y, buttons, seq, via] = parts[..] else {
            return Err(format!("{s:?} isn't X,Y,BUTTONS,SEQ,VIA"));
        };
        let num = |v: &str| v.parse::<u64>().map_err(|e| format!("{v:?}: {e}"));
        let datagram = match via {
            "stream" => false,
            "datagram" => true,
            other => return Err(format!("VIA {other:?} isn't stream or datagram")),
        };
        Ok(Self {
            pointer: Pointer {
                x: u16::try_from(num(x)?).map_err(|e| e.to_string())?,
                y: u16::try_from(num(y)?).map_err(|e| e.to_string())?,
                buttons: u8::try_from(num(buttons)?).map_err(|e| e.to_string())?,
                wheel: None,
                seq: Some(num(seq)?),
                relative: None,
            },
            datagram,
        })
    }
}

/// `--attend X,Y,MS`: through the hold, a `Pointer` to X,Y (no button) every
/// MS ms, as a person at the controls gives the edge input while a check's `xdotool` makes what
/// they would see. The edge sends `salsa encode` the native rung's pictures unpaced for 250 ms
/// after a person's input, so a measure of what a person
/// at the keys waits for (T2v's gateway share) holds this. A pointer that doesn't move makes no
/// change on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attend {
    pub x: u16,
    pub y: u16,
    pub every: Duration,
}

impl std::str::FromStr for Attend {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let bad = || format!("{s:?} isn't X,Y,MS");
        let parts: Vec<&str> = s.split(',').collect();
        let [x, y, ms] = parts[..] else {
            return Err(bad());
        };
        let ms: u64 = ms.parse().map_err(|_| bad())?;
        if ms == 0 {
            return Err(format!("{s:?}: MS is at least 1"));
        }
        Ok(Self {
            x: x.parse().map_err(|_| bad())?,
            y: y.parse().map_err(|_| bad())?,
            every: Duration::from_millis(ms),
        })
    }
}

/// `--drop-at-ms N [--drop-for-ms M] [--drop-fresh]`.
#[derive(Debug, Clone, Copy)]
pub struct Drop {
    /// When, after the first frame.
    pub at_ms: u64,
    /// How long the connection stays dropped.
    pub for_ms: u64,
    /// Resume without `display_seq`.
    pub fresh: bool,
}

/// What the probe does at a time after the first frame.
#[derive(Debug, Clone, Copy)]
enum Act {
    Drop(Drop),
    Show(Visibility),
    Lost,
    Type,
}

impl Options {
    /// The timed acts, in order.
    fn acts(&self) -> Vec<(u64, Act)> {
        let mut acts: Vec<(u64, Act)> = [
            self.drop.map(|d| (d.at_ms, Act::Drop(d))),
            self.hide_at_ms.map(|t| (t, Act::Show(Visibility::Hidden))),
            self.away_at_ms.map(|t| (t, Act::Show(Visibility::Away))),
            self.show_at_ms.map(|t| (t, Act::Show(Visibility::Visible))),
            self.lost_at_ms.map(|t| (t, Act::Lost)),
            self.type_at_ms.map(|t| (t, Act::Type)),
        ]
        .into_iter()
        .flatten()
        .collect();
        acts.sort_by_key(|(t, _)| *t);
        acts
    }
}

/// The set-1 scancode a character types on a US layout, and whether it needs Shift:
/// letters, digits, space and `` -=[];',./\` ``, shifted or not.
pub fn scancode(c: char) -> Option<(u16, bool)> {
    const ROWS: [(&str, &str, u16); 4] = [
        ("1234567890-=", "!@#$%^&*()_+", 0x02),
        ("qwertyuiop[]", "QWERTYUIOP{}", 0x10),
        ("asdfghjkl;'`", "ASDFGHJKL:\"~", 0x1E),
        ("zxcvbnm,./", "ZXCVBNM<>?", 0x2C),
    ];
    match c {
        ' ' => return Some((0x39, false)),
        '\\' => return Some((0x2B, false)),
        '|' => return Some((0x2B, true)),
        _ => {}
    }
    for (plain, shifted, first) in ROWS {
        for (shift, keys) in [(false, plain), (true, shifted)] {
            if let Some(i) = keys.chars().position(|k| k == c) {
                return Some((first + i as u16, shift));
            }
        }
    }
    None
}

/// The `Scancode`s that type `text` and Return, with Left Shift around shifted characters.
pub fn scancodes(text: &str) -> Result<Vec<(u16, bool)>> {
    let mut keys = Vec::new();
    for c in text.chars() {
        let Some((code, shift)) = scancode(c) else {
            bail!("--scancodes can't type {c:?}");
        };
        if shift {
            keys.push((SHIFT_SCANCODE, true));
        }
        keys.extend([(code, true), (code, false)]);
        if shift {
            keys.push((SHIFT_SCANCODE, false));
        }
    }
    keys.extend([(RETURN_SCANCODE, true), (RETURN_SCANCODE, false)]);
    Ok(keys)
}

/// The keysym a character types: Latin-1's printable characters are themselves,
/// and any other code point is 0x01000000 plus it.
pub fn keysym(c: char) -> u32 {
    match u32::from(c) {
        n @ (0x20..=0x7E | 0xA0..=0xFF) => n,
        n => 0x0100_0000 + n,
    }
}

/// The `KeySym`s that type `text` and Return. With `with_shift`, Left Shift is
/// pressed around each character that needs Shift on a US layout.
pub fn keysyms(text: &str, with_shift: bool) -> Vec<(u32, bool)> {
    let mut keys = Vec::new();
    for c in text.chars() {
        let shift = with_shift && scancode(c).is_some_and(|(_, shift)| shift);
        if shift {
            keys.push((SHIFT_KEYSYM, true));
        }
        keys.extend([(keysym(c), true), (keysym(c), false)]);
        if shift {
            keys.push((SHIFT_KEYSYM, false));
        }
    }
    keys.extend([(RETURN, true), (RETURN, false)]);
    keys
}

/// The `KeySym`s that type `text` and Return, each with the US scancode of `codes_of`'s character
/// at its place (Return's with its own): the keys a page on another layout sends, whose
/// `KeyboardEvent.key` and `code` differ (`a` on the key a US layout calls `q`, on AZERTY).
pub fn keysyms_with_codes(text: &str, codes_of: &str) -> Result<Vec<(u32, bool, u16)>> {
    if text.chars().count() != codes_of.chars().count() {
        bail!("--codes-of must have --type's length");
    }
    let mut keys = Vec::new();
    for (c, d) in text.chars().zip(codes_of.chars()) {
        let Some((code, false)) = scancode(d) else {
            bail!("--codes-of has no unshifted key for {d:?}");
        };
        keys.extend([(keysym(c), true, code), (keysym(c), false, code)]);
    }
    keys.extend([
        (RETURN, true, RETURN_SCANCODE),
        (RETURN, false, RETURN_SCANCODE),
    ]);
    Ok(keys)
}

/// What the probe saw.
#[derive(Default)]
struct Seen {
    session_id: Option<String>,
    first_frame_ms: Option<f64>,
    first_frame_at: Option<Instant>,
    frames: u64,
    epochs: u64,
    display_bytes: u64,
    surface: Option<(u16, u16)>,
    cursor_shapes: u64,
    notices: Vec<Value>,
    /// Each clipboard `Text` received: `{"text", "bytes", "sha256", "t_ms"}`.
    clipboard: Vec<Value>,
    closed: Option<String>,
    error: Option<String>,
    /// A refused `Open`'s message (SWP §7a): `presented …`, `legacy`, `drawing`, `waiting` or an RDS
    /// broker's redirect's word (`unlisted_session_host`, …).
    error_message: Option<String>,
    /// Which channel the picture came on: `v` (17) or `rects` (16).
    egress: Option<&'static str>,
    /// The last `VideoConfig`'s codec, picture and colour.
    codec: Option<String>,
    color: Option<&'static str>,
    picture: Option<(u16, u16)>,
    keyframes: u64,
    refines: u64,
    /// Video rules 1–3: the next `VideoFrame` must be a key frame, and the last frame's number.
    awaits_key: bool,
    /// `Still`s received, and whether the last video message was one (rule 5: a
    /// `VideoFrame` needs a new `VideoConfig` after it); whether the probe asked for stills alone
    /// (rule 6); and the `count` of each `Watchers`, in order.
    stills: u64,
    after_still: bool,
    stills_egress: bool,
    watchers: Vec<u64>,
    last_video_frame: u64,
    /// A passthrough probe's composite: `salsa frame`'s model, on a thread of its own.
    model: Option<Drawing>,
    /// Whether the epoch is a layout epoch: an `Epoch` then a `Layout`.
    layout: bool,
    /// `Presented`s sent, and whether to send them; with a delay, those waiting, and when each
    /// is due.
    presented: u64,
    present: bool,
    present_delay: Duration,
    presents: std::collections::VecDeque<(Instant, u64)>,
    /// `Received`s sent, and whether to send them.
    received: u64,
    receive: bool,
    /// The passthrough stream's messages since its first `Epoch`: a later
    /// `Epoch` is one more, and V (a `VideoConfig`) or a fresh start makes it 0.
    display_seq: u64,
    /// `Lost` was sent since the last `Epoch`: the stream starts again at the next one, as its
    /// message 1 (a lean primary's).
    restarts: bool,
    /// The egresses the picture came over, in order, and when each one's first picture came, in
    /// ms since the first frame.
    egresses: Vec<&'static str>,
    egress_ms: Vec<f64>,
    /// The resume after `--drop-at-ms`: `{"egress", "display_seq", "error", "ms"}`.
    resumed: Option<Value>,
    /// Each connection lost and resumed (`--resume-on-loss`): `{"lost", "ms", "tries",
    /// "first_key_ms", "first_epoch_ms", "first_frame_ms"}`, the loss's cause, and the ms from it
    /// to `Resumed`, to the first key frame and the first `Epoch` after it (where the picture
    /// started again: over V, or over rects or passthrough), and to the first picture drawn.
    losses: Vec<Value>,
    /// When the last loss happened.
    lost_at: Option<Instant>,
    /// The last `Visibility` sent.
    visibility: Option<Visibility>,
    /// `--expect-close`: a close with a code ends the probe rather than failing it, and
    /// the code is noted.
    expect_close: Option<u16>,
    close_code: Option<u16>,
    /// Channel 7's frames.
    audio: crate::sound::Heard,
    /// `--audio-delay`'s, until it goes.
    audio_delay: Option<u16>,
    /// Each change of the desktop's size: its size, how it came (`layout` or `video`),
    /// and when.
    sizes: Vec<((u16, u16), &'static str, Instant)>,
    /// The `Resize`s sent.
    resizes: Vec<Resized>,
    /// `--video-received`: whether to send them, how many went, and each
    /// `VideoFrame`'s arrival.
    video_receive: bool,
    video_received: u64,
    /// The `Exact` parts that came (`SALSA_DEV_EXACT`): how many, their bytes and their pixels.
    exact_parts: (u64, u64, u64),
    arrivals: Vec<Instant>,
    /// Each key `VideoFrame`'s arrival and size in bytes.
    key_frames: Vec<(Instant, usize)>,
    /// `--link-kbps`: the link's rate, and when it is next free.
    link_kbps: Option<u64>,
    link_free: Option<Instant>,
    /// `--link-lifts-ms`: how long after the first frame the link stops limiting.
    link_lifts: Option<Duration>,
    /// The clock `VideoReceived.at_us` counts on.
    clock: Option<Instant>,
    /// `--ping-every-ms`: how often, when the next goes, the last nonce, the `Ping`s not yet
    /// answered, and each answered one's sending and round trip.
    ping_every: Option<Duration>,
    next_ping: Option<Instant>,
    ping_nonce: u64,
    pinged: std::collections::VecDeque<(u64, Instant)>,
    pongs: Vec<(Instant, Duration)>,
    /// `--key-every-ms`: how often, when next, and how many went.
    key_every: Option<Duration>,
    next_key: Option<Instant>,
    keys_asked: u64,
}

impl Seen {
    /// The probe's JSON line: what was seen, and how it came: the
    /// transport, and the channels that arrived on unidirectional streams (none over WSS).
    fn report(&self, client: &Client) -> Value {
        let mut report = self.json();
        let pongs = self.pongs.iter();
        let pongs = pongs.map(|&(sent, trip)| [self.since_first(sent), ms(trip)]);
        report["pongs_ms"] = json!(pongs.collect::<Vec<_>>());
        report["keys_asked"] = json!(self.keys_asked);
        report["losses"] = json!(self.losses);
        report["transport"] = json!(client.transport().as_str());
        report["bulk_streams"] = json!(client.bulk_streams());
        report
    }

    fn json(&self) -> Value {
        let (parts, bytes, area) = self.exact_parts;
        let exact = json!({"parts": parts, "bytes": bytes, "area": area});
        let mut report = json!({
            "session_id": self.session_id,
            "first_frame_ms": self.first_frame_ms,
            "frames": self.frames,
            "epochs": self.epochs,
            "display_bytes": self.display_bytes,
            "surface": self.surface.map(|(w, h)| [w, h]),
            "cursor_shapes": self.cursor_shapes,
            "notices": self.notices,
            "clipboard": self.clipboard,
            "closed": self.closed,
            "error": self.error,
            "error_message": self.error_message,
            "egress": self.egress,
            "codec": self.codec,
            "color": self.color,
            "picture": self.picture.map(|(w, h)| [w, h]),
            "keyframes": self.keyframes,
            "refines": self.refines,
            "stills": self.stills,
            "watchers": self.watchers,
            "composite": self.model.as_ref().map_or(Value::Null, Drawing::json),
            "presented": self.presented,
            "received": self.received,
            "display_seq": self.display_seq,
            "egresses": self.egresses,
            "egress_ms": self.egress_ms,
            "resumed": self.resumed,
            "visibility": self.visibility.map(Visibility::as_str),
            "close_code": self.close_code,
            "audio": self.audio.json(),
            "sizes": self.sizes.iter().map(|&((width, height), via, at)| json!({
                "width": width, "height": height, "via": via, "at_ms": self.since_first(at),
            })).collect::<Vec<_>>(),
            "video_received": self.video_received,
            "link_kbps": self.link_kbps,
            "arrivals_ms": self.arrivals.iter().map(|&t| self.since_first(t)).collect::<Vec<_>>(),
            "resizes": self.resizes.iter().map(|r| json!({
                "width": r.step.width,
                "height": r.step.height,
                "scale": r.step.scale,
                "sent_ms": self.since_first(r.sent),
                "shown_ms": r.shown.map(|t| self.since_first(t)),
            })).collect::<Vec<_>>(),
        });
        report["exact"] = exact;
        report["key_frames"] = (self.key_frames.iter())
            .map(|&(at, bytes)| json!({"at_ms": self.since_first(at), "bytes": bytes}))
            .collect();
        report
    }

    /// `--link-kbps`: waits until the link would have carried `len` more bytes, from when they
    /// were there to read or when it was next free, whichever is later.
    async fn carry(&mut self, len: usize) {
        let Some(kbps) = self.link_kbps else {
            return;
        };
        if let (Some(first), Some(lifts)) = (self.first_frame_at, self.link_lifts)
            && Instant::now() >= first + lifts
        {
            return;
        }
        let start = self
            .link_free
            .map_or(Instant::now(), |f| f.max(Instant::now()));
        let free = start + Duration::from_micros(len as u64 * 8 * 1000 / kbps);
        self.link_free = Some(free);
        tokio::time::sleep_until(free).await;
    }

    /// Milliseconds from the first frame to `at` (`at_ms`, `sent_ms` and `shown_ms`).
    fn since_first(&self, at: Instant) -> f64 {
        let first = self.first_frame_at.unwrap_or(at);
        if at >= first {
            ms(at - first)
        } else {
            -ms(first - at)
        }
    }

    /// The stream now comes at `size`, by `via`: a change of the desktop's size is
    /// noted.
    fn stream(&mut self, size: (u16, u16), via: &'static str) {
        if self.sizes.last().map(|(s, _, _)| *s) != Some(size) {
            self.sizes.push((size, via, Instant::now()));
        }
    }

    /// A picture of the stream's size came: each `Resize` of that size not shown yet is now.
    fn shown(&mut self) {
        // The stream's size now: the last change's.
        let Some(&((w, h), _, _)) = self.sizes.last() else {
            return;
        };
        let now = Instant::now();
        for r in &mut self.resizes {
            if r.shown.is_none() && (r.step.width, r.step.height) == (w, h) {
                r.shown = Some(now);
            }
        }
    }

    /// The last loss's `field` (`--resume-on-loss`): the ms from it to now, the first time.
    fn since_loss(&mut self, field: &str) {
        if let Some(at) = self.lost_at
            && let Some(loss) = self.losses.last_mut()
            && loss[field].is_null()
        {
            loss[field] = json!(ms(at.elapsed()));
        }
    }

    /// A picture arrived: the first one's time.
    fn picture_frame(&mut self, opened_at: Instant, egress: &'static str) {
        if self.frames == 0 {
            self.first_frame_ms = Some(ms(opened_at.elapsed()));
            self.first_frame_at = Some(Instant::now());
        }
        self.shown();
        self.since_loss("first_frame_ms");
        self.frames += 1;
        self.egress = Some(egress);
        if self.egresses.last() != Some(&egress) {
            self.egresses.push(egress);
            let first = self.first_frame_ms.unwrap_or(0.0);
            self.egress_ms
                .push(((ms(opened_at.elapsed()) - first) * 10.0).round() / 10.0);
        }
    }

    /// Counts a video message, checking video rules 1–3, 5 and 6; the error names the rule
    /// broken. Stills don't count as frames or egresses.
    fn video(&mut self, m: VideoMessage, len: usize, opened_at: Instant) -> Result<()> {
        self.display_bytes += len as u64;
        if self.stills_egress && !matches!(m, VideoMessage::Still(_)) {
            bail!(
                "bad video stream: rule 6: a {} on a stills attachment",
                m.name()
            );
        }
        match m {
            VideoMessage::Still(_) => {
                self.stills += 1;
                self.after_still = true;
            }
            // This tool's `Hello` says no `screen`.
            VideoMessage::Screen(_) => bail!("bad video stream: a Screen, never asked for"),
            VideoMessage::Exact(e) => {
                // Over a stream's picture alone, to a tool that said it takes them.
                if std::env::var_os("SALSA_DEV_EXACT").is_none()
                    || self.frames == 0
                    || self.after_still
                {
                    bail!(
                        "bad video stream: an Exact with no picture under it, or never asked for"
                    );
                }
                self.exact_parts.0 += 1;
                self.exact_parts.1 += e.data.len() as u64;
                self.exact_parts.2 += u64::from(e.width) * u64::from(e.height);
                // Kept, each named for its place and the frame it came after: the newest of a
                // place is the page's picture there.
                if let Some(dir) = std::env::var_os("SALSA_DEV_EXACT").filter(|d| !d.is_empty()) {
                    let name = format!(
                        "{:06}-{}-{}-{}-{}.png",
                        self.exact_parts.0, e.x, e.y, e.width, e.height
                    );
                    std::fs::write(std::path::Path::new(&dir).join(name), &e.data)?;
                }
            }
            VideoMessage::VideoConfig(c) => {
                self.after_still = false;
                self.epochs += 1;
                // The slot went to V: its passthrough stream, if it had one, is over.
                self.display_seq = 0;
                self.surface = Some((c.width, c.height));
                self.picture = Some((c.picture_width, c.picture_height));
                self.stream((c.picture_width, c.picture_height), "video");
                self.codec = Some(c.codec);
                self.color = Some(c.color.as_str());
                self.awaits_key = true;
            }
            VideoMessage::VideoFrame(f) => {
                if self.after_still {
                    bail!(
                        "bad video stream: rule 5: frame {} after a Still, before a VideoConfig",
                        f.frame
                    );
                }
                if self.codec.is_none() {
                    bail!("bad video stream: rule 1: a VideoFrame before any VideoConfig");
                }
                if self.awaits_key && !f.key {
                    bail!(
                        "bad video stream: rule 2: frame {} after a VideoConfig isn't a key frame",
                        f.frame
                    );
                }
                if f.frame <= self.last_video_frame {
                    bail!(
                        "bad video stream: rule 3: frame {} after {}",
                        f.frame,
                        self.last_video_frame
                    );
                }
                self.awaits_key = false;
                self.last_video_frame = f.frame;
                if f.key {
                    self.since_loss("first_key_ms");
                }
                self.keyframes += u64::from(f.key);
                self.refines += u64::from(f.refine);
                self.picture_frame(opened_at, "v");
            }
        }
        Ok(())
    }
}

pub(crate) fn ms(d: Duration) -> f64 {
    (d.as_secs_f64() * 10_000.0).round() / 10.0
}

/// Runs the probe: its JSON line, and whether it succeeded.
pub async fn probe(o: &Options) -> Result<(Value, bool)> {
    let datagrams = o.pointers.iter().any(|p| p.datagram) || !o.raw_datagrams.is_empty();
    if datagrams && crate::client::process_transport() != Transport::Webtransport {
        bail!("a datagram step needs --transport webtransport");
    }
    let mut client = Client::attach(&o.url, o.insecure, &Launch::Open(o.target.clone())).await?;
    client
        .send(&ControlMessage::Open(Open {
            video: Some(salsa_proto::video::VideoCodecs::ALL),
            target: o.target.clone(),
            egress: o.egress,
            size: o.size,
            keyboard: o.keyboard.clone(),
            audio: o.audio.then_some(AudioCodec::Opus),
            scale: o.scale,
            ..Open::default()
        }))
        .await?;
    if let Some(link) = client.webtransport() {
        link.drop_audio_every(o.drop_audio_every);
    }
    let opened_at = Instant::now();
    let mut seen = Seen {
        expect_close: o.expect_close,
        audio_delay: o.audio_delay,
        stills_egress: o.egress == Some(Egress::Stills),
        ..Seen::default()
    };
    seen.audio.asked = o.audio;
    seen.video_receive = o.video_received;
    seen.link_kbps = o.link_kbps;
    seen.link_lifts = o.link_lifts;
    seen.ping_every = o.ping_every;
    seen.key_every = o.key_every;
    if o.egress == Some(Egress::Passthrough) {
        seen.model = Some(Drawing::default());
        seen.present = !o.no_present;
        seen.receive = !o.no_received;
        seen.present_delay = o.present_delay;
    }
    let viewer_id;
    // Opened or Error, after the sign-in rounds a prompt target asks, each answered from
    // `answers` while they last. An unanswered round waits for the gateway's `auth_timeout`.
    let mut trace =
        crate::term::Trace::new(o.prompts_out.as_deref()).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let mut answers = o.answers.iter();
    let mut deadline = Deadline::after(OPEN_TIMEOUT);
    let opened = loop {
        let message = next_by(&mut client, &mut deadline, opened_at, &mut seen, never).await?;
        let Some(ControlMessage::AuthPrompt(prompt)) = message else {
            break message;
        };
        trace.line(json!({
            "type": "AuthPrompt",
            "round": prompt.round,
            "name": prompt.name,
            "instruction": prompt.instruction,
            "prompts": prompt.prompts,
            "echo": prompt.echo,
        }));
        match answers.next() {
            Some(round) => {
                client
                    .send(&ControlMessage::AuthAnswer(AuthAnswer {
                        round: prompt.round,
                        answers: round.clone().into(),
                    }))
                    .await?;
                trace.line(
                    json!({"type": "AuthAnswer", "round": prompt.round, "answers": round.len()}),
                );
                deadline = Deadline::after(OPEN_TIMEOUT);
            }
            // `[ssh] prompt_timeout_s` is at most 600 s.
            None => deadline = Deadline::after(OPEN_TIMEOUT + Duration::from_secs(600)),
        }
    };
    match opened {
        Some(ControlMessage::Error { code, message }) => {
            trace.line(json!({"type": "Error", "code": code}));
            let ok = o.expect_error.as_deref() == Some(code.as_str());
            seen.error = Some(code);
            seen.error_message = message;
            return Ok((seen.report(&client), ok));
        }
        Some(ControlMessage::Opened {
            session_id,
            channel,
            viewer_id: viewer,
        }) => {
            viewer_id = viewer;
            trace.line(json!({"type": "Opened"}));
            if channel != DISPLAY {
                bail!("Opened on channel {channel}, not a desktop's {DISPLAY}");
            }
            seen.session_id = Some(session_id);
        }
        Some(other) => bail!("unexpected {} before Opened", other.name()),
        None => bail!("neither Opened nor Error within {OPEN_TIMEOUT:?} of Open"),
    }
    // The session is open: the lock states go first, then the clipboard's text, before
    // any key.
    for &locks in &o.syncs {
        client.send_input(&InputMessage::Sync { locks }).await?;
    }
    if o.clipboard_send_html.is_some() {
        client
            .send_clipboard(&ClipboardMessage::Rich {
                text: o.clipboard_send.clone(),
                html: o.clipboard_send_html.clone(),
                png: None,
            })
            .await?;
    } else if let Some(text) = &o.clipboard_send {
        client
            .send_clipboard(&ClipboardMessage::Text { text: text.clone() })
            .await?;
    }
    let mut deadline = Deadline::after(FRAME_TIMEOUT);
    while seen.frames == 0 && seen.closed.is_none() {
        if deadline.passed() {
            bail!("neither a frame nor Closed within {FRAME_TIMEOUT:?} of Opened");
        }
        // As soon as a frame comes: the typing waits for nothing else.
        let framed = |seen: &Seen| seen.frames > 0;
        if let Some(m) = next_by(&mut client, &mut deadline, opened_at, &mut seen, framed).await? {
            bail!("unexpected {} after Opened", m.name());
        }
    }
    // Usable: open, and its first frame came.
    if let (Some(file), Some(session_id), true) =
        (&o.session_file, &seen.session_id, seen.frames > 0)
    {
        std::fs::write(file, json!({"session_id": session_id}).to_string())
            .with_context(|| format!("writing {}", file.display()))?;
    }
    // The numbered Pointers, then the raw datagrams.
    for (i, step) in o.pointers.iter().enumerate() {
        if seen.closed.is_some() {
            break;
        }
        if i > 0 {
            let gap = Instant::now() + o.pointer_gap;
            if let Some(m) = next(&mut client, gap, opened_at, &mut seen, never).await? {
                bail!("unexpected {} between pointers", m.name());
            }
        }
        let message = InputMessage::Pointer(step.pointer);
        if step.datagram {
            client.send_input_datagram(&message)?;
        } else {
            client.send_input(&message).await?;
        }
    }
    for bytes in &o.raw_datagrams {
        if seen.closed.is_none() {
            client.send_datagram(bytes.clone())?;
        }
    }
    // The Resizes, a gap apart or each once the one before was shown.
    for (i, &step) in o.resizes.iter().enumerate() {
        if seen.closed.is_some() {
            break;
        }
        if i > 0 {
            wait_resize(o, &mut client, opened_at, &mut seen).await?;
        }
        client
            .send_input(&InputMessage::Resize {
                width: step.width,
                height: step.height,
                scale: step.scale,
            })
            .await?;
        seen.resizes.push(Resized {
            step,
            sent: Instant::now(),
            shown: None,
        });
    }
    if o.resize_wait && !o.resizes.is_empty() && seen.closed.is_none() {
        wait_resize(o, &mut client, opened_at, &mut seen).await?;
    }
    if seen.closed.is_none()
        && o.type_at_ms.is_none()
        && let Some(text) = &o.type_text
    {
        type_keys(&mut client, o, text).await?;
    }
    let hold = Instant::now() + Duration::from_millis(o.hold_ms);
    // `--until-clipboard N`: N `Text`s have arrived. Never, without the flag. A resume refused
    // ends the hold too: the session isn't this connection's.
    let enough = |seen: &Seen| {
        o.until_clipboard
            .is_some_and(|n| seen.clipboard.len() as u64 >= n)
            || seen.resumed.as_ref().is_some_and(|r| !r["error"].is_null())
    };
    // The timed acts run from the first frame.
    let first_frame =
        opened_at + Duration::from_secs_f64(seen.first_frame_ms.unwrap_or(0.0) / 1000.0);
    // `--end-file`: the check that runs the probe has what it needs of the session.
    let ended = || o.end_file.as_ref().is_some_and(|f| f.exists());
    let mut acts = o.acts().into_iter().peekable();
    // `--attend`: the next Pointer's time.
    let mut attend_at = o.attend.map(|_| Instant::now());
    while seen.closed.is_none() && Instant::now() < hold && !enough(&seen) && !ended() {
        if let (Some(a), Some(at)) = (o.attend, attend_at)
            && Instant::now() >= at
        {
            let pointer = Pointer {
                x: a.x,
                y: a.y,
                buttons: 0,
                wheel: None,
                seq: None,
                relative: None,
            };
            client.send_input(&InputMessage::Pointer(pointer)).await?;
            // From now, not from when it was due: after a pause, one Pointer and not a burst.
            attend_at = Some(Instant::now() + a.every);
            continue;
        }
        let due = acts
            .peek()
            .map(|(t, _)| first_frame + Duration::from_millis(*t));
        if let Some(due) = due
            && Instant::now() >= due
        {
            let (_, act) = acts.next().expect("peeked");
            client = act_now(act, client, o, &viewer_id, opened_at, &mut seen).await?;
            continue;
        }
        let mut until = due.map_or(hold, |d| d.min(hold));
        if o.end_file.is_some() {
            until = until.min(Instant::now() + END_FILE_POLL);
        }
        if let Some(at) = attend_at {
            until = until.min(at);
        }
        // On a slow link (`--link-kbps`) the next message is always there to read, and a wait looks
        // at its deadline only when none is: what is due here would wait for as long as it is so.
        let due_here = |seen: &Seen| enough(seen) || Instant::now() >= until;
        match next(&mut client, until, opened_at, &mut seen, due_here).await {
            Ok(Some(m)) => bail!("unexpected {} while holding", m.name()),
            Ok(None) => {}
            Err(lost) if o.resume_on_loss && seen.session_id.is_some() => {
                client = resume_after_loss(&format!("{lost:#}"), o, &viewer_id, &mut seen).await?;
            }
            Err(e) => return Err(e),
        }
    }
    if seen.resumed.as_ref().is_some_and(|r| !r["error"].is_null()) {
        // Nothing is attached: the session lingers on the server.
        return Ok((seen.report(&client), o.expect_error.is_none()));
    }
    if seen.closed.is_none() {
        settle(&mut client, &mut seen).await?;
        client.send(&ControlMessage::Close).await?;
        let mut deadline = Deadline::after(CLOSE_TIMEOUT);
        while seen.closed.is_none() && !deadline.passed() {
            if let Some(m) =
                next_by(&mut client, &mut deadline, opened_at, &mut seen, never).await?
            {
                bail!("unexpected {} after Close", m.name());
            }
        }
    }
    // The report's picture is that of everything that arrived.
    if let Some(model) = &mut seen.model {
        model.settle().await?;
    }
    // A session that opened when an error was expected fails the probe, and so does one that
    // didn't close with the code expected.
    let closed_as_expected = o.expect_close.is_none() || seen.close_code == o.expect_close;
    Ok((
        seen.report(&client),
        o.expect_error.is_none() && closed_as_expected,
    ))
}

/// Waits between two `--resize` steps: `--resize-gap-ms`, or with `--resize-wait` until
/// the last one sent was shown, at most [`RESIZE_WAIT`].
async fn wait_resize(
    o: &Options,
    client: &mut Client,
    opened_at: Instant,
    seen: &mut Seen,
) -> Result<()> {
    let shown = |seen: &Seen| seen.resizes.last().is_some_and(|r| r.shown.is_some());
    let m = if o.resize_wait {
        let until = Instant::now() + RESIZE_WAIT;
        next(client, until, opened_at, seen, shown).await?
    } else {
        let until = Instant::now() + o.resize_gap;
        next(client, until, opened_at, seen, never).await?
    };
    match m {
        Some(m) => bail!("unexpected {} between resizes", m.name()),
        None => Ok(()),
    }
}

/// `--type`'s keys: the pointer over the testenv's xterm, then the text as `o` says to send it.
async fn type_keys(client: &mut Client, o: &Options, text: &str) -> Result<()> {
    // Keys go to the window under the pointer: the testenv's xterm.
    let pointer = Pointer {
        x: 100,
        y: 100,
        buttons: 0,
        wheel: None,
        seq: None,
        relative: None,
    };
    client.send_input(&InputMessage::Pointer(pointer)).await?;
    if o.scancodes {
        for (code, down) in scancodes(text)? {
            client
                .send_input(&InputMessage::Scancode { code, down })
                .await?;
        }
    } else if let Some(codes_of) = &o.codes_of {
        for (keysym, down, code) in keysyms_with_codes(text, codes_of)? {
            client
                .send_input(&InputMessage::KeySym {
                    keysym,
                    down,
                    code: Some(code),
                })
                .await?;
        }
    } else {
        for (keysym, down) in keysyms(text, o.with_shift) {
            client
                .send_input(&InputMessage::KeySym {
                    keysym,
                    down,
                    code: None,
                })
                .await?;
        }
    }
    Ok(())
}

/// Does a timed act: the connection it leaves, a new one after a drop.
async fn act_now(
    act: Act,
    mut client: Client,
    o: &Options,
    viewer_id: &str,
    opened_at: Instant,
    seen: &mut Seen,
) -> Result<Client> {
    match act {
        Act::Show(state) => {
            client
                .send_feedback(&FeedbackMessage::Visibility { state })
                .await?;
            seen.visibility = Some(state);
            Ok(client)
        }
        Act::Lost => {
            client.send_feedback(&FeedbackMessage::Lost).await?;
            seen.restarts = true;
            Ok(client)
        }
        Act::Type => {
            if let Some(text) = &o.type_text {
                type_keys(&mut client, o, text).await?;
            }
            Ok(client)
        }
        Act::Drop(d) => drop_and_resume(d, client, o, viewer_id, opened_at, seen).await,
    }
}

/// Drops the connection without `Close`, waits, and resumes on a new one:
/// with the `display_seq` the probe holds, unless `fresh`. A passthrough answer continues the
/// picture; a V one is followed as V; an `Error` is noted, and nothing is attached.
async fn drop_and_resume(
    d: Drop,
    mut client: Client,
    o: &Options,
    viewer_id: &str,
    opened_at: Instant,
    seen: &mut Seen,
) -> Result<Client> {
    let session_id = seen.session_id.clone().context("no session to resume")?;
    let dropped_at = Instant::now();
    settle(&mut client, seen).await?;
    client.drop_connection();
    if d.fresh {
        // A page without its picture.
        seen.model = seen.model.take().map(|_| Drawing::default());
    }
    tokio::time::sleep(Duration::from_millis(d.for_ms)).await;
    let what = Launch::Resume {
        session: session_id.clone(),
        viewer: viewer_id.to_owned(),
    };
    let mut client = Client::attach(&o.url, o.insecure, &what).await?;
    let display_seq =
        (!d.fresh && seen.model.is_some() && seen.display_seq > 0).then_some(seen.display_seq);
    client
        .send(&ControlMessage::Resume {
            session_id,
            viewer_id: viewer_id.to_owned(),
            last_seq: 0,
            egress: o.egress,
            display_seq,
            audio: None,
            pack: None,
            video: Some(salsa_proto::video::VideoCodecs::ALL),
        })
        .await?;
    let mut deadline = Deadline::after(OPEN_TIMEOUT);
    let answer = next_by(&mut client, &mut deadline, opened_at, seen, never).await?;
    let ms = ms(dropped_at.elapsed());
    match answer {
        Some(ControlMessage::Resumed {
            display_seq: Some(n),
            ..
        }) => {
            if Some(n) != display_seq {
                bail!("Resumed.display_seq {n} isn't the Resume's {display_seq:?}");
            }
            seen.resumed =
                Some(json!({"egress": "passthrough", "display_seq": n, "error": null, "ms": ms}));
        }
        Some(ControlMessage::Resumed { .. }) => {
            // Everything starts again: a passthrough request without its stream gets V, and may
            // come back to passthrough at an `Epoch`; a lean one's comes back at an
            // `Epoch` at once, though `egress` says v here too:
            // `egresses` tells them apart. A fresh model composes it then.
            let egress = if o.egress == Some(Egress::Passthrough) {
                seen.model = Some(Drawing::default());
                "v"
            } else {
                o.egress.map_or("v", Egress::as_str)
            };
            seen.display_seq = 0;
            seen.resumed =
                Some(json!({"egress": egress, "display_seq": null, "error": null, "ms": ms}));
        }
        Some(ControlMessage::Error { code, .. }) => {
            seen.resumed =
                Some(json!({"egress": null, "display_seq": null, "error": code, "ms": ms}));
        }
        Some(other) => bail!("unexpected {} after Resume", other.name()),
        None => bail!("neither Resumed nor Error within {OPEN_TIMEOUT:?} of Resume"),
    }
    Ok(client)
}

/// `--resume-on-loss`: how often a page tries to resume a lost connection, and for how long.
pub const RESUME_EVERY: Duration = Duration::from_millis(200);
pub const RESUME_FOR: Duration = Duration::from_secs(30);

/// A connection the server lost (`lost` says how): resumed on a new one as a page does, again
/// every [`RESUME_EVERY`] while the server doesn't answer, for up to [`RESUME_FOR`]. The stream
/// starts again: a new attachment's (its video numbers too, as the client's do), V for a
/// passthrough page, which may return to passthrough at an `Epoch`.
async fn resume_after_loss(
    lost: &str,
    o: &Options,
    viewer_id: &str,
    seen: &mut Seen,
) -> Result<Client> {
    let session_id = seen.session_id.clone().context("no session to resume")?;
    let at = Instant::now();
    let what = Launch::Resume {
        session: session_id.clone(),
        viewer: viewer_id.to_owned(),
    };
    let mut tries = 0u32;
    loop {
        tries += 1;
        let attempt = async {
            let mut client = Client::attach(&o.url, o.insecure, &what).await?;
            client
                .send(&ControlMessage::Resume {
                    session_id: session_id.clone(),
                    viewer_id: viewer_id.to_owned(),
                    last_seq: 0,
                    egress: o.egress,
                    display_seq: None,
                    audio: None,
                    pack: None,
                    video: Some(salsa_proto::video::VideoCodecs::ALL),
                })
                .await?;
            loop {
                match tokio::time::timeout(OPEN_TIMEOUT, client.recv()).await {
                    Err(_) => bail!("neither Resumed nor Error within {OPEN_TIMEOUT:?} of Resume"),
                    Ok(Err(e)) => return Err(e).context("the server broke SWP"),
                    Ok(Ok(Event::Message(ControlMessage::Resumed { .. }))) => {
                        return Ok(Ok(client));
                    }
                    Ok(Ok(Event::Message(ControlMessage::Error { code, .. }))) => {
                        return Ok(Err(code));
                    }
                    Ok(Ok(Event::Message(ControlMessage::Ping { nonce }))) => {
                        client.send(&ControlMessage::Pong { nonce }).await?;
                    }
                    Ok(Ok(Event::Closed(code, reason))) => {
                        bail!("the server closed the connection ({code:?}, {reason:?})")
                    }
                    Ok(Ok(_)) => {}
                }
            }
        };
        match attempt.await {
            Ok(Ok(client)) => {
                seen.losses.push(json!({
                    "lost": lost, "ms": ms(at.elapsed()), "tries": tries, "first_key_ms": null,
                    "first_epoch_ms": null, "first_frame_ms": null,
                }));
                seen.lost_at = Some(at);
                // A new attachment: its stream starts again.
                seen.last_video_frame = 0;
                seen.display_seq = 0;
                if o.egress == Some(Egress::Passthrough) {
                    seen.model = Some(Drawing::default());
                }
                return Ok(client);
            }
            Ok(Err(code)) => bail!("the resume after a lost connection was refused: {code}"),
            Err(e) if at.elapsed() < RESUME_FOR => {
                eprintln!("salsa-dev: resuming after a lost connection: {e:#}");
                tokio::time::sleep(RESUME_EVERY).await;
            }
            Err(e) => bail!("no resume within {RESUME_FOR:?} of a lost connection: {e:#}"),
        }
    }
}

/// Never done: [`next`] reads until its deadline.
fn never(_: &Seen) -> bool {
    false
}

/// [`next`] against a [`Deadline`]: `None` once it passed, a pause of this process not counted.
async fn next_by(
    client: &mut Client,
    deadline: &mut Deadline,
    opened_at: Instant,
    seen: &mut Seen,
    done: impl Fn(&Seen) -> bool,
) -> Result<Option<ControlMessage>> {
    loop {
        let due = deadline.look(Instant::now());
        let message = next(client, due, opened_at, seen, &done).await?;
        if message.is_some() || seen.closed.is_some() || done(seen) {
            return Ok(message);
        }
        if let Some(late) = deadline.looked(due, Instant::now()) {
            eprintln!(
                "salsa-dev: a wait for the server looked {} ms late: this process was paused, \
                 and the pause isn't the server's time",
                late.as_millis()
            );
        } else if deadline.passed() {
            return Ok(None);
        }
    }
}

/// Frame `frame` is drawn: its `Presented`, now or after `--present-delay-ms`.
async fn drew(client: &mut Client, frame: u64, seen: &mut Seen) -> Result<()> {
    if !seen.present {
        return Ok(());
    }
    if seen.present_delay.is_zero() {
        client
            .send_feedback(&FeedbackMessage::Presented { frame })
            .await?;
        seen.presented += 1;
    } else {
        let due = Instant::now() + seen.present_delay;
        seen.presents.push_back((due, frame));
    }
    Ok(())
}

/// Waits for the picture of everything that arrived, and sends its frames' `Presented`s.
async fn settle(client: &mut Client, seen: &mut Seen) -> Result<()> {
    if let Some(model) = &mut seen.model {
        for frame in model.settle().await? {
            drew(client, frame, seen).await?;
        }
    }
    Ok(())
}

/// Reads until `deadline`, or until `done` holds: counts the desktop's messages, answers pings,
/// notes `Closed`, and returns any other control message. `None` at the deadline, once `done`
/// holds, or after `Closed`.
async fn next(
    client: &mut Client,
    deadline: Instant,
    opened_at: Instant,
    seen: &mut Seen,
    done: impl Fn(&Seen) -> bool,
) -> Result<Option<ControlMessage>> {
    loop {
        // The delayed presents that are due.
        while let Some(&(due, frame)) = seen.presents.front()
            && due <= Instant::now()
        {
            seen.presents.pop_front();
            client
                .send_feedback(&FeedbackMessage::Presented { frame })
                .await?;
            seen.presented += 1;
        }
        // `--ping-every-ms`, from the first frame on.
        if let (Some(every), Some(first)) = (seen.ping_every, seen.first_frame_at) {
            let due = *seen.next_ping.get_or_insert(first);
            if due <= Instant::now() {
                seen.ping_nonce += 1;
                let nonce = seen.ping_nonce;
                client.send(&ControlMessage::Ping { nonce }).await?;
                seen.pinged.push_back((nonce, Instant::now()));
                seen.next_ping = Some(due.max(Instant::now() - every) + every);
            }
        }
        // `--key-every-ms`, from the first frame on.
        if let (Some(every), Some(first)) = (seen.key_every, seen.first_frame_at) {
            let due = *seen.next_key.get_or_insert(first + every);
            if due <= Instant::now() {
                for state in [Visibility::Away, Visibility::Visible] {
                    client
                        .send_feedback(&FeedbackMessage::Visibility { state })
                        .await?;
                }
                seen.keys_asked += 1;
                seen.next_key = Some(due.max(Instant::now() - every) + every);
            }
        }
        if seen.closed.is_some() || done(seen) {
            return Ok(None);
        }
        let wake = seen
            .presents
            .front()
            .map(|&(due, _)| due)
            .into_iter()
            .chain(seen.next_ping)
            .chain(seen.next_key)
            .fold(deadline, Instant::min);
        let drawn = async {
            match &mut seen.model {
                Some(model) => model.next().await,
                None => std::future::pending().await,
            }
        };
        let event = tokio::select! {
            biased;
            frame = drawn => {
                drew(client, frame?, seen).await?;
                continue;
            }
            event = tokio::time::timeout_at(wake, client.recv()) => match event {
                Err(_) if wake < deadline => continue,
                Err(_) => return Ok(None),
                Ok(event) => event.context("the server broke SWP")?,
            },
        };
        // What the link carried of the picture before this event, chunks of a message not yet
        // whole included (`--link-kbps`).
        let carried = client.take_picture_read();
        seen.carry(carried as usize).await;
        match event {
            Event::Message(ControlMessage::Ping { nonce }) => {
                client.send(&ControlMessage::Pong { nonce }).await?;
            }
            Event::Message(ControlMessage::Pong { nonce }) => {
                while let Some((sent_nonce, sent)) = seen.pinged.pop_front() {
                    if sent_nonce == nonce {
                        seen.pongs.push((sent, sent.elapsed()));
                        break;
                    }
                }
            }
            Event::Message(ControlMessage::Closed(c)) => {
                seen.closed = Some(c.reason.as_str().to_owned());
            }
            // Others attaching to the session; counted, never a step's answer.
            Event::Message(ControlMessage::Watchers(w)) => seen.watchers.push(w.count),
            // What the session's files do, which the API shows a check.
            Event::Message(ControlMessage::Files(_)) => {}
            Event::Message(m) => return Ok(Some(m)),
            Event::Display(m, len) => {
                seen.display_bytes += len as u64;
                // Every message adds one, from 0: the stream's first
                // `Epoch` is message 1, and a later `Epoch` is one more; but the first after a
                // `Lost`, where the stream starts again, is message 1.
                if matches!(m, DisplayMessage::Epoch { .. }) && std::mem::take(&mut seen.restarts) {
                    seen.display_seq = 0;
                }
                seen.display_seq += 1;
                // Received goes as the FrameEnd arrives, before it is applied.
                if let DisplayMessage::FrameEnd { frame } = m
                    && seen.model.is_some()
                    && seen.receive
                {
                    client
                        .send_feedback(&FeedbackMessage::Received {
                            frame,
                            held_ms: None,
                        })
                        .await?;
                    seen.received += 1;
                }
                if let Some(model) = &seen.model {
                    model.apply(m.clone());
                }
                match m {
                    DisplayMessage::Epoch { .. } => {
                        seen.epochs += 1;
                        seen.layout = false;
                        seen.since_loss("first_epoch_ms");
                    }
                    DisplayMessage::Layout { width, height } => {
                        seen.layout = true;
                        seen.surface = Some((width, height));
                        seen.stream((width, height), "layout");
                    }
                    DisplayMessage::CreateSurface { width, height, .. } if !seen.layout => {
                        seen.surface = Some((width, height));
                    }
                    DisplayMessage::FrameEnd { .. } => {
                        let egress = if seen.layout { "passthrough" } else { "rects" };
                        seen.picture_frame(opened_at, egress);
                    }
                    _ => {}
                }
            }
            Event::Video(m, len) => {
                if let VideoMessage::VideoFrame(f) = &m {
                    let now = Instant::now();
                    seen.arrivals.push(now);
                    if f.key {
                        seen.key_frames.push((now, f.data.len()));
                    }
                    if seen.video_receive {
                        let clock = *seen.clock.get_or_insert(opened_at);
                        let at_us = now.duration_since(clock).as_micros() as u64;
                        client
                            .send_feedback(&FeedbackMessage::VideoReceived {
                                frame: f.frame,
                                at_us,
                            })
                            .await?;
                        seen.video_received += 1;
                    }
                }
                seen.video(m, len, opened_at)?
            }
            Event::Cursor(CursorMessage::CursorShape(_)) => seen.cursor_shapes += 1,
            Event::Cursor(CursorMessage::CursorPosition { .. } | CursorMessage::Act(_)) => {}
            Event::Input(InputMessage::Notice(n)) => seen.notices.push(json!({
                "kind": n.kind,
                "action": n.action.as_str(),
                "detail": n.detail,
                "t_ms": ms(opened_at.elapsed()),
            })),
            Event::Clipboard(ClipboardMessage::Text { text }) => {
                use sha2::{Digest, Sha256};
                let sha256 = salsa_ipc::hex(&Sha256::digest(text.as_bytes()));
                seen.clipboard.push(json!({
                    "text": (text.len() <= REPORTED_TEXT_BYTES).then_some(&text),
                    "bytes": text.len(),
                    "sha256": sha256,
                    "t_ms": ms(opened_at.elapsed()),
                }));
            }
            Event::Clipboard(ClipboardMessage::Rich { text, html, png }) => {
                use sha2::{Digest, Sha256};
                let sha = |b: &[u8]| salsa_ipc::hex(&Sha256::digest(b));
                let formats: Vec<&str> = [
                    text.as_ref().map(|_| "text"),
                    html.as_ref().map(|_| "html"),
                    png.as_ref().map(|_| "image"),
                ]
                .into_iter()
                .flatten()
                .collect();
                seen.clipboard.push(json!({
                    "formats": formats.join(","),
                    "text": text.as_ref().filter(|t| t.len() <= REPORTED_TEXT_BYTES),
                    "bytes": text.as_ref().map_or(0, String::len),
                    "sha256": text.as_ref().map(|t| sha(t.as_bytes())),
                    "html": html.as_ref().filter(|h| h.len() <= REPORTED_TEXT_BYTES),
                    "html_bytes": html.as_ref().map(String::len),
                    "png_bytes": png.as_ref().map(Vec::len),
                    "png_sha256": png.as_ref().map(|p| sha(p)),
                    "t_ms": ms(opened_at.elapsed()),
                }));
            }
            Event::Input(other) => bail!("the server sent {} on channel 1", other.name()),
            Event::Terminal(m) => bail!("the server sent {} on a desktop's channel 3", m.name()),
            Event::Audio {
                message: AudioMessage::OpusFrame(f),
                datagram,
                bytes,
            } => {
                seen.audio
                    .frame(f.seq, f.opus, f.red, datagram.then_some(bytes));
                if let Some(ms) = seen.audio_delay.take() {
                    client
                        .send_feedback(&FeedbackMessage::AudioDelay { ms })
                        .await?;
                }
            }
            Event::Audio {
                message: AudioMessage::AacFrame(_),
                ..
            } => bail!("the server sent an AacFrame, and the probe asked for Opus"),
            Event::Closed(code, reason) => {
                if seen.expect_close.is_none() {
                    bail!("the server closed the connection ({code:?}, {reason:?})")
                }
                eprintln!("the server closed the connection ({code:?}, {reason:?})");
                seen.close_code = code;
                seen.closed = Some("connection_closed".into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deadline_moves_on_by_a_pause_and_not_by_a_late_look() {
        let start = Instant::now();
        let mut deadline = Deadline {
            at: start + OPEN_TIMEOUT,
        };
        // A wait looks every second, and at the deadline last.
        assert_eq!(deadline.look(start), start + LOOK_EVERY);
        assert_eq!(
            deadline.look(start + Duration::from_millis(14_500)),
            start + OPEN_TIMEOUT
        );
        // A look up to a second late is a busy machine's: the deadline stays.
        let due = start + LOOK_EVERY;
        assert_eq!(deadline.looked(due, due + Duration::from_millis(900)), None);
        assert_eq!(deadline.at, start + OPEN_TIMEOUT);
        // The host stopped the VM for 15 s at the first second: the server had 14 s left then,
        // and has them after.
        let resumed = due + Duration::from_secs(15);
        assert_eq!(deadline.looked(due, resumed), Some(Duration::from_secs(15)));
        assert_eq!(deadline.at, start + OPEN_TIMEOUT + Duration::from_secs(15));
        assert_eq!(deadline.at - resumed, Duration::from_secs(14));
        // Each pause counts once, from the look after it.
        let next = deadline.look(resumed);
        assert_eq!(next, resumed + LOOK_EVERY);
        assert_eq!(deadline.looked(next, next), None);
    }

    #[test]
    fn attend_parses_x_y_and_a_period() {
        let a: Attend = "960,500,100".parse().unwrap();
        assert_eq!((a.x, a.y, a.every), (960, 500, Duration::from_millis(100)));
        for bad in [
            "960,500",
            "960,500,0",
            "x,500,100",
            "70000,1,100",
            "1,2,3,4",
        ] {
            assert!(bad.parse::<Attend>().is_err(), "{bad} parsed");
        }
    }

    #[test]
    fn keysyms_of_characters() {
        assert_eq!(keysym('a'), 0x61);
        assert_eq!(keysym(' '), 0x20);
        assert_eq!(keysym('~'), 0x7E);
        assert_eq!(keysym('é'), 0xE9);
        assert_eq!(keysym('€'), 0x0100_20AC);
        assert_eq!(keysym('\n'), 0x0100_000A);
    }

    #[test]
    fn keysyms_with_shift_as_a_person_types() {
        // Without the flag, a capital is its own keysym and no Shift is pressed.
        assert_eq!(
            keysyms("aB", false),
            [
                (0x61, true),
                (0x61, false),
                (0x42, true),
                (0x42, false),
                (RETURN, true),
                (RETURN, false)
            ]
        );
        // With it, Shift_L goes around what a US layout shifts, and around nothing else.
        assert_eq!(
            keysyms("a_é", true),
            [
                (0x61, true),
                (0x61, false),
                (SHIFT_KEYSYM, true),
                (0x5F, true),
                (0x5F, false),
                (SHIFT_KEYSYM, false),
                (0xE9, true),
                (0xE9, false),
                (RETURN, true),
                (RETURN, false)
            ]
        );
    }

    #[test]
    fn keysyms_with_the_codes_of_another_text() {
        assert_eq!(
            keysyms_with_codes("a1", "q1").unwrap(),
            [
                (0x61, true, 0x10),
                (0x61, false, 0x10),
                (0x31, true, 0x02),
                (0x31, false, 0x02),
                (RETURN, true, RETURN_SCANCODE),
                (RETURN, false, RETURN_SCANCODE)
            ]
        );
        assert!(keysyms_with_codes("ab", "q").is_err());
        assert!(keysyms_with_codes("a", "Q").is_err());
        assert!(keysyms_with_codes("a", "é").is_err());
    }

    #[test]
    fn scancodes_of_characters() {
        assert_eq!(scancode('a'), Some((0x1E, false)));
        assert_eq!(scancode('A'), Some((0x1E, true)));
        assert_eq!(scancode('1'), Some((0x02, false)));
        assert_eq!(scancode('0'), Some((0x0B, false)));
        assert_eq!(scancode(')'), Some((0x0B, true)));
        assert_eq!(scancode(' '), Some((0x39, false)));
        assert_eq!(scancode('>'), Some((0x34, true)));
        assert_eq!(scancode('`'), Some((0x29, false)));
        assert_eq!(scancode('\\'), Some((0x2B, false)));
        assert_eq!(scancode('m'), Some((0x32, false)));
        assert_eq!(scancode('é'), None);
        assert_eq!(
            scancodes("aB").unwrap(),
            [
                (0x1E, true),
                (0x1E, false),
                (0x2A, true),
                (0x30, true),
                (0x30, false),
                (0x2A, false),
                (0x1C, true),
                (0x1C, false)
            ]
        );
    }
}
