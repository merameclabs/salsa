//! The edge ⇄ `salsa encode` channel ([`Channel::Encode`](crate::Channel::Encode)): `salsa
//! encode`'s fd 3. The edge sends only these fixed messages: `salsa encode`
//! never receives a byte the target sent. Its access units go to the edge, never through
//! `salsa frame`.

use serde::{Deserialize, Serialize};

use crate::Message;

/// The edge ⇄ `salsa encode` channel's version. Version 2 added the rungs: [`Rung`],
/// [`Level`], [`ToEncode::Start`] and [`ToEncode::Stop`], and `rung` on every per-rung message.
/// Version 3 added [`FromEncode::Config`]'s `color` ([`VideoColor`]). Version 4
/// added [`ToEncode::Input`]. Version 5
/// added [`ToEncode::Rate`]. Version 6 added
/// [`FromEncode::Frame`]'s `layer`. Version 7 added its `droppable`, for streams whose access
/// units don't say it in a header the edge reads, and [`ToEncode::Codec`]. Version 8 added its
/// `coded`, and [`FromEncode::Settled`]. Version 9 added [`ToEncode::Exact`] and
/// [`ToEncode::Sharpen`]. Version 10 added [`ToEncode::Pressed`]. Version 11 added
/// [`ToEncode::Pace`]. The GPU encode broker speaks this channel too, one per attached session.
pub const ENCODE_IPC_VERSION: u32 = 11;

/// The most rects a [`FromEncode::Frame`]'s `coded` names (SWP's `VideoFrame.coded` takes as
/// many).
pub const MAX_CODED: usize = 64;

/// How a stream's YUV maps to RGB, which the edge copies into each slot's
/// SWP `VideoConfig.color`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VideoColor {
    /// BT.709 at full range, sRGB's VUI: `salsa encode`'s.
    #[default]
    Bt709Full,
    /// BT.601 (SMPTE 170M) at limited range: NVENC's conversion of RGB input, and the GPU
    /// broker's software stand-in's.
    Bt601Limited,
}

impl VideoColor {
    /// Its name in SWP and the stats: `bt709-full` or `bt601-limited`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Bt709Full => "bt709-full",
            Self::Bt601Limited => "bt601-limited",
        }
    }
}

/// A codec a session's streams may be made in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VideoCodec {
    /// AV1, Main profile, 8 bits, 4:2:0: `salsa encode`'s.
    Av1,
    /// H.264: NVENC's, and `salsa encode`'s where it is built with its H.264 encoder.
    H264,
}

impl VideoCodec {
    /// Its name in SWP's `video` lists and the stats: `av1` or `h264`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Av1 => "av1",
            Self::H264 => "h264",
        }
    }
}

/// A desktop session's encoders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Rung {
    /// The opener's own: fitted into [`NATIVE_BOX`], one temporal layer, every picture while a
    /// person gives input ([`ToEncode::Input`]), else at most 15 access units a second of text;
    /// on a link its `Rate` holds under the rule, `salsa encode` may make fewer pictures, then a
    /// smaller one (a new `Config`).
    Native,
    /// Shared by every other V viewer: fitted into [`WATCH_BOX`], at most 30 access units a
    /// second (15 at [`Level::HalfRate`]), three temporal layers (two on NVENC).
    Watch,
}

impl Rung {
    pub const ALL: [Rung; 2] = [Rung::Native, Rung::Watch];

    /// Its place in [`Rung::ALL`], for per-rung arrays.
    pub fn index(self) -> usize {
        match self {
            Self::Native => 0,
            Self::Watch => 1,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Watch => "watch",
        }
    }

    /// The box its picture is fitted into, landscape.
    pub fn fit_box(self) -> (u16, u16) {
        match self {
            Self::Native => NATIVE_BOX,
            Self::Watch => WATCH_BOX,
        }
    }
}

/// A started rung's rate. The native rung runs at [`Level::Full`] only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Level {
    /// The watch rung: at most 30 access units a second, at the bitrate rule's rate for its size.
    Full,
    /// The watch rung: at most 15 a second, at half that bitrate.
    HalfRate,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::HalfRate => "half_rate",
        }
    }

    /// The watch rung's access units a second at this level.
    pub const fn fps(self) -> u32 {
        match self {
            Self::Full => 30,
            Self::HalfRate => 15,
        }
    }
}

/// The pixels a second one encode unit stands for: 640 × 360 at 30 frames a second.
pub const UNIT: u64 = 640 * 360 * 30;

/// The encode units a stream costs: cost(w, h, fps) = max(1, ⌈w · h · fps /
/// 6,912,000⌉). The edge's frame budget counts them, and `salsa gpu bench` reports them.
pub fn cost(width: u16, height: u16, fps: u32) -> u32 {
    let pixels = u64::from(width) * u64::from(height) * u64::from(fps);
    pixels.div_ceil(UNIT).max(1) as u32
}

/// The native rung's box: H.264's largest picture, 3840 × 2160.
pub const NATIVE_BOX: (u16, u16) = (3840, 2160);
/// The watch rung's box: 1920 × 1080.
pub const WATCH_BOX: (u16, u16) = (1920, 1080);

/// How a surface becomes an encoded picture (the whole-factor fit; it is here, with
/// the box a parameter, so that the edge's frame budget knows a rung's picture before the rung
/// starts).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    /// The surface.
    pub width: u16,
    pub height: u16,
    /// The scale: each picture pixel is the mean of an f × f block.
    pub scale: u16,
    /// The picture: ⌈W / f⌉ × ⌈H / f⌉.
    pub picture_width: u16,
    pub picture_height: u16,
    /// The encoded frame: the picture padded to even sides, and to at least 16 × 16.
    pub coded_width: u16,
    pub coded_height: u16,
}

impl Geometry {
    /// A `width` × `height` surface's on the native rung: fitted into [`NATIVE_BOX`].
    pub fn of(width: u16, height: u16) -> Self {
        Self::fit(width, height, NATIVE_BOX)
    }

    /// A `width` × `height` surface's in `fit_box` (landscape; upright, W < H, takes it turned):
    /// the smallest integer f ≥ 1 that fits ⌈W / f⌉ × ⌈H / f⌉ in it.
    pub fn fit(width: u16, height: u16, fit_box: (u16, u16)) -> Self {
        let (long, short) = (u32::from(fit_box.0), u32::from(fit_box.1));
        let (bw, bh) = if width >= height {
            (long, short)
        } else {
            (short, long)
        };
        let (w, h) = (u32::from(width), u32::from(height));
        let scale = (1..)
            .find(|f| w.div_ceil(*f) <= bw && h.div_ceil(*f) <= bh)
            .expect("f = W fits");
        let (pw, ph) = (w.div_ceil(scale), h.div_ceil(scale));
        let coded = |side: u32| side.next_multiple_of(2).max(16) as u16;
        Self {
            width,
            height,
            scale: scale as u16,
            picture_width: pw as u16,
            picture_height: ph as u16,
            coded_width: coded(pw),
            coded_height: coded(ph),
        }
    }
}

/// The largest access unit `salsa encode` sends. A bigger one is never sent: the encoder is
/// rebuilt with a higher QP floor and the picture encoded again.
pub const MAX_ACCESS_UNIT: usize = 3 * 1024 * 1024;

/// Edge → `salsa encode`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToEncode {
    /// The session's streams are made in `codec` from the next stream on: sent before a rung's
    /// `Start`, and only when it isn't the encoder's own first choice. An encoder that doesn't
    /// make it fails (`encoder failed`).
    Codec {
        codec: VideoCodec,
    },
    /// Start `rung` at `level`, or change a started rung's level. The native
    /// rung takes [`Level::Full`] only.
    Start {
        rung: Rung,
        level: Level,
    },
    /// Drop `rung`'s encoder: nothing more from it until a `Start`.
    Stop {
        rung: Rung,
    },
    /// `rung`'s next access unit is a key frame.
    Keyframe {
        rung: Rung,
    },
    /// true: make no access unit on `rung` (it isn't wanted, or its one viewer is congested);
    /// false: go on.
    Hold {
        rung: Rung,
        held: bool,
    },
    /// The dev stats: `salsa encode` answers [`FromEncode::Reply`] with the same `id`.
    Query {
        id: u64,
    },
    Shutdown,
    /// A person's key or pointer event went to the target just now: the native rung's pictures go
    /// at once for a while after it, unpaced. The edge
    /// sends at most one per 50 ms.
    Input,
    /// The edge's rate control: `rung`'s encoder targets at most `bps` from its next
    /// access unit (and never more than the bitrate rule), retargeted as it goes, with no
    /// IDR. The edge sends it for the native rung, from its viewer's link.
    Rate {
        rung: Rung,
        bps: u32,
    },
    /// `rung`'s one viewer is sent the still screen's pixels as they are, over the video
    /// (`on`), or no longer is. While it is, the rung refines nothing on its own: most of a
    /// still screen comes exact, and a refinement of that is bytes the exact parts then cover.
    /// It refines when the edge says what is left to ([`ToEncode::Sharpen`]).
    Exact {
        rung: Rung,
        on: bool,
    },
    /// What the viewer has exact since the last one (`exact`, at most [`MAX_EXACT`] rects of
    /// surface pixels) needs no refinement; whatever else of `rung`'s picture changed is
    /// refined now, as a rung that isn't told [`ToEncode::Exact`] refines by itself.
    Sharpen {
        rung: Rung,
        exact: Vec<crate::picture::Rect>,
    },
    /// The controller holds a pointer button down (`on`), or let go: what moves while one is
    /// held is a drag, which nobody reads a pixel of until it is dropped. The edge sends it
    /// when that changes.
    Pressed {
        on: bool,
    },
    /// `rung`'s one viewer shows its pictures late (SWP's `VideoLate`: a decoder or a page
    /// that doesn't keep up with the stream): from now its access units with new content are at
    /// least `interval_ms` apart, each the newest picture, and the pictures between are never
    /// made. The interval narrows again by itself ([`pace::after`]) until the rung makes every
    /// picture again. The edge sends it for the native rung, at each `VideoLate` it counts.
    Pace {
        rung: Rung,
        interval_ms: u16,
    },
}

/// The native rung's pace for a viewer that shows its pictures late: what the edge and `salsa
/// encode` both reckon, so that the edge knows the interval in force without being told.
///
/// - **Down:** each `VideoLate` the edge counts widens the interval between access units by
///   [`STEP`](pace::STEP), from the one in force (or [`FULL`](pace::FULL), a 30 a second
///   stream's), to at most [`MOST`](pace::MOST). A viewer that is still late after it says so
///   again, a fifth of a second later, and the interval widens again: three steps halve the
///   pictures.
/// - **Back:** the interval narrows by a tenth each second with no `VideoLate`
///   ([`BACK`](pace::BACK)), and at [`FULL`](pace::FULL) it is gone: the rung makes every
///   picture the desktop draws again. A viewer that can't show that many says so within a
///   quarter of a second of being late, so a machine that stays slow is tried again every few
///   seconds, each try a few pictures late by a frame or two.
pub mod pace {
    use std::time::Duration;

    /// A 30 a second stream's interval: where the first step starts from, and where a pace
    /// that narrowed back to it ends.
    pub const FULL: Duration = Duration::from_micros(33_333);
    /// How much a `VideoLate` widens the interval.
    pub const STEP: f64 = 1.25;
    /// The widest interval: 10 pictures a second.
    pub const MOST: Duration = Duration::from_millis(100);
    /// What is left of the interval after each second without a `VideoLate`.
    pub const BACK: f64 = 0.9;

    /// The interval in force `elapsed` after it was set to `set`; none once it has narrowed
    /// to [`FULL`].
    pub fn after(set: Duration, elapsed: Duration) -> Option<Duration> {
        let now = set.mul_f64(BACK.powf(elapsed.as_secs_f64()));
        (now > FULL).then_some(now)
    }

    /// The interval a `VideoLate` sets, from the one in force (`after`'s).
    pub fn wider(in_force: Option<Duration>) -> Duration {
        in_force.unwrap_or(FULL).max(FULL).mul_f64(STEP).min(MOST)
    }
}

/// The most rects a [`ToEncode::Sharpen`] names.
pub const MAX_EXACT: usize = 256;

/// `salsa encode` → edge.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromEncode {
    /// A rung's new stream, sent at each new encoder of a new geometry (or a start) before its
    /// first IDR. `color` is how its YUV maps to RGB.
    Config {
        rung: Rung,
        codec: String,
        width: u16,
        height: u16,
        picture_width: u16,
        picture_height: u16,
        color: VideoColor,
    },
    /// One access unit of `rung`'s, of the `Config`'s codec (an AV1 temporal unit; an H.264 one
    /// in Annex B form), 1..=[`MAX_ACCESS_UNIT`] bytes. `frame` counts from 1
    /// per session, across both rungs; `source` is the newest display `FrameEnd.frame` in the
    /// picture; `layer` is its temporal layer (its temporal id, 0 for a key frame and the base
    /// layer): the edge drops a congested watcher's upper layers by it. `droppable`: no later
    /// access unit refers to it (the watch rung's top layer), so a viewer may miss it alone.
    Frame {
        rung: Rung,
        frame: u64,
        source: u64,
        key: bool,
        layer: u8,
        droppable: bool,
        refine: bool,
        data: Vec<u8>,
        /// The parts of the picture it codes, where its encoder was told which (at most
        /// [`MAX_CODED`] rects of picture pixels): everywhere else it decodes to what the access
        /// unit before it does. `None`: the whole picture.
        coded: Option<Vec<crate::picture::Rect>>,
    },
    /// The rung's picture is as sharp as its stream makes it, and still: its last access unit
    /// shows display frame `source`, and no refinement is left. Sent once each time that comes
    /// true; the next `Frame` of the rung ends it.
    Settled { rung: Rung, source: u64 },
    /// The answer to `Query{id}`: a JSON object.
    Reply { id: u64, json: String },
}

impl std::fmt::Debug for FromEncode {
    // An access unit is an encoded picture: its size is enough.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Config {
                rung,
                codec,
                width,
                height,
                picture_width,
                picture_height,
                color,
            } => f
                .debug_struct("Config")
                .field("rung", rung)
                .field("codec", codec)
                .field("width", width)
                .field("height", height)
                .field("picture_width", picture_width)
                .field("picture_height", picture_height)
                .field("color", color)
                .finish(),
            Self::Frame {
                rung,
                frame,
                source,
                key,
                layer,
                droppable,
                refine,
                data,
                coded,
            } => f
                .debug_struct("Frame")
                .field("rung", rung)
                .field("frame", frame)
                .field("source", source)
                .field("key", key)
                .field("layer", layer)
                .field("droppable", droppable)
                .field("refine", refine)
                .field("data_len", &data.len())
                .field("coded", &coded.as_ref().map(Vec::len))
                .finish(),
            Self::Settled { rung, source } => f
                .debug_struct("Settled")
                .field("rung", rung)
                .field("source", source)
                .finish(),
            Self::Reply { id, json } => f
                .debug_struct("Reply")
                .field("id", id)
                .field("json", json)
                .finish(),
        }
    }
}

impl Message for ToEncode {}
impl Message for FromEncode {}

#[cfg(test)]
mod tests {
    use super::*;

    /// A late viewer's pace: each step a quarter wider, to 10 pictures a second at most, and
    /// back by a tenth a second until it is gone.
    #[test]
    fn a_pace_widens_by_steps_and_narrows_back_to_none() {
        use std::time::Duration;
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let first = pace::wider(None);
        assert!((ms(first) - 41.67).abs() < 0.01, "{first:?}");
        let second = pace::wider(Some(first));
        assert!((ms(second) - 52.08).abs() < 0.01, "{second:?}");
        // Never wider than the most, from wherever.
        assert_eq!(pace::wider(Some(Duration::from_millis(90))), pace::MOST);
        assert_eq!(pace::wider(Some(pace::MOST)), pace::MOST);
        // An interval under a 30 a second stream's counts as that.
        assert_eq!(pace::wider(Some(Duration::from_millis(5))), first);
        // Back: a tenth a second, and gone at the full rate (the first step's after 2.1 s, the
        // most after 10.4 s).
        assert_eq!(pace::after(first, Duration::ZERO), Some(first));
        let later = pace::after(first, Duration::from_secs(1)).unwrap();
        assert!((ms(later) - 37.5).abs() < 0.01, "{later:?}");
        assert!(pace::after(first, Duration::from_millis(2100)).is_some());
        assert_eq!(pace::after(first, Duration::from_millis(2200)), None);
        assert!(pace::after(pace::MOST, Duration::from_millis(10_400)).is_some());
        assert_eq!(pace::after(pace::MOST, Duration::from_millis(10_500)), None);
    }

    #[test]
    fn rungs_fit_their_boxes_by_whole_factors() {
        let g = |w, h, rung: Rung| {
            let g = Geometry::fit(w, h, rung.fit_box());
            (g.scale, g.picture_width, g.picture_height)
        };
        // Native: the whole-factor fit.
        assert_eq!(g(2560, 1440, Rung::Native), (1, 2560, 1440));
        assert_eq!(g(3840, 2160, Rung::Native), (1, 3840, 2160));
        assert_eq!(g(4096, 2160, Rung::Native), (2, 2048, 1080));
        assert_eq!(
            Geometry::of(4096, 2160),
            Geometry::fit(4096, 2160, NATIVE_BOX)
        );
        // Watch: 1920 × 1080, upright turned.
        assert_eq!(g(2560, 1440, Rung::Watch), (2, 1280, 720));
        assert_eq!(g(1920, 1080, Rung::Watch), (1, 1920, 1080));
        assert_eq!(g(1024, 768, Rung::Watch), (1, 1024, 768));
        assert_eq!(g(1080, 1920, Rung::Watch), (1, 1080, 1920));
        assert_eq!(g(3840, 2160, Rung::Watch), (2, 1920, 1080));
        assert_eq!(g(1921, 1080, Rung::Watch), (2, 961, 540));
        // Coded sides: even, at least 16.
        let tiny = Geometry::fit(7, 3, WATCH_BOX);
        assert_eq!((tiny.coded_width, tiny.coded_height), (16, 16));
        assert_eq!(Rung::Watch.name(), "watch");
        assert_eq!(Level::HalfRate.name(), "half_rate");
        assert_eq!((Level::Full.fps(), Level::HalfRate.fps()), (30, 15));
    }

    #[tokio::test]
    async fn encode_config_carries_its_color() {
        // Config says how its stream's YUV maps to RGB, since version 3.
        // (`ipc_channels_check_versions` pins the version itself.)
        const { assert!(ENCODE_IPC_VERSION >= 3) };
        assert_eq!(VideoColor::default(), VideoColor::Bt709Full);
        assert_eq!(VideoColor::Bt709Full.name(), "bt709-full");
        assert_eq!(VideoColor::Bt601Limited.name(), "bt601-limited");
        let (a, b) = crate::IpcSocket::pair().unwrap();
        let b = crate::IpcSocket::from_owned(b).unwrap();
        for color in [VideoColor::Bt709Full, VideoColor::Bt601Limited] {
            let config = FromEncode::Config {
                rung: Rung::Watch,
                codec: "avc1.640028".into(),
                width: 1920,
                height: 1080,
                picture_width: 1920,
                picture_height: 1080,
                color,
            };
            a.send(&config).await.unwrap();
            assert_eq!(b.recv::<FromEncode>().await.unwrap(), Some(config.clone()));
            assert!(format!("{config:?}").contains(&format!("color: {color:?}")));
        }
    }
}
