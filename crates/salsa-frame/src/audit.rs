//! The audit track (D11, `docs/design/display-and-media.md` §7.5): a low-rate AV1 stream of the
//! session's picture, encoded while the session runs, which the session's recording keeps beside
//! its raw display stream (kind `audit`, `salsa_rec::kind::AUDIT`). An auditor's video of the
//! recording is then muxed from it at once (`salsa_rec::mp4::AuditTrack`), with no replay.
//!
//! - **On by policy** (`[recording] audit_track`): the edge sends `ToFrame::Audit` once the
//!   display processes run, and [`Track`] starts.
//! - **Its grid** is `salsa replay`'s: [`FPS`] pictures a second at most, each only when the
//!   picture changed since the last, and a key frame at least every [`KEY_MS`], changed or not, so a
//!   seek decodes at most a minute of it.
//! - **Its size** is the first picture's, fitted into the watch rung's box (1920 × 1080, so that a
//!   large desktop's encoder stays small); a later picture of another size is scaled into it,
//!   letterboxed. Nothing is sent before the first picture: its first sample is a key frame of it.
//! - **What the agent's screens greyed** (the fields a `type_secret` typed into, and what the
//!   typing drew, wherever it is found: [`crate::greying`]) is painted over its pictures, as
//!   `salsa replay`'s video and the desktop player grey them from the recording's marks.
//! - **What it sends** is what a replay sends ([`salsa_rec::mp4::out`]): the size and the codec
//!   once, then each access unit. The edge records each as it comes, timed by the recorder.
//! - **Its codec** is AV1, with `salsa encode`'s libaom, whatever the session's viewers get:
//!   a recording made before it has an H.264 track, which its video is still muxed from.
//!
//! [`Video`] is the encoder both use: `salsa replay` on its grid of record times, the track on the
//! clock.

use std::time::Instant;

use salsa_encode::backend::{AccessUnit, Coder, Settings, encode_i420};
use salsa_encode::picture::{Geometry, I420, RgbSource};
use salsa_ipc::encode::{VideoCodec, VideoColor};
use salsa_ipc::picture::Rect;

use crate::model::Model;

/// The video's pictures a second at most (the design's audit track: 2 to 5).
pub const FPS: u64 = 2;
pub const TICK_MS: u64 = 1000 / FPS;
/// A key frame at least this often.
pub const KEY_MS: u64 = 60_000;
/// The video's codec.
pub const CODEC: VideoCodec = VideoCodec::Av1;

/// The video's encoder, once the first picture fixed its size.
pub struct Video {
    pub geometry: Geometry,
    i420: I420,
    /// Its encoder, made at the first access unit.
    coder: Option<Coder>,
    /// The picture, `picture_width` × `picture_height` RGB, scratch for the scaling.
    rgb: Vec<u8>,
    pub last_key_ms: u64,
    /// The last access unit's time.
    pub last_ms: u64,
}

/// The video's encoder settings: at its few pictures a second, a quarter of `salsa encode`'s
/// bitrate rule is plenty, and a desktop that doesn't move costs nearly nothing. The encoder's
/// own rate control picks the QPs: nothing waits on these access units.
pub fn settings(geometry: &Geometry) -> Settings {
    Settings {
        qp_floor: 0,
        bitrate: (salsa_encode::backend::bitrate(geometry) / 4).max(500_000),
        max_fps: FPS as f32,
        layers: 1,
        qp: None,
    }
}

impl Video {
    /// An encoder for `geometry`'s picture, black until the first [`Self::draw`].
    pub fn new(geometry: Geometry) -> Result<Self, String> {
        Ok(Self {
            geometry,
            i420: I420::with_color(geometry, VideoColor::Bt709Full, false),
            coder: None,
            rgb: Vec::new(),
            last_key_ms: 0,
            last_ms: 0,
        })
    }

    /// The video's coded size and its codec, as [`salsa_rec::mp4::out::SIZE`]'s payload.
    pub fn size_payload(&self) -> Vec<u8> {
        let mut payload = [
            self.geometry.coded_width.to_be_bytes(),
            self.geometry.coded_height.to_be_bytes(),
        ]
        .concat();
        payload.push(match CODEC {
            VideoCodec::Av1 => salsa_rec::mp4::out::AV1,
            VideoCodec::H264 => salsa_rec::mp4::out::H264,
        });
        payload
    }

    /// Draws a `width` × `height` RGBA picture into the video's: at its scale when it is the
    /// first picture's size, else scaled to fit, letterboxed in black.
    pub fn draw(&mut self, width: u16, height: u16, rgba: &[u8]) {
        let g = self.geometry;
        let (pw, ph) = (usize::from(g.picture_width), usize::from(g.picture_height));
        if (width, height) == (g.width, g.height) && g.scale == 1 {
            self.i420.convert_from(
                RgbSource {
                    data: rgba,
                    pitch: usize::from(width) * 4,
                    bpp: 4,
                },
                (0, 0, pw as u32, ph as u32),
            );
            return;
        }
        self.rgb.clear();
        self.rgb.resize(pw * ph * 3, 0);
        let (w, h) = (usize::from(width), usize::from(height));
        if (width, height) == (g.width, g.height) {
            // The mean of each f × f block.
            let f = usize::from(g.scale);
            for y in 0..ph {
                for x in 0..pw {
                    let mut sum = [0u32; 3];
                    let mut n = 0;
                    for sy in y * f..((y + 1) * f).min(h) {
                        for sx in x * f..((x + 1) * f).min(w) {
                            let i = (sy * w + sx) * 4;
                            for (s, v) in sum.iter_mut().zip(&rgba[i..i + 3]) {
                                *s += u32::from(*v);
                            }
                            n += 1;
                        }
                    }
                    let o = (y * pw + x) * 3;
                    for (out, s) in self.rgb[o..o + 3].iter_mut().zip(sum) {
                        *out = (s / n.max(1)) as u8;
                    }
                }
            }
        } else {
            // Another size: the nearest pixel, fitted and centred.
            let scale = (pw as f64 / w as f64).min(ph as f64 / h as f64);
            let (dw, dh) = (
                ((w as f64 * scale) as usize).clamp(1, pw),
                ((h as f64 * scale) as usize).clamp(1, ph),
            );
            let (ox, oy) = ((pw - dw) / 2, (ph - dh) / 2);
            for y in 0..dh {
                let sy = (y * h / dh).min(h - 1);
                for x in 0..dw {
                    let sx = (x * w / dw).min(w - 1);
                    let i = (sy * w + sx) * 4;
                    let o = ((oy + y) * pw + ox + x) * 3;
                    self.rgb[o..o + 3].copy_from_slice(&rgba[i..i + 3]);
                }
            }
        }
        let rgb = std::mem::take(&mut self.rgb);
        self.i420.convert_from(
            RgbSource {
                data: &rgb,
                pitch: pw * 3,
                bpp: 3,
            },
            (0, 0, pw as u32, ph as u32),
        );
        self.rgb = rgb;
    }

    /// Encodes the picture as it is at `t` ms: a key frame if `key`. `None` when the encoder
    /// made nothing.
    pub fn encode(&mut self, t: u64, key: bool) -> Result<Option<AccessUnit>, String> {
        let settings = settings(&self.geometry);
        let made = encode_i420(&mut self.coder, CODEC, &self.i420, &settings, t, key);
        let au = made.map_err(|e| match e {
            salsa_encode::stream::StreamError::Encoder(e)
            | salsa_encode::stream::StreamError::Memfd(e) => e,
        })?;
        let Some(au) = au else {
            return Ok(None);
        };
        if au.key {
            self.last_key_ms = t;
        }
        self.last_ms = t;
        Ok(Some(au))
    }

    /// The scratch picture, for tests.
    #[cfg(test)]
    pub(crate) fn rgb(&self) -> &[u8] {
        &self.rgb
    }
}

/// Decoding the video's access units, for this crate's tests of what a recording's video shows.
#[cfg(test)]
pub(crate) mod decoding {
    /// A decoder of the video's stream.
    pub struct Stream(salsa_aom::Decoder);

    /// One decoded picture.
    pub struct Picture(salsa_aom::Decoded);

    impl Stream {
        pub fn new() -> Self {
            Self(salsa_aom::Decoder::new().unwrap())
        }

        /// Decodes one access unit: its picture, if it decodes to one.
        pub fn decode(&mut self, access_unit: &[u8]) -> Option<Picture> {
            self.0.decode(access_unit).ok().map(Picture)
        }
    }

    impl Picture {
        /// Row `row` from `x`, `width` pixels, as RGBA, appended to `out`.
        pub fn rgba_row(&self, x: usize, row: usize, width: usize, out: &mut Vec<u8>) {
            let p = &self.0;
            for col in x..x + width {
                let c = (row / 2) * p.width.div_ceil(2) + col / 2;
                let [r, g, b] = crate::h264::yuv_to_rgb(p.y[row * p.width + col], p.u[c], p.v[c]);
                out.extend([r, g, b, 255]);
            }
        }
    }
}

/// One sample of the track, which the edge records as an `audit` record: a
/// [`salsa_rec::mp4::out`] kind and its payload.
pub use salsa_ipc::frame::AuditSample as Sample;

/// What the stats report of the track.
#[derive(Debug, Default, Clone)]
pub struct Counts {
    pub pictures: u64,
    pub keys: u64,
    pub bytes: u64,
    /// Each sample's drawing and encoding, in µs: the last 1,000.
    pub encode_us: std::collections::VecDeque<u64>,
}

/// The live audit track: [`Self::tick`] each [`TICK_MS`] from its start. See the module's docs.
pub struct Track {
    started: Instant,
    video: Option<Video>,
    /// No IDR was made yet: the next access unit must be one.
    need_key: bool,
    /// The picture changed since it was last sampled.
    changed: bool,
    /// What the last picture had painted over it ([`Self::tick`]'s `greyed`).
    greyed: Vec<Rect>,
    /// The picture with them painted, when there are any.
    painted: Vec<u8>,
    pub counts: Counts,
}

impl Track {
    /// A track started at `now`, before or after the first picture.
    pub fn new(now: Instant) -> Self {
        Self {
            started: now,
            video: None,
            need_key: true,
            changed: true,
            greyed: Vec::new(),
            painted: Vec::new(),
            counts: Counts::default(),
        }
    }

    /// A `FrameEnd` changed the picture.
    pub fn changed(&mut self) {
        self.changed = true;
    }

    /// The grid's time `now`: the picture if it or what is `greyed` on it changed, or an IDR if
    /// one is due. `greyed` is painted over it: what
    /// the agent's screens greyed, in picture pixels ([`crate::greying::Greying::rects`]). An
    /// encoder that fails is an error: the caller stops the track.
    pub fn tick(
        &mut self,
        now: Instant,
        model: &Model,
        greyed: &[Rect],
    ) -> Result<Vec<Sample>, String> {
        let t = now.saturating_duration_since(self.started).as_millis() as u64;
        if greyed != self.greyed {
            greyed.clone_into(&mut self.greyed);
            self.changed = true;
        }
        let shown = model
            .picture()
            .filter(|_| !model.half_drawn() && self.changed);
        let mut out = Vec::new();
        let at = Instant::now();
        if self.video.is_none() {
            let Some(p) = shown else { return Ok(out) };
            let video = Video::new(Geometry::fit(
                p.width,
                p.height,
                salsa_ipc::encode::WATCH_BOX,
            ))?;
            out.push(Sample::Size {
                width: video.geometry.coded_width,
                height: video.geometry.coded_height,
                codec: CODEC,
            });
            self.video = Some(video);
        }
        let video = self.video.as_mut().expect("made above");
        let key = self.need_key || t >= video.last_key_ms + KEY_MS;
        let au = match shown {
            Some(p) => {
                let pixels = if self.greyed.is_empty() {
                    &p.pixels
                } else {
                    crate::observe::grey(&mut self.painted, p, self.greyed.iter().copied());
                    &self.painted
                };
                video.draw(p.width, p.height, pixels);
                self.changed = false;
                video.encode(t, key)?
            }
            None if key => video.encode(t, true)?,
            None => None,
        };
        if let Some(au) = au {
            self.need_key &= !au.key;
            self.counts.pictures += 1;
            self.counts.keys += u64::from(au.key);
            self.counts.bytes += au.data.len() as u64;
            if self.counts.encode_us.len() == 1000 {
                self.counts.encode_us.pop_front();
            }
            self.counts
                .encode_us
                .push_back(at.elapsed().as_micros() as u64);
            out.push(Sample::Video {
                key: au.key,
                data: au.data,
            });
        }
        Ok(out)
    }

    /// The stats' `audit`: `{"size", "pictures", "keys", "bytes", "encode_us": {"n", "p50",
    /// "p95"}}`.
    pub fn json(&self) -> serde_json::Value {
        let mut us: Vec<u64> = self.counts.encode_us.iter().copied().collect();
        us.sort_unstable();
        let pct = |p: usize| (!us.is_empty()).then(|| us[(us.len() - 1) * p / 100]);
        serde_json::json!({
            "size": self.video.as_ref().map(|v| [v.geometry.coded_width, v.geometry.coded_height]),
            "pictures": self.counts.pictures,
            "keys": self.counts.keys,
            "bytes": self.counts.bytes,
            "encode_us": {"n": us.len(), "p50": pct(50), "p95": pct(95)},
        })
    }
}

#[cfg(test)]
mod tests {
    use salsa_proto::display::{DisplayMessage, EpochReason};

    use super::*;

    fn apply(model: &mut Model, ms: Vec<DisplayMessage>) {
        for m in ms {
            model.apply(&m).unwrap();
        }
    }

    fn epoch(w: u16, h: u16) -> Vec<DisplayMessage> {
        vec![
            DisplayMessage::Epoch {
                epoch: 1,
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

    fn kinds(samples: &[Sample]) -> Vec<&'static str> {
        samples
            .iter()
            .map(|s| match s {
                Sample::Size { .. } => "size",
                Sample::Video { key: true, .. } => "key",
                Sample::Video { key: false, .. } => "delta",
                Sample::Stopped => "stopped",
            })
            .collect()
    }

    #[test]
    fn the_track_starts_at_the_first_picture_and_sends_changes_and_a_key_frame_a_minute() {
        let start = Instant::now();
        let at = |ms: u64| start + std::time::Duration::from_millis(ms);
        let mut model = Model::default();
        let mut track = Track::new(start);
        // No picture yet: nothing.
        assert!(track.tick(at(500), &model, &[]).unwrap().is_empty());
        apply(&mut model, epoch(64, 32));
        apply(&mut model, fill([255, 0, 0], 64, 32, 1));
        track.changed();
        let first = track.tick(at(1000), &model, &[]).unwrap();
        assert_eq!(kinds(&first), ["size", "key"]);
        assert_eq!(
            first[0],
            Sample::Size {
                width: 64,
                height: 32,
                codec: CODEC,
            }
        );
        // Unchanged: nothing until the minute's key frame.
        assert!(track.tick(at(1500), &model, &[]).unwrap().is_empty());
        apply(&mut model, fill([0, 0, 255], 64, 32, 2));
        track.changed();
        assert_eq!(
            kinds(&track.tick(at(2000), &model, &[]).unwrap()),
            ["delta"]
        );
        assert!(track.tick(at(60_500), &model, &[]).unwrap().is_empty());
        assert_eq!(
            kinds(&track.tick(at(61_000), &model, &[]).unwrap()),
            ["key"]
        );
        assert_eq!(
            (track.counts.pictures, track.counts.keys),
            (3, 2),
            "{:?}",
            track.json()
        );
        assert_eq!(track.json()["size"], serde_json::json!([64, 32]));
    }

    /// The track greys a field from before its first
    /// key, then what each agent screen greyed (the field where it moved, the echo where it was
    /// found), until a screen that greyed nothing; the picture is sent again at each change.
    #[test]
    fn the_track_greys_what_the_agents_screens_greyed() {
        let start = Instant::now();
        let at = |ms: u64| start + std::time::Duration::from_millis(ms);
        let mut model = Model::default();
        apply(&mut model, epoch(128, 64));
        apply(&mut model, fill([255, 255, 255], 128, 64, 1));
        let mut track = Track::new(start);
        let mut greying = crate::greying::Greying::default();
        let mut sent = track.tick(at(0), &model, &greying.rects()).unwrap();
        let rect = |x, y, width| Rect {
            x,
            y,
            width,
            height: 16,
        };
        let screen = (vec![rect(16, 16, 96)], vec![rect(24, 16, 32)]);
        let steps = [
            (Some(rect(16, 40, 96)), None),
            (None, Some(screen.clone())),
            (None, Some(screen)),
            (None, Some((Vec::new(), Vec::new()))),
        ];
        for (n, (typed, screen)) in steps.into_iter().enumerate() {
            if let Some(field) = typed {
                greying.typing(field);
                greying.typing(field);
            }
            if let Some((fields, found)) = screen {
                greying.observed(&fields, &[], found);
            }
            let t = at(500 * (n as u64 + 1));
            sent.extend(track.tick(t, &model, &greying.rects()).unwrap());
        }
        // The same screen again sent nothing.
        assert_eq!(kinds(&sent), ["size", "key", "delta", "delta", "delta"]);
        let mut stream = crate::audit::decoding::Stream::new();
        let points = [(64, 48), (90, 24), (40, 24), (64, 4)];
        let (g, w) = (crate::observe::BLANK_RGB[0], 255);
        let want = [[w, w, w, w], [g, w, w, w], [w, g, g, w], [w, w, w, w]];
        let videos = sent.iter().filter_map(|s| match s {
            Sample::Video { data, .. } => Some(data),
            _ => None,
        });
        for (n, (data, want)) in videos.zip(want).enumerate() {
            let picture = stream.decode(data).unwrap();
            for ((x, y), want) in points.into_iter().zip(want) {
                let mut px = Vec::new();
                picture.rgba_row(x, y, 1, &mut px);
                assert!(
                    px[0].abs_diff(want) <= 12,
                    "picture {n}: ({x}, {y}) is {}, want {want}",
                    px[0]
                );
            }
        }
    }

    #[test]
    fn a_large_desktop_is_fitted_into_the_watch_box() {
        let mut model = Model::default();
        apply(&mut model, epoch(2560, 1440));
        apply(&mut model, fill([9, 9, 9], 2560, 1440, 1));
        let start = Instant::now();
        let mut track = Track::new(start);
        let first = track.tick(start, &model, &[]).unwrap();
        assert_eq!(
            first[0],
            Sample::Size {
                width: 1280,
                height: 720,
                codec: CODEC,
            }
        );
    }
}
