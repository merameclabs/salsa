//! `salsa gpu check`: whether a backend works on this machine, and what it
//! produces. The checks run in-process on the broker's own backends, unsandboxed: `load`, `caps`,
//! `zeroing`, `colour`, `stream`, `keyframe`, `layers`, `cap` and `refine`, in that order.

use std::sync::Arc;

use salsa_encode::av1::{obu, obus};
use salsa_encode::backend::{AccessUnit, Backend, Picture, Settings};
use salsa_encode::picture::{Geometry, Memfd};
use salsa_encode::stream::Stream;
use salsa_h264::bits::BitReader;
use salsa_h264::nal::{self, kind};
use salsa_ipc::encode::{FromEncode, Level, Rung};
use salsa_ipc::picture::Rect;
use serde_json::json;

use crate::nvenc::Nvenc;
use crate::pool::{Pool, Surface, classes};
use crate::software::Software;
use crate::{Device, shared_for};

/// What a backend's stream must be. The software stand-in's is `salsa encode`'s own, AV1 from
/// libaom: Main profile, 8 bits. NVENC's is H.264 High with CABAC: its SPS's `profile_idc`, CABAC
/// or not, and its codec string's start.
#[derive(Debug, Clone, Copy)]
pub enum Expect {
    Av1,
    H264 {
        profile_idc: u8,
        cabac: bool,
        codec: &'static str,
    },
}

/// Why a build without Salsa's H.264 decoder leaves an H.264 stream undecoded.
const NO_H264: &str = "this build has no H.264 decoder (the cargo feature `h264`)";

/// A backend `salsa gpu` can check and bench.
pub trait Tool: Device {
    fn expect(&self) -> Expect;
    /// The `caps` check: the detail, or why it fails.
    fn caps(&self) -> Result<String, String>;
    /// The `zeroing` check: a surface of each class, filled with 0xFF and given back, reads back
    /// all zero when taken again.
    fn zeroing(&self) -> Result<String, String>;
    /// The `cap` check's access-unit cap: one the noisy picture's first access unit is over at QP
    /// floor 0, so that the check sees the rung rebuilt. 32 KiB, unless the backend's
    /// rate control holds every unit under that already.
    fn check_cap(&self) -> usize {
        CAP
    }
}

/// The `cap` check's cap.
pub const CAP: usize = 32 * 1024;

impl Tool for Software {
    fn expect(&self) -> Expect {
        Expect::Av1
    }

    fn caps(&self) -> Result<String, String> {
        Ok(
            "libaom, the stand-in: AV1 Main, RGBA input, pictures up to 3840x2400 both ways; \
            temporal SVC: supported"
                .into(),
        )
    }

    fn zeroing(&self) -> Result<String, String> {
        zeroing(
            self.pool(),
            |s| s.0.fill(0xFF),
            |s| Ok(s.0.iter().all(|&b| b == 0)),
        )
    }
}

impl Tool for Nvenc {
    /// Half the check rung's one-frame VBV: NVENC's CBR holds each access unit to about the VBV
    /// (bitrate / 30 bits: 14.8 KB at 1280 × 720), under 32 KiB, so 32 KiB would never rebuild it
    /// (seen on the L4).
    fn check_cap(&self) -> usize {
        (settings(1).bitrate / 30 / 8 / 2) as usize
    }

    fn expect(&self) -> Expect {
        Expect::H264 {
            profile_idc: 100,
            cabac: true,
            codec: "avc1.64",
        }
    }

    fn caps(&self) -> Result<String, String> {
        let c = self.caps;
        // Both ways: 3840 × 2400 landscape and 2400 × 3840 portrait.
        if c.max.0 < 3840 || c.max.1 < 3840 {
            return Err(format!(
                "pictures up to {}x{}: 3840x2400 both ways needs 3840 on each side",
                c.max.0, c.max.1
            ));
        }
        Ok(format!(
            "H.264 High, ABGR input, pictures {}x{} to {}x{}; temporal SVC: {}",
            c.min.0,
            c.min.1,
            c.max.0,
            c.max.1,
            if c.temporal_svc {
                "supported"
            } else {
                "not supported"
            }
        ))
    }

    fn zeroing(&self) -> Result<String, String> {
        let stream = self.ctx.default_stream();
        zeroing(
            self.pool(),
            |s| {
                let ones = vec![0xFFu8; s.0.len()];
                let _ = stream.memcpy_htod(&ones, &mut s.0);
                let _ = stream.synchronize();
            },
            |s| {
                let mut back = vec![1u8; s.0.len()];
                stream
                    .memcpy_dtoh(&s.0, &mut back)
                    .map_err(|e| format!("{e:?}"))?;
                stream.synchronize().map_err(|e| format!("{e:?}"))?;
                Ok(back.iter().all(|&b| b == 0))
            },
        )
    }
}

fn zeroing<S: Surface>(
    pool: &Pool<S>,
    fill: impl Fn(&mut S),
    zero: impl Fn(&S) -> Result<bool, String>,
) -> Result<String, String> {
    let before = pool.stats().zeroed;
    for class in classes() {
        let mut s = pool.take(class)?;
        fill(&mut s);
        pool.give(class, s);
        let s = pool.take(class)?;
        let ok = zero(&s);
        pool.give(class, s);
        if !ok? {
            return Err(format!(
                "a {}x{} surface taken again wasn't zero",
                class.width, class.height
            ));
        }
    }
    Ok(format!(
        "{} surfaces filled, given back and taken again: all zero",
        pool.stats().zeroed - before
    ))
}

/// One check's outcome.
#[derive(Debug, Clone)]
pub struct Check {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

/// The checks' report.
#[derive(Debug, Clone)]
pub struct Report {
    pub checks: Vec<Check>,
    /// The colour the stream decodes to, from its sequence header (AV1) or its VUI (H.264):
    /// `bt601-limited`, `bt709-full`, or what else it says.
    pub color: String,
    /// The watch rung's temporal layers: 2, or 1 without temporal SVC.
    pub layers: u8,
}

impl Report {
    pub fn ok(&self) -> bool {
        self.checks.iter().all(|c| c.ok)
    }

    /// `--json`'s object, but the device's keys, which the caller adds.
    pub fn json(&self) -> serde_json::Value {
        json!({
            "color": self.color,
            "layers": self.layers,
            "checks": self.checks.iter().map(|c| json!({"name": c.name, "ok": c.ok, "detail": c.detail})).collect::<Vec<_>>(),
            "ok": self.ok(),
        })
    }
}

/// A sealed memfd holding `rgba`, `w` × `h`, as `salsa frame` makes them.
pub fn memfd(rgba: &[u8], w: u16, h: u16) -> Result<Memfd, String> {
    Memfd::check(memfd_fd(rgba)?, w, h)
}

fn whole(w: u16, h: u16) -> Vec<Rect> {
    vec![Rect {
        x: 0,
        y: 0,
        width: w,
        height: h,
    }]
}

/// The colour check's patches: black, white, red, green, blue, yellow, grey 128 and grey 64.
pub const PATCHES: [(&str, [u8; 3]); 8] = [
    ("black", [0, 0, 0]),
    ("white", [255, 255, 255]),
    ("red", [255, 0, 0]),
    ("green", [0, 255, 0]),
    ("blue", [0, 0, 255]),
    ("yellow", [255, 255, 0]),
    ("grey 128", [128, 128, 128]),
    ("grey 64", [64, 64, 64]),
];

/// 1280 × 720, eight vertical patches of 160 columns.
fn patches() -> Vec<u8> {
    let mut out = Vec::with_capacity(1280 * 720 * 4);
    for _ in 0..720 {
        for (_, c) in PATCHES {
            for _ in 0..160 {
                out.extend([c[0], c[1], c[2], 255]);
            }
        }
    }
    out
}

/// Noise, opaque: the `cap` check's picture. Each pixel is mid-grey plus noise of ±48 in each
/// channel: near QP 0 every access unit is far over the check's cap, and a higher QP floor
/// quantizes the noise away, which full-range noise would not let every encoder do.
fn noise(w: u16, h: u16) -> Vec<u8> {
    let mut x = 0x9E37_79B9u32;
    (0..usize::from(w) * usize::from(h) * 4)
        .map(|i| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            if i % 4 == 3 { 255 } else { (80 + x % 97) as u8 }
        })
        .collect()
}

/// A rung's settings for a 1280 × 720 picture: the bitrate rule.
fn settings(layers: u8) -> Settings {
    let g = Geometry::fit(1280, 720, Rung::Native.fit_box());
    Settings {
        qp_floor: 0,
        bitrate: salsa_encode::backend::bitrate(&g),
        max_fps: 30.0,
        layers,
        qp: None,
    }
}

/// The NAL unit types of an access unit.
fn types(au: &[u8]) -> Vec<u8> {
    nal::split(au)
        .map(|n| n.iter().map(|n| n.kind()).collect())
        .unwrap_or_default()
}

/// Whether NAL unit types `t` are a key frame's: an SPS, a PPS, then an IDR.
fn sps_pps_idr(t: &[u8]) -> bool {
    t.first() == Some(&kind::SPS) && t.get(1) == Some(&kind::PPS) && t.contains(&kind::IDR)
}

/// A slice's `slice_type`, from its header.
fn slice_type(nal: &[u8]) -> Option<u32> {
    let rbsp = nal::unescape(nal.get(1..)?);
    let mut r = BitReader::new(&rbsp);
    r.ue().ok()?;
    r.ue().ok()
}

/// A PPS's `entropy_coding_mode_flag`.
fn cabac(nal: &[u8]) -> Option<bool> {
    let rbsp = nal::unescape(nal.get(1..)?);
    let mut r = BitReader::new(&rbsp);
    r.ue().ok()?;
    r.ue().ok()?;
    r.flag().ok()
}

/// An access unit's SPS and the VUI's video signal: (profile_idc, (video_format, full range,
/// colour)).
fn sps_of(au: &[u8]) -> Option<(u8, salsa_h264::sps::VideoSignal)> {
    let nals = nal::split(au).ok()?;
    let sps = nals.iter().find(|n| n.kind() == kind::SPS)?;
    let sps = salsa_h264::sps::Sps::parse(sps.bytes).ok()?;
    Some((sps.profile_idc, sps.vui?.video_signal?))
}

/// What a stream says of its colour: its matrix (a CICP number), if it names one, and its range.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Signal {
    matrix: Option<u32>,
    full: bool,
}

impl Signal {
    fn of_vui(signal: &salsa_h264::sps::VideoSignal) -> Self {
        Self {
            matrix: signal.colour.map(|c| u32::from(c.2)),
            full: signal.video_full_range_flag,
        }
    }

    /// The colour the matrix and the range name.
    fn name(self) -> String {
        match (self.matrix, self.full) {
            (Some(6), false) => "bt601-limited".into(),
            (Some(1), true) => "bt709-full".into(),
            (m, full) => format!(
                "matrix {} {} range",
                m.map_or("unset".into(), |m| m.to_string()),
                if full { "full" } else { "limited" }
            ),
        }
    }

    /// Y′CbCr to RGB with the matrix (BT.601's or BT.709's coefficients) and the range.
    fn to_rgb(self, y: f32, cb: f32, cr: f32) -> [f32; 3] {
        let (kr, kb) = match self.matrix {
            Some(1) => (0.2126, 0.0722),
            _ => (0.299, 0.114),
        };
        let (y, cb, cr) = if self.full {
            (y, cb - 128.0, cr - 128.0)
        } else {
            (
                (y - 16.0) * 255.0 / 219.0,
                (cb - 128.0) * 255.0 / 224.0,
                (cr - 128.0) * 255.0 / 224.0,
            )
        };
        let r = y + 2.0 * (1.0 - kr) * cr;
        let b = y + 2.0 * (1.0 - kb) * cb;
        let g = (y - kr * r - kb * b) / (1.0 - kr - kb);
        [r, g, b]
    }
}

/// Whether an access unit is a key frame's, and what it is made of: for AV1 a temporal delimiter,
/// a sequence header and a frame the encoder says is a key frame; for H.264 an SPS, a PPS, then
/// an IDR.
fn key_shape(expect: Expect, au: &AccessUnit) -> (bool, String) {
    match expect {
        Expect::Av1 => {
            let t: Vec<u8> = obus(&au.data)
                .map(|o| o.iter().map(|o| o.kind).collect())
                .unwrap_or_default();
            let ok = au.key
                && t.first() == Some(&obu::TEMPORAL_DELIMITER)
                && t.get(1) == Some(&obu::SEQUENCE_HEADER)
                && t.iter()
                    .any(|t| [obu::FRAME, obu::FRAME_HEADER].contains(t));
            (ok, format!("OBU types {t:?}"))
        }
        Expect::H264 { .. } => {
            let t = types(&au.data);
            (sps_pps_idr(&t), format!("NAL types {t:?}"))
        }
    }
}

/// A decoded picture's planes.
struct Yuv {
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
    strides: (usize, usize, usize),
    /// What its stream says of its colour, where the decoder tells.
    signal: Option<Signal>,
}

/// The decoder for a backend's stream.
enum Decode {
    Av1(salsa_aom::Decoder),
    #[cfg(feature = "h264")]
    H264(Box<openh264::decoder::Decoder>),
}

impl Decode {
    /// `None`: this build has no decoder for the stream ([`NO_H264`]).
    fn new(expect: Expect) -> Result<Option<Self>, String> {
        match expect {
            Expect::Av1 => Ok(Some(Self::Av1(salsa_aom::Decoder::new()?))),
            #[cfg(feature = "h264")]
            Expect::H264 { .. } => Ok(Some(Self::H264(Box::new(
                openh264::decoder::Decoder::new().map_err(|e| e.to_string())?,
            )))),
            #[cfg(not(feature = "h264"))]
            Expect::H264 { .. } => Ok(None),
        }
    }

    /// The picture an access unit decodes to, if it shows one.
    fn decode(&mut self, au: &[u8]) -> Result<Option<Yuv>, String> {
        match self {
            Self::Av1(d) => {
                let p = d.decode(au)?;
                Ok(Some(Yuv {
                    strides: (p.width, p.width.div_ceil(2), p.width.div_ceil(2)),
                    signal: Some(Signal {
                        matrix: Some(p.matrix),
                        full: p.full_range,
                    }),
                    y: p.y,
                    u: p.u,
                    v: p.v,
                }))
            }
            #[cfg(feature = "h264")]
            Self::H264(d) => {
                use openh264::formats::YUVSource;
                let Some(yuv) = d.decode(au).map_err(|e| e.to_string())? else {
                    return Ok(None);
                };
                Ok(Some(Yuv {
                    strides: yuv.strides(),
                    signal: None,
                    y: yuv.y().to_vec(),
                    u: yuv.u().to_vec(),
                    v: yuv.v().to_vec(),
                }))
            }
        }
    }
}

/// Runs the checks on `device`. `load` passed already: the caller loaded it.
pub fn run<D: Tool>(device: Arc<D>, loaded: String) -> Report {
    let mut checks = vec![Check {
        name: "load",
        ok: true,
        detail: loaded,
    }];
    let mut push = |name, result: Result<String, String>| {
        let (ok, detail) = match result {
            Ok(d) => (true, d),
            Err(d) => (false, d),
        };
        checks.push(Check { name, ok, detail });
    };
    push("caps", device.caps());
    push("zeroing", device.zeroing());
    let mut color = "unknown".to_string();
    push("colour", colour(&device, &mut color));
    push("stream", stream(&device));
    push("keyframe", keyframe(&device));
    let mut layers = 1;
    push("layers", temporal_layers(&device, &mut layers));
    push("cap", cap(&device));
    push("refine", refine(&device));
    Report {
        checks,
        color,
        layers,
    }
}

type Pic<D> = <<D as Device>::Session as Backend>::Picture;

/// A picture of `rgba` (1280 × 720) on a new session of `device`, taken whole.
fn picture<D: Tool>(device: &Arc<D>, rgba: &[u8]) -> Result<Pic<D>, String> {
    let mut backend = device.session(shared_for(device));
    let g = Geometry::fit(1280, 720, Rung::Native.fit_box());
    let mut p = backend
        .picture(Rung::Native, g)
        .map_err(|e| format!("{e:?}"))?;
    let m = memfd(rgba, 1280, 720)?;
    p.update(&m, &whole(1280, 720))
        .map_err(|e| format!("{e:?}"))?;
    Ok(p)
}

fn encode<P: Picture>(p: &mut P, s: &Settings, t: u64, key: bool) -> Result<AccessUnit, String> {
    p.encode(s, t * 33, key)
        .map_err(|e| format!("{e:?}"))?
        .ok_or_else(|| "the encoder made nothing".into())
}

fn colour<D: Tool>(device: &Arc<D>, color: &mut String) -> Result<String, String> {
    // A key frame and 10 refinements, decoded; the last picture is measured.
    let expect = device.expect();
    let mut p = picture(device, &patches())?;
    let s = settings(1);
    let mut aus = vec![encode(&mut p, &s, 0, true)?];
    for t in 1..=10 {
        aus.push(encode(&mut p, &s, t, false)?);
    }
    // An H.264 stream's colour is in its VUI; an AV1 one's the decoder reads.
    let mut signal = match expect {
        Expect::Av1 => None,
        Expect::H264 { .. } => {
            let (_, vui) = sps_of(&aus[0].data).ok_or("the IDR has no SPS with a VUI")?;
            let signal = Signal::of_vui(&vui);
            *color = signal.name();
            Some(signal)
        }
    };
    let Some(mut decoder) = Decode::new(expect)? else {
        return Ok(format!(
            "the stream says {color}; not decoded and not measured: {NO_H264}"
        ));
    };
    let mut worst = (0f32, "");
    let mut means = Vec::new();
    for (i, au) in aus.iter().enumerate() {
        let Some(yuv) = decoder.decode(&au.data)? else {
            continue;
        };
        if let Some(said) = yuv.signal {
            *color = said.name();
            signal = Some(said);
        }
        if i + 1 < aus.len() {
            continue;
        }
        let signal = signal.ok_or("the stream doesn't say its colour")?;
        let (ys, us, vs) = yuv.strides;
        means.clear();
        for (n, (name, want)) in PATCHES.iter().enumerate() {
            let cx = n * 160 + 80;
            let mut sum = [0f32; 3];
            for y in 360 - 32..360 + 32 {
                for x in cx - 32..cx + 32 {
                    let rgb = signal.to_rgb(
                        f32::from(yuv.y[y * ys + x]),
                        f32::from(yuv.u[y / 2 * us + x / 2]),
                        f32::from(yuv.v[y / 2 * vs + x / 2]),
                    );
                    for c in 0..3 {
                        sum[c] += rgb[c].clamp(0.0, 255.0);
                    }
                }
            }
            let mean = sum.map(|v| v / 4096.0);
            for c in 0..3 {
                let off = (mean[c] - f32::from(want[c])).abs();
                if off > worst.0 {
                    worst = (off, name);
                }
            }
            means.push(format!(
                "{name} {:.0},{:.0},{:.0}",
                mean[0], mean[1], mean[2]
            ));
        }
    }
    if means.is_empty() {
        return Err("the decoder decoded no picture of the stream".into());
    }
    if worst.0 > 6.0 {
        return Err(format!(
            "decoded as {color}: {} is off by {:.1} ({})",
            worst.1,
            worst.0,
            means.join("; ")
        ));
    }
    Ok(format!(
        "decoded as {color}, each patch within {:.1} of its source",
        worst.0
    ))
}

fn stream<D: Tool>(device: &Arc<D>) -> Result<String, String> {
    let expect = device.expect();
    let mut p = picture(device, &patches())?;
    let s = settings(1);
    let mut aus = Vec::new();
    for t in 0..10 {
        aus.push(encode(&mut p, &s, t, t == 0)?);
    }
    match expect {
        Expect::Av1 => stream_av1(&aus),
        Expect::H264 {
            profile_idc,
            cabac,
            codec,
        } => stream_h264(&aus, profile_idc, cabac, codec),
    }
}

/// An AV1 stream as a browser's decoder is given it: temporal units of a temporal delimiter and
/// frames, a sequence header on the key frame, Main profile, the colour said, and a codec string
/// that names it.
fn stream_av1(aus: &[AccessUnit]) -> Result<String, String> {
    for (i, au) in aus.iter().enumerate() {
        let obus = obus(&au.data).map_err(|e| format!("temporal unit {i}: {e}"))?;
        if obus.first().map(|o| o.kind) != Some(obu::TEMPORAL_DELIMITER) {
            return Err(format!(
                "temporal unit {i} doesn't start with a temporal delimiter"
            ));
        }
        let known = [
            obu::SEQUENCE_HEADER,
            obu::TEMPORAL_DELIMITER,
            obu::FRAME_HEADER,
            obu::TILE_GROUP,
            obu::FRAME,
        ];
        if let Some(o) = obus.iter().find(|o| !known.contains(&o.kind)) {
            return Err(format!("temporal unit {i} has an OBU of type {}", o.kind));
        }
        if i > 0 && au.key {
            return Err(format!("temporal unit {i} is a key frame nobody asked for"));
        }
    }
    let first = &aus[0];
    let (key, shape) = key_shape(Expect::Av1, first);
    if !key {
        return Err(format!(
            "the first temporal unit is {shape}, not a temporal delimiter, a sequence header and \
            a key frame"
        ));
    }
    let obus = obus(&first.data)?;
    let header = obus
        .iter()
        .find(|o| o.kind == obu::SEQUENCE_HEADER)
        .ok_or("no sequence header")?;
    let profile = header.payload.first().ok_or("an empty sequence header")? >> 5;
    if profile != 0 {
        return Err(format!("seq_profile {profile}, not 0 (Main)"));
    }
    let shown = salsa_aom::Decoder::new()?.decode(&first.data)?;
    let said = (
        shown.primaries,
        shown.transfer,
        shown.matrix,
        shown.full_range,
    );
    if said != (1, 13, 6, false) {
        return Err(format!(
            "the sequence header's colour is {said:?}, not (primaries 1, transfer 13, matrix 6, \
            limited)"
        ));
    }
    let codec = first.codec.clone().unwrap_or_default();
    if !(codec.starts_with("av01.0.") && codec.ends_with("M.08")) {
        return Err(format!("the codec string is {codec}, not av01.0.…M.08"));
    }
    Ok(format!(
        "OBU types 1, 2, 3, 4 and 6 only, one key frame, seq_profile 0, colour 1/13/6/limited, \
        {codec}"
    ))
}

fn stream_h264(
    aus: &[AccessUnit],
    profile_idc: u8,
    with_cabac: bool,
    codec_start: &str,
) -> Result<String, String> {
    for (i, au) in aus.iter().enumerate() {
        if let Some(t) = types(&au.data)
            .into_iter()
            .find(|t| ![kind::SLICE, kind::IDR, kind::SPS, kind::PPS].contains(t))
        {
            return Err(format!("access unit {i} has a NAL unit of type {t}"));
        }
        for n in nal::split(&au.data).map_err(|e| e.to_string())? {
            if matches!(n.kind(), kind::SLICE | kind::IDR)
                && matches!(slice_type(n.bytes), Some(1 | 6))
            {
                return Err(format!("access unit {i} has a B slice"));
            }
        }
    }
    let first = &aus[0].data;
    let t = types(first);
    if !sps_pps_idr(&t) {
        return Err(format!(
            "the first access unit is NAL types {t:?}, not an SPS, a PPS and an IDR"
        ));
    }
    let (profile, signal) = sps_of(first).ok_or("no SPS with a VUI")?;
    if profile != profile_idc {
        return Err(format!("profile_idc {profile}, not {profile_idc}"));
    }
    let pps = nal::split(first)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|n| n.kind() == kind::PPS)
        .and_then(|n| cabac(n.bytes));
    if pps != Some(with_cabac) {
        return Err(format!(
            "entropy_coding_mode_flag {pps:?}, not {with_cabac}"
        ));
    }
    let vui = (
        signal.video_format,
        signal.video_full_range_flag,
        signal.colour,
    );
    if vui != (5, false, Some((1, 13, 6))) {
        return Err(format!(
            "the VUI is {vui:?}, not (5, limited, primaries 1, transfer 13, matrix 6)"
        ));
    }
    let codec = salsa_h264::nal::codec_string(first).unwrap_or_default();
    if !codec.starts_with(codec_start) {
        return Err(format!("the codec string is {codec}, not {codec_start}…"));
    }
    Ok(format!(
        "NAL types 1, 5, 7 and 8 only, no B slices, profile_idc {profile}, {}, VUI 5/limited/1/13/6, {codec}",
        if with_cabac { "CABAC" } else { "CAVLC" }
    ))
}

fn keyframe<D: Tool>(device: &Arc<D>) -> Result<String, String> {
    let mut p = picture(device, &patches())?;
    let s = settings(1);
    for t in 0..5 {
        encode(&mut p, &s, t, t == 0)?;
    }
    let au = encode(&mut p, &s, 5, true)?;
    let (ok, shape) = key_shape(device.expect(), &au);
    if ok {
        Ok(format!("a Keyframe's access unit is {shape}"))
    } else {
        Err(format!("a Keyframe's access unit is {shape}"))
    }
}

fn temporal_layers<D: Tool>(device: &Arc<D>, layers: &mut u8) -> Result<String, String> {
    // The watch rung's: two layers where the backend can, at 30 fps.
    let expect = device.expect();
    let mut p = picture(device, &patches())?;
    let s = settings(2);
    let mut aus = Vec::new();
    let m = memfd(&patches(), 1280, 720)?;
    for t in 0..60u64 {
        // New content each time: a moving band.
        let y = (t as u16 * 8) % 704;
        p.update(
            &m,
            &[Rect {
                x: 0,
                y,
                width: 1280,
                height: 16,
            }],
        )
        .map_err(|e| format!("{e:?}"))?;
        aus.push(encode(&mut p, &s, t, t == 0)?);
    }
    // What the stream itself says an access unit is: H.264's `nal_ref_idc`, and an AV1 temporal
    // unit's layer, the top one of the layers its sequence header names. The decoding below
    // holds it to that.
    let av1_layers = salsa_encode::av1::layers_of(&aus[0].data).unwrap_or(1);
    let droppable: Vec<bool> = aus
        .iter()
        .map(|a| match expect {
            Expect::Av1 => av1_layers > 1 && salsa_encode::av1::layer_of(&a.data) == av1_layers - 1,
            Expect::H264 { .. } => nal::droppable(&a.data),
        })
        .collect();
    if let Some(i) = (0..60).find(|i| aus[*i].droppable != droppable[*i]) {
        return Err(format!(
            "access unit {i}: the encoder says it is {}droppable, and its stream doesn't",
            if aus[i].droppable { "" } else { "not " }
        ));
    }
    let n = droppable.iter().filter(|d| **d).count();
    if n == 0 {
        *layers = 1;
        return Ok("one layer: no access unit is droppable".into());
    }
    *layers = 2;
    if let Some(i) = (1..60).find(|i| droppable[*i] != (i % 2 == 1)) {
        return Err(format!(
            "two layers, but access unit {i} is {}droppable",
            if droppable[i] { "" } else { "not " }
        ));
    }
    let Some(mut decoder) = Decode::new(expect)? else {
        return Ok(format!(
            "two layers: {n} of 60 access units droppable, every second one; the rest not \
            decoded: {NO_H264}"
        ));
    };
    for (i, au) in aus.iter().enumerate().filter(|(i, _)| !droppable[*i]) {
        decoder
            .decode(&au.data)
            .map_err(|e| format!("without the upper layer, access unit {i} doesn't decode: {e}"))?;
    }
    Ok(format!(
        "two layers: {n} of 60 access units droppable, every second one; the rest decode"
    ))
}

fn cap<D: Tool>(device: &Arc<D>) -> Result<String, String> {
    let cap = device.check_cap();
    let backend = device.session(shared_for(device));
    let mut stream = Stream::new(backend, tokio::time::Instant::now()).with_cap(cap);
    stream
        .start(Rung::Native, Level::Full)
        .map_err(|e| format!("{e:?}"))?;
    let fd = memfd_fd(&noise(1280, 720))?;
    stream
        .geometry(fd, 1280, 720)
        .map_err(|e| format!("{e:?}"))?;
    let mut sizes = Vec::new();
    for source in 1..=3u64 {
        stream
            .picture(source, &whole(1280, 720))
            .map_err(|e| format!("{e:?}"))?;
        let now = tokio::time::Instant::now();
        for m in stream.pump(now).map_err(|e| format!("{e:?}"))? {
            if let FromEncode::Frame { data, .. } = m {
                sizes.push(data.len());
            }
        }
    }
    let floor = stream.rung(Rung::Native).map_or(0, |r| r.qp_floor());
    if sizes.is_empty() {
        return Err("no access unit".into());
    }
    if let Some(big) = sizes.iter().find(|s| **s > cap) {
        return Err(format!("an access unit of {big} bytes over {cap}"));
    }
    if floor == 0 {
        return Err(format!(
            "every access unit was under {cap} bytes at QP floor 0: the noise didn't test the cap"
        ));
    }
    Ok(format!(
        "{} access units, the largest {} bytes, under a {cap}-byte cap: rebuilt at QP floor {floor}",
        sizes.len(),
        sizes.iter().max().expect("not empty")
    ))
}

/// A sealed memfd holding `rgba`, as an fd.
fn memfd_fd(rgba: &[u8]) -> Result<std::os::fd::OwnedFd, String> {
    use nix::fcntl::{FcntlArg, SealFlag, fcntl};
    use nix::sys::memfd::{MFdFlags, memfd_create};
    use std::os::unix::fs::FileExt;
    let fd = memfd_create(
        "salsa-gpu",
        MFdFlags::MFD_CLOEXEC | MFdFlags::MFD_ALLOW_SEALING,
    )
    .map_err(|e| format!("memfd_create: {e}"))?;
    let file = std::fs::File::from(fd);
    file.set_len(rgba.len() as u64).map_err(|e| e.to_string())?;
    file.write_all_at(rgba, 0).map_err(|e| e.to_string())?;
    fcntl(
        &file,
        FcntlArg::F_ADD_SEALS(
            SealFlag::F_SEAL_SHRINK | SealFlag::F_SEAL_GROW | SealFlag::F_SEAL_SEAL,
        ),
    )
    .map_err(|e| e.to_string())?;
    Ok(file.into())
}

fn refine<D: Tool>(device: &Arc<D>) -> Result<String, String> {
    let mut p = picture(device, &patches())?;
    let s = settings(1);
    let first = encode(&mut p, &s, 0, true)?.data.len();
    let mut tenth = 0;
    for t in 1..=10 {
        tenth = encode(&mut p, &s, t, false)?.data.len();
    }
    if tenth < first {
        Ok(format!(
            "the unchanged picture: {first} bytes, then {tenth} at the tenth"
        ))
    } else {
        Err(format!(
            "the unchanged picture's tenth access unit is {tenth} bytes, not under the first's {first}"
        ))
    }
}
