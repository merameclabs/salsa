//! `salsa replay`: a desktop recording's raw display stream decoded again in a fresh
//! sandbox, as a batch `salsa frame`, and encoded as its video: what auditors play by default,
//! and what `salsa recording export --format mp4` writes. The recording is the forensic source;
//! the video is made from it here, never in the edge or the CLI, which only mux what this sends.
//!
//! - **Its one fd** (3) is a UNIX stream socket. In come a verified recording's records, as
//!   stored (`t_us`, `kind`, `len`, payload), then the end marker (13 zero bytes). Out go records
//!   of the same shape whose kinds are [`out`]'s: the video's size, its access units, the sound's
//!   Opus frames, and the end. A recording that breaks a display rule logs `bad display stream`
//!   and exits 1 with nothing more sent.
//! - **The picture at T** is `salsa-dev rec picture`'s: the one after the
//!   newest `FrameEnd` at or before T, a lost stretch skipped to its next `Epoch`.
//! - **The video:** [`FPS`] pictures a second at most, on a grid from 0 ([`TICK_MS`]), each sent
//!   only when the picture changed since the last, and an IDR at least every [`KEY_MS`], changed
//!   or not, so a seek decodes at most a minute of it. Its size is the first picture's, fitted
//!   into `salsa encode`'s native box; a later picture of another size is scaled into it,
//!   letterboxed. Before the first picture it is black, and a recording that shows none is
//!   black throughout, 16 × 16.
//! - **What the agent's screens greyed** is a flat grey in it ([`crate::observe::BLANK_RGB`]):
//!   each field a `type_secret` typed into from its `secret_typed` event, and what each screen
//!   greyed (its `secret_blanks`: the fields where they moved, what the typings drew wherever it
//!   was found) until the next ([`salsa_rec::blanks`]). The picture is sent again when they
//!   change.
//! - **The sound:** each `audio` record's Opus frame, as recorded; or (AAC passthrough) its AAC
//!   access unit, with its config.
//!
//! It holds no key and reaches nothing: the profile is `salsa frame`'s.

use std::io::{BufReader, BufWriter, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::ExitCode;

use salsa_encode::picture::Geometry;
use salsa_ipc::picture::Rect;
use salsa_proto::audio::AudioMessage;
use salsa_proto::display::DisplayMessage;
use salsa_rec::blanks::Blanked;
use salsa_rec::kind;

use crate::audit::Video;
use crate::model::Model;
use crate::observe::grey;

/// The kinds of the records `salsa replay` sends: [`salsa_rec::mp4::out`].
pub use salsa_rec::mp4::out;

pub use crate::audit::{FPS, KEY_MS, TICK_MS};
/// The largest record taken in.
const MAX_IN: usize = salsa_rec::MAX_RECORD as usize;

/// The replay's fd.
const FD: i32 = 3;

/// `salsa replay`'s command line.
#[derive(Debug, Clone)]
pub struct Args {
    /// The recording's id, for logs.
    pub recording: String,
    /// The parent's pid (the supervisor's, or `salsa recording`'s): it exits at once if its
    /// parent is already someone else.
    pub parent: u32,
}

/// Runs `salsa replay` to completion.
pub fn main(args: Args) -> ExitCode {
    if let Err(e) = salsa_ipc::inherit::start(args.parent, &[FD]) {
        eprintln!("salsa replay: {e}");
        return ExitCode::FAILURE;
    }
    let socket = match salsa_ipc::inherit::claim(&[FD]) {
        Ok(mut fds) => fds.remove(0),
        Err(e) => {
            eprintln!("salsa replay: taking the inherited fd: {e}");
            return ExitCode::FAILURE;
        }
    };
    // Logs to stderr (the supervisor's, or the CLI's), warnings and errors unless RUST_LOG says.
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .without_time()
        .with_target(false)
        .init();
    // One thread, and nothing opened from here on.
    match crate::sandbox::profile().and_then(|p| p.apply()) {
        Ok(applied) => applied.log(Some(&args.recording)),
        Err(e) => {
            eprintln!("salsa replay: the sandbox: {e}");
            return ExitCode::FAILURE;
        }
    }
    match run(socket) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("salsa replay: {}: {e}", args.recording);
            ExitCode::FAILURE
        }
    }
}

fn run(socket: OwnedFd) -> Result<(), String> {
    let socket = UnixStream::from(socket);
    let reader = socket.try_clone().map_err(|e| e.to_string())?;
    let mut input = BufReader::with_capacity(256 * 1024, reader);
    let mut output = BufWriter::with_capacity(256 * 1024, socket);
    let mut replay = Replay::new();
    let mut emit = |t_us: u64, k: u8, payload: &[u8]| -> Result<(), String> {
        let mut head = Vec::with_capacity(salsa_rec::RECORD_HEAD);
        salsa_rec::encode_record(&mut head, t_us, k, &[]);
        head[9..13].copy_from_slice(&(payload.len() as u32).to_be_bytes());
        output
            .write_all(&head)
            .and_then(|()| output.write_all(payload))
            .map_err(|e| format!("sending: {e}"))
    };
    let mut payload = Vec::new();
    loop {
        let mut head = [0u8; salsa_rec::RECORD_HEAD];
        input
            .read_exact(&mut head)
            .map_err(|e| format!("reading the records: {e}"))?;
        let t_us = u64::from_be_bytes(head[..8].try_into().expect("8 bytes"));
        let k = head[8];
        let len = u32::from_be_bytes(head[9..].try_into().expect("4 bytes")) as usize;
        if head == [0; salsa_rec::RECORD_HEAD] {
            break;
        }
        if len > MAX_IN {
            return Err(format!("a record of {len} bytes"));
        }
        payload.resize(len, 0);
        input
            .read_exact(&mut payload)
            .map_err(|e| format!("reading the records: {e}"))?;
        replay.push(t_us, k, &payload, &mut emit)?;
    }
    replay.finish(&mut emit)?;
    drop(emit);
    output.flush().map_err(|e| format!("sending: {e}"))
}

/// A recording's records in, the video's and the sound's samples out. See the module's docs.
pub struct Replay {
    model: Model,
    /// The display messages since the last `FrameEnd`.
    pending: Vec<DisplayMessage>,
    /// Inside a lost stretch: from a `lost` record to the next `Epoch`.
    lost: bool,
    /// The picture changed since it was last sent.
    changed: bool,
    /// The next grid time to consider, in ms.
    tick_ms: u64,
    video: Option<Video>,
    last_t_us: u64,
    /// The fields blanked now.
    blanked: Blanked<()>,
    /// The picture with its blanks painted, when there are any.
    painted: Vec<u8>,
}

type Emit<'a> = dyn FnMut(u64, u8, &[u8]) -> Result<(), String> + 'a;

impl Default for Replay {
    fn default() -> Self {
        Self::new()
    }
}

impl Replay {
    pub fn new() -> Self {
        Self {
            model: Model::default(),
            pending: Vec::new(),
            lost: false,
            changed: false,
            tick_ms: 0,
            video: None,
            last_t_us: 0,
            blanked: Blanked::default(),
            painted: Vec::new(),
        }
    }

    /// Takes the next record, in stored order.
    pub fn push(
        &mut self,
        t_us: u64,
        k: u8,
        payload: &[u8],
        emit: &mut Emit<'_>,
    ) -> Result<(), String> {
        self.last_t_us = self.last_t_us.max(t_us);
        // The grid's times before this record show the picture as it was.
        self.until(t_us / 1000, false, emit)?;
        match k {
            kind::LOST => {
                self.lost = true;
                self.pending.clear();
            }
            // In a lost stretch only an Epoch (type 1, one byte) counts; the rest isn't read.
            kind::DISPLAY if self.lost && payload.first() != Some(&1) => {}
            kind::DISPLAY => {
                let m = DisplayMessage::decode(payload)
                    .map_err(|e| bad(t_us, &format!("it doesn't decode: {e}")))?;
                if matches!(m, DisplayMessage::Epoch { .. }) {
                    self.lost = false;
                }
                let end = matches!(m, DisplayMessage::FrameEnd { .. });
                self.pending.push(m);
                if end {
                    for m in self.pending.drain(..) {
                        self.model
                            .apply(&m)
                            .map_err(|e| bad(t_us, &format!("{}: {}", e.rule, e.detail)))?;
                    }
                    self.changed = true;
                }
            }
            kind::AUDIO => match AudioMessage::decode(payload) {
                Ok(AudioMessage::OpusFrame(f)) => emit(t_us, out::AUDIO, &f.opus)?,
                // AAC passthrough: the config's length, the config, then the access unit.
                Ok(AudioMessage::AacFrame(f)) => {
                    let mut aac = Vec::with_capacity(1 + f.config.len() + f.aac.len());
                    aac.push(f.config.len() as u8);
                    aac.extend_from_slice(&f.config);
                    aac.extend_from_slice(&f.aac);
                    emit(t_us, out::AAC, &aac)?;
                }
                Err(_) => {}
            },
            kind::EVENT if self.blanked.push(k, payload, || ()) => self.changed = true,
            _ => {}
        }
        Ok(())
    }

    /// The end of the records: the grid up to the last one's time, then [`out::END`].
    pub fn finish(mut self, emit: &mut Emit<'_>) -> Result<(), String> {
        let end_ms = self.last_t_us / 1000;
        self.until(end_ms, true, emit)?;
        // A picture after the grid's last time is shown at the next one.
        if self.changed {
            let t = self.tick_ms;
            self.sample(t, emit)?;
        }
        // A recording that never showed a picture is black, 16 × 16.
        if self.video.is_none() {
            self.start(16, 16, 0, emit)?;
            encode(self.video.as_mut().expect("started"), 0, true, emit)?;
        }
        emit(self.last_t_us, out::END, &[])
    }

    /// Sends the video's samples for the grid's times before `ms`, or up to it with `last`.
    fn until(&mut self, ms: u64, last: bool, emit: &mut Emit<'_>) -> Result<(), String> {
        while self.tick_ms < ms || (last && self.tick_ms <= ms) {
            let t = self.tick_ms;
            self.tick_ms += TICK_MS;
            self.sample(t, emit)?;
        }
        Ok(())
    }

    /// The grid's time `t`: the picture if it changed, or an IDR if one is due.
    fn sample(&mut self, t: u64, emit: &mut Emit<'_>) -> Result<(), String> {
        let shown = self
            .model
            .picture()
            .filter(|_| !self.model.half_drawn() && self.changed);
        if self.video.is_none() {
            let Some(p) = shown else { return Ok(()) };
            let (w, h) = (p.width, p.height);
            self.start(w, h, t, emit)?;
        }
        let shown = self
            .model
            .picture()
            .filter(|_| !self.model.half_drawn() && self.changed);
        let video = self.video.as_mut().expect("made above");
        let key_due = t >= video.last_key_ms + KEY_MS;
        match shown {
            Some(p) => {
                let pixels = if self.blanked.is_empty() {
                    &p.pixels
                } else {
                    let rects = self.blanked.fields().map(|f| Rect {
                        x: f.x,
                        y: f.y,
                        width: f.width,
                        height: f.height,
                    });
                    grey(&mut self.painted, p, rects);
                    &self.painted
                };
                video.draw(p.width, p.height, pixels);
                self.changed = false;
                let key = key_due || t == 0 && video.last_ms == 0;
                encode(video, t, key, emit)
            }
            None if key_due => encode(video, t, true, emit),
            None => Ok(()),
        }
    }
}

impl Replay {
    /// Starts the video at the grid's time `t` at the size of a `width` × `height` picture:
    /// [`out::SIZE`], then black from 0 if `t` is later.
    fn start(
        &mut self,
        width: u16,
        height: u16,
        t: u64,
        emit: &mut Emit<'_>,
    ) -> Result<(), String> {
        let mut video = Video::new(Geometry::of(width, height))?;
        emit(t * 1000, out::SIZE, &video.size_payload())?;
        if t > 0 {
            encode(&mut video, 0, true, emit)?;
        }
        self.video = Some(video);
        Ok(())
    }
}

/// Encodes the video's picture as it is at `t` ms, and sends it.
fn encode(video: &mut Video, t: u64, key: bool, emit: &mut Emit<'_>) -> Result<(), String> {
    let Some(au) = video.encode(t, key)? else {
        return Ok(());
    };
    let mut payload = Vec::with_capacity(au.data.len() + 1);
    payload.push(u8::from(au.key));
    payload.extend_from_slice(&au.data);
    emit(t * 1000, out::VIDEO, &payload)
}

fn bad(t_us: u64, detail: &str) -> String {
    tracing::error!(t_us, detail, "bad display stream");
    format!("a display record at {t_us} µs breaks a display rule: {detail}")
}

#[cfg(test)]
mod tests {
    use salsa_proto::display::EpochReason;

    use super::*;
    use crate::observe::BLANK_RGB;

    fn epoch(n: u64, w: u16, h: u16) -> Vec<DisplayMessage> {
        vec![
            DisplayMessage::Epoch {
                epoch: n,
                reason: EpochReason::Start,
            },
            DisplayMessage::Layout {
                width: w,
                height: h,
            },
            DisplayMessage::CreateSurface {
                surface: 1,
                width: w,
                height: h,
            },
            DisplayMessage::MapSurfaceToOutput {
                surface: 1,
                x: 0,
                y: 0,
            },
        ]
    }

    fn fill(color: [u8; 3], w: u16, h: u16, frame: u64) -> Vec<DisplayMessage> {
        vec![
            DisplayMessage::FrameBegin { frame },
            DisplayMessage::SolidFill {
                surface: 1,
                color,
                rects: vec![0, 0, w, h],
            },
            DisplayMessage::FrameEnd { frame },
        ]
    }

    /// Replays `records` (ms, kind, payload): what it sends, as (ms, kind, key) and the samples.
    fn replay(records: &[(u64, u8, Vec<u8>)]) -> Vec<(u64, u8, Vec<u8>)> {
        let mut sent = Vec::new();
        let mut emit = |t: u64, k: u8, p: &[u8]| {
            sent.push((t / 1000, k, p.to_vec()));
            Ok(())
        };
        let mut r = Replay::new();
        for (ms, k, p) in records {
            r.push(ms * 1000, *k, p, &mut emit).unwrap();
        }
        r.finish(&mut emit).unwrap();
        sent
    }

    fn display(at: u64, ms: Vec<DisplayMessage>) -> Vec<(u64, u8, Vec<u8>)> {
        ms.into_iter()
            .map(|m| (at, kind::DISPLAY, m.encode()))
            .collect()
    }

    fn videos(sent: &[(u64, u8, Vec<u8>)]) -> Vec<(u64, bool)> {
        sent.iter()
            .filter(|s| s.1 == out::VIDEO)
            .map(|s| (s.0, s.2[0] == 1))
            .collect()
    }

    /// A field a `type_secret` typed into is grey in
    /// the video from its `secret_typed` to its `secret_field_gone`, the picture sent again at
    /// each; the rest of the picture is as drawn.
    #[test]
    fn a_typed_field_is_grey_in_the_video_until_its_end() {
        let secret = |name: &str| {
            serde_json::json!({"event": name, "call": 3, "secret_ref": "otp",
                "region": {"x": 32, "y": 16, "width": 32, "height": 32}})
            .to_string()
            .into_bytes()
        };
        let mut records = display(300, epoch(1, 128, 64));
        records.extend(display(300, fill([255, 255, 255], 128, 64, 1)));
        records.push((1200, kind::EVENT, secret("secret_typed")));
        records.push((3200, kind::EVENT, secret("secret_field_gone")));
        records.push((5000, kind::EVENT, b"{}".to_vec()));
        let sent = replay(&records);
        assert_eq!(
            videos(&sent),
            [(0, true), (500, false), (1500, false), (3500, false)]
        );
        // Decoded: the field's middle and a pixel beside it, at each sample.
        let mut stream = crate::audit::decoding::Stream::new();
        let mut seen = Vec::new();
        for (_, _, p) in sent.iter().filter(|s| s.1 == out::VIDEO) {
            let picture = stream.decode(&p[1..]).unwrap();
            let mut px = Vec::new();
            picture.rgba_row(48, 32, 1, &mut px);
            picture.rgba_row(100, 32, 1, &mut px);
            seen.push((px[0], px[4]));
        }
        let near = |got: u8, want: u8| got.abs_diff(want) <= 12;
        for (n, &(field, beside)) in seen.iter().enumerate() {
            let want = if n == 2 {
                BLANK_RGB[0]
            } else if n == 0 {
                0
            } else {
                255
            };
            assert!(
                near(field, want),
                "sample {n}: the field is {field}, want {want}"
            );
            assert!(
                near(beside, if n == 0 { 0 } else { 255 }),
                "sample {n}: {beside}"
            );
        }
    }

    /// A type_secret into a terminal whose echo then
    /// scrolls up a line. The field is grey where it was typed until the agent's next screen,
    /// then where that screen had grey: the field moved with its line, and the echo where
    /// `salsa frame` found it; not the field's old place (the terminal's new prompt). A screen
    /// that greyed nothing ends it.
    #[test]
    fn a_scrolled_echo_is_grey_where_the_agents_screen_had_it() {
        let region = |x: u16, y: u16, width: u16| serde_json::json!({"x": x, "y": y, "width": width, "height": 16});
        let event = |v: serde_json::Value| (kind::EVENT, v.to_string().into_bytes());
        let mut records = display(300, epoch(1, 128, 64));
        records.extend(display(300, fill([255, 255, 255], 128, 64, 1)));
        let typed = event(serde_json::json!({"event": "secret_typed", "call": 3,
            "secret_ref": "otp", "region": region(16, 40, 96)}));
        let scrolled = event(serde_json::json!({"event": "secret_blanks",
            "fields": [region(16, 16, 96)], "inks": [region(24, 16, 32)]}));
        let none = event(serde_json::json!({"event": "secret_blanks", "fields": [], "inks": []}));
        for (ms, (k, p)) in [(1200, typed), (2200, scrolled), (3200, none)] {
            records.push((ms, k, p));
        }
        records.push((5000, kind::EVENT, b"{}".to_vec()));
        let sent = replay(&records);
        assert_eq!(
            videos(&sent),
            [
                (0, true),
                (500, false),
                (1500, false),
                (2500, false),
                (3500, false)
            ]
        );
        // Decoded: where the field was typed, where it moved, the echo there, and beside them.
        let mut stream = crate::audit::decoding::Stream::new();
        let points = [(64, 48), (90, 24), (40, 24), (64, 4)];
        let (g, w) = (BLANK_RGB[0], 255);
        let want = [
            [0, 0, 0, 0],
            [w, w, w, w],
            [g, w, w, w],
            [w, g, g, w],
            [w, w, w, w],
        ];
        let videos = sent.iter().filter(|s| s.1 == out::VIDEO);
        for (n, ((_, _, p), want)) in videos.zip(want).enumerate() {
            let picture = stream.decode(&p[1..]).unwrap();
            for ((x, y), want) in points.into_iter().zip(want) {
                let mut px = Vec::new();
                picture.rgba_row(x, y, 1, &mut px);
                assert!(
                    px[0].abs_diff(want) <= 12,
                    "sample {n}: ({x}, {y}) is {}, want {want}",
                    px[0]
                );
            }
        }
    }

    #[test]
    fn the_video_follows_the_picture_on_a_two_a_second_grid_with_a_key_frame_a_minute() {
        let mut records = display(300, epoch(1, 64, 32));
        records.extend(display(300, fill([255, 0, 0], 64, 32, 1)));
        records.extend(display(1700, fill([0, 0, 255], 64, 32, 2)));
        // A half frame at the end is never shown.
        records.extend(display(
            130_000,
            vec![DisplayMessage::FrameBegin { frame: 3 }],
        ));
        let sent = replay(&records);
        assert_eq!(sent[0].1, out::SIZE);
        assert_eq!(sent[0].2, [0, 64, 0, 32, out::AV1], "its size, and AV1");
        assert_eq!(
            videos(&sent),
            [
                // Black from 0, then the red picture at the first grid time after it, the blue
                // one likewise, and an unchanged key frame each minute.
                (0, true),
                (500, false),
                (2000, false),
                (60_000, true),
                (120_000, true),
            ]
        );
        assert_eq!(sent.last().unwrap().1, out::END);
        assert_eq!(sent.last().unwrap().0, 130_000);
    }

    #[test]
    fn a_lost_stretch_is_skipped_to_its_epoch_and_sound_passes_through() {
        let opus = AudioMessage::OpusFrame(salsa_proto::audio::OpusFrame {
            seq: 1,
            opus: vec![0xFC, 7, 7],
            red: None,
        })
        .encode();
        let mut records = display(0, epoch(1, 16, 16));
        records.extend(display(0, fill([1, 2, 3], 16, 16, 1)));
        records.push((400, kind::AUDIO, opus));
        // AAC passthrough: an AAC frame goes with its config.
        let aac = AudioMessage::AacFrame(salsa_proto::audio::AacFrame {
            seq: 2,
            aac: vec![0x21, 5],
            config: vec![0x12, 0x10],
        })
        .encode();
        records.push((450, kind::AUDIO, aac));
        records.push((600, kind::LOST, b"{}".to_vec()));
        // Not read: it would break a rule (no such surface).
        records.push((
            700,
            kind::DISPLAY,
            DisplayMessage::SolidFill {
                surface: 9,
                color: [0; 3],
                rects: vec![0, 0, 1, 1],
            }
            .encode(),
        ));
        records.extend(display(800, epoch(2, 32, 16)));
        records.extend(display(800, fill([9, 9, 9], 32, 16, 2)));
        let sent = replay(&records);
        assert_eq!(videos(&sent), [(0, true), (1000, false)]);
        let audio: Vec<_> = sent.iter().filter(|s| s.1 == out::AUDIO).collect();
        assert_eq!(audio.len(), 1);
        assert_eq!(
            (audio[0].0, audio[0].2.as_slice()),
            (400, &[0xFC, 7, 7][..])
        );
        let aac: Vec<_> = sent.iter().filter(|s| s.1 == out::AAC).collect();
        assert_eq!(
            (aac.len(), aac[0].0, aac[0].2.as_slice()),
            (1, 450, &[2, 0x12, 0x10, 0x21, 5][..])
        );
    }

    #[test]
    fn what_a_replay_sends_muxes_into_an_mp4() {
        let mut records = display(0, epoch(1, 64, 32));
        records.extend(display(0, fill([255, 0, 0], 64, 32, 1)));
        records.extend(display(900, fill([0, 255, 0], 64, 32, 2)));
        records.push((
            1000,
            kind::AUDIO,
            AudioMessage::OpusFrame(salsa_proto::audio::OpusFrame {
                seq: 1,
                opus: vec![0xFC, 1],
                red: None,
            })
            .encode(),
        ));
        records.extend(display(61_000, fill([0, 0, 255], 64, 32, 3)));
        let mut stream = Vec::new();
        for (ms, k, p) in replay(&records) {
            salsa_rec::encode_record(&mut stream, ms * 1000, k, &p);
        }
        let mut mp4 = Vec::new();
        let made = salsa_rec::mp4::from_replay(
            &mut stream.as_slice(),
            std::io::Cursor::new(Vec::new()),
            &mut mp4,
            61_000_000,
        )
        .unwrap();
        assert_eq!((made.width, made.height), (64, 32));
        // 0, 1000, 60,000 (a key frame), 61,000 and 61,500 (the last picture, after the end).
        assert_eq!((made.video_samples, made.key_samples), (4, 2));
        assert_eq!(made.audio_samples, 51);
        assert_eq!(made.duration_ms, 61_001);
        assert_eq!(made.bytes, mp4.len() as u64);
        // Cut short, it is an error.
        let cut = &stream[..stream.len() - 13];
        assert!(
            salsa_rec::mp4::from_replay(
                &mut &cut[..],
                std::io::Cursor::new(Vec::new()),
                &mut Vec::new(),
                61_000_000,
            )
            .is_err()
        );
        // A replay that sends a sample long after the recording's end is refused, before the
        // sound's silence is made up to it.
        assert!(
            salsa_rec::mp4::from_replay(
                &mut stream.as_slice(),
                std::io::Cursor::new(Vec::new()),
                &mut Vec::new(),
                30_000_000,
            )
            .is_err()
        );
    }

    #[test]
    fn a_recording_without_a_picture_is_black() {
        let sent = replay(&[(1500, kind::EVENT, b"{}".to_vec())]);
        assert_eq!(sent[0].1, out::SIZE);
        assert_eq!(sent[0].2, [0, 16, 0, 16, out::AV1]);
        assert_eq!(videos(&sent), [(0, true)]);
        assert_eq!(sent.last().unwrap().1, out::END);
    }

    #[test]
    fn a_broken_display_rule_is_an_error() {
        let mut r = Replay::new();
        let mut emit = |_: u64, _: u8, _: &[u8]| Ok(());
        let mut records = display(0, epoch(1, 16, 16));
        records.extend(display(
            0,
            vec![
                DisplayMessage::FrameBegin { frame: 1 },
                DisplayMessage::SolidFill {
                    surface: 9,
                    color: [0; 3],
                    rects: vec![0, 0, 1, 1],
                },
                DisplayMessage::FrameEnd { frame: 1 },
            ],
        ));
        let failed = records
            .iter()
            .map(|(ms, k, p)| r.push(ms * 1000, *k, p, &mut emit))
            .find(Result::is_err);
        assert!(failed.is_some());
    }

    #[test]
    fn a_picture_of_another_size_is_letterboxed_into_the_first() {
        let mut v = Video::new(Geometry::of(4, 2)).unwrap();
        // 2 × 2 white into 4 × 2: a 2 × 2 square in the middle.
        v.draw(2, 2, &[255; 16]);
        let row: Vec<u8> = v.rgb()[..12].chunks(3).map(|p| p[0]).collect();
        assert_eq!(row, [0, 255, 255, 0]);
    }
}
