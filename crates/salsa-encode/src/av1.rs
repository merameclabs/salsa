//! AV1 with libaom, as Salsa configures it: its real-time encoder with the screen-content tools
//! (palette), one picture in and one temporal unit out, through `vendor/salsa-aom`'s safe
//! encoder. And the QP scale: the streams count QPs on H.264's scale
//! ([`crate::backend::MAX_QP`]), which this maps to and from AV1's quantizers.

use salsa_aom::{Color, Config, Encoder, Planes, QUANTIZERS};
use salsa_ipc::encode::VideoColor;

pub use crate::backend::AccessUnit;
use crate::backend::{MAX_QP, Settings};
use crate::picture::{Geometry, I420};
use crate::shown::Shows;

/// libaom's `cpu-used`: its real-time speeds go from 7 to 11, faster and coarser as they rise.
/// At 10 a 1280 × 800 desktop's access unit takes 3 to 5 ms of one core while it moves, and text
/// costs about a tenth of what OpenH264 spent on it (`docs/design/display-and-media.md` §7.2).
const SPEED: u8 = 10;

/// The encoder's threads for a picture of `pixels`: rows of superblocks are coded side by side,
/// which is what brings a key frame's time down (a 1280 × 800 one from about 30 ms on one thread
/// to 20 on two and 16 on four). One for a small picture, whose rows are too few to share.
pub fn threads(pixels: u32) -> u32 {
    let wanted = match pixels {
        0..=250_000 => 1,
        250_001..=2_500_000 => 2,
        _ => 4,
    };
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
    wanted.min(cores)
}

/// The QP ([`MAX_QP`]'s scale, on which a step doubles every 6 and QP 4's is one sample) whose
/// quantizer step is that of AV1's `qindex`.
pub fn qp_of(qindex: u8) -> u8 {
    let qp = 4.0 + 6.0 * salsa_aom::step(qindex).log2();
    qp.round().clamp(0.0, f64::from(MAX_QP)) as u8
}

/// libaom's quantizer (0 to 63) for `qp`: the one whose step is nearest it on the QP scale, so
/// that a finer QP is never a coarser quantizer.
pub fn quantizer_of(qp: u8) -> u8 {
    let target = f64::from(qp.min(MAX_QP));
    let at = |q: usize| 4.0 + 6.0 * salsa_aom::step(QUANTIZERS[q]).log2();
    (0..QUANTIZERS.len())
        .min_by(|a, b| (at(*a) - target).abs().total_cmp(&(at(*b) - target).abs()))
        .expect("64 quantizers") as u8
}

/// The WebCodecs codec string of a stream of `geometry`'s picture: Main profile, the level its
/// size takes, the main tier, 8 bits.
pub fn codec_string(geometry: &Geometry) -> String {
    let level = salsa_aom::level_index(
        u32::from(geometry.coded_width),
        u32::from(geometry.coded_height),
    );
    format!("av01.0.{level:02}M.08")
}

/// AV1's OBU types.
pub mod obu {
    pub const SEQUENCE_HEADER: u8 = 1;
    pub const TEMPORAL_DELIMITER: u8 = 2;
    pub const FRAME_HEADER: u8 = 3;
    pub const TILE_GROUP: u8 = 4;
    pub const FRAME: u8 = 6;
}

/// One OBU of a temporal unit: its type, its temporal layer if its header says one, and its
/// payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Obu<'a> {
    pub kind: u8,
    pub layer: Option<u8>,
    pub payload: &'a [u8],
}

/// The OBUs of an AV1 temporal unit in the low-overhead format (each has its size), for the
/// tools that check a stream: `salsa gpu check` and `salsa-dev`.
pub fn obus(mut data: &[u8]) -> Result<Vec<Obu<'_>>, String> {
    let mut out = Vec::new();
    while let Some((&header, rest)) = data.split_first() {
        if header & 0x80 != 0 {
            return Err("an OBU whose forbidden bit is set".into());
        }
        if header & 0x02 == 0 {
            return Err("an OBU without its size".into());
        }
        let (layer, mut rest) = if header & 0x04 != 0 {
            let (&extension, rest) = rest.split_first().ok_or("an OBU cut short")?;
            (Some(extension >> 5), rest)
        } else {
            (None, rest)
        };
        let mut size = 0usize;
        for i in 0..8 {
            let (&byte, after) = rest.split_first().ok_or("an OBU cut short")?;
            rest = after;
            size |= usize::from(byte & 0x7F) << (7 * i);
            if byte & 0x80 == 0 {
                break;
            }
        }
        let payload = rest.get(..size).ok_or("an OBU cut short")?;
        out.push(Obu {
            kind: (header >> 3) & 0x0F,
            layer,
            payload,
        });
        data = &rest[size..];
    }
    Ok(out)
}

/// A temporal unit's temporal layer: its frame's OBU's, 0 where no header says one (a stream of
/// one layer).
pub fn layer_of(unit: &[u8]) -> u8 {
    obus(unit)
        .ok()
        .and_then(|obus| {
            obus.iter()
                .find(|o| [obu::FRAME, obu::FRAME_HEADER].contains(&o.kind))
                .and_then(|o| o.layer)
        })
        .unwrap_or(0)
}

/// The temporal layers of the stream a key frame's temporal unit starts: those of its sequence
/// header's first operating point, which is every layer. `None` without a sequence header, or
/// with one that carries timing information (libaom's doesn't).
pub fn layers_of(unit: &[u8]) -> Option<u8> {
    let obus = obus(unit).ok()?;
    let header = obus
        .iter()
        .find(|o| o.kind == obu::SEQUENCE_HEADER)?
        .payload;
    let bits = u32::from_be_bytes([
        *header.first()?,
        *header.get(1)?,
        *header.get(2)?,
        *header.get(3)?,
    ]);
    // seq_profile (3), still_picture, reduced_still_picture_header, timing_info_present_flag,
    // initial_display_delay_present_flag, operating_points_cnt_minus_1 (5), then the first
    // operating_point_idc (12), whose low 8 bits are its temporal layers.
    if bits & (1 << 27) != 0 {
        return Some(1);
    }
    if bits & (1 << 26) != 0 {
        return None;
    }
    let idc = (bits >> 8) & 0xFFF;
    Some(((idc & 0xFF).count_ones() as u8).max(1))
}

/// A picture that isn't a key frame is coded on one thread while it codes at most this many
/// pixels ([`inter_threads`]).
pub const ONE_THREAD_PIXELS: u32 = 640_000;

/// The encoder's threads for a picture that isn't a key frame and codes `coded` of the
/// picture's `pixels`: one up to [`ONE_THREAD_PIXELS`], and [`threads`]'s for more.
///
/// libaom readies each of its threads for every picture, whatever the picture codes: a second
/// thread added 0.5 to 0.8 ms of a core to each access unit of a 1280 × 800 desktop (a typed
/// key's 0.5 ms became 1.0, a dragged window's 2.4 ms 3.0, a scrolled terminal's 4.4 ms 5.2)
/// and took 0.2 ms off the time a drag's or a scroll's was made in, none off a key's. That is
/// a fifth of a drag's cost thirty times a second, for nothing a person sees. Where a picture
/// codes more than this (6 ms and more on one thread), the threads shorten it by a third, at a
/// tenth of its cost or less.
pub fn inter_threads(pixels: u32, coded: u32) -> u32 {
    match coded {
        0..=ONE_THREAD_PIXELS => 1,
        _ => threads(pixels),
    }
}

/// A libaom encoder for one geometry.
pub struct Av1 {
    encoder: Encoder,
    codec: String,
    /// An active map was set ([`Av1::active`]).
    mapped: bool,
    /// The pixels the next access unit codes, unless it is a key frame: the active map's
    /// blocks', or the whole picture's.
    coding: u32,
    /// It has made an access unit.
    started: bool,
}

impl Av1 {
    /// Real-time, CBR at the settings' bitrate and frame rate, no lookahead and no dropped
    /// frames, key frames only when asked, the settings' temporal layers (1 on the native rung;
    /// 3 on the watch rung, whose top layer no temporal unit refers to), quantizers from the QP
    /// floor's up, and `picture`'s colour in the sequence header; coded at the settings' QP, if
    /// they have one.
    pub fn new(settings: &Settings, picture: &I420) -> Result<Self, String> {
        let g = &picture.geometry;
        let (width, height) = (u32::from(g.coded_width), u32::from(g.coded_height));
        let mut encoder = Encoder::new(&Config {
            width,
            height,
            fps: settings.max_fps,
            bitrate: settings.bitrate,
            layers: settings.layers,
            threads: threads(width * height),
            speed: SPEED,
            min_quantizer: quantizer_of(settings.qp_floor),
            max_quantizer: 63,
            color: match picture.color {
                VideoColor::Bt709Full => Color::Bt709Full,
                VideoColor::Bt601Limited => Color::Bt601Limited,
            },
        })?;
        if let Some(qp) = settings.qp {
            encoder.set_quantizer(quantizer_of(qp))?;
        }
        Ok(Self {
            encoder,
            codec: codec_string(g),
            mapped: false,
            coding: width * height,
            started: false,
        })
    }

    /// Retargets it to the settings' bitrate (the edge's rate control) and QP (the stream's own,
    /// [`crate::cbr`]) as it goes, with no key frame. False when it can't: libaom keeps the
    /// last quantizer it was given, so settings that give the QP back to its rate control need a
    /// new encoder.
    pub fn retarget(&mut self, settings: &Settings) -> Result<bool, String> {
        match settings.qp {
            Some(qp) => self.encoder.set_quantizer(quantizer_of(qp))?,
            None if self.encoder.quantizer().is_some() => return Ok(false),
            None => {}
        }
        self.encoder.set_bitrate(settings.bitrate)?;
        Ok(true)
    }

    /// The blocks the next access unit codes ([`crate::shown`]'s, 16 × 16 each, row by row):
    /// libaom skips the others, which then show what its reference shows. `None`: all of them.
    pub fn active(&mut self, blocks: Option<&[bool]>) -> Result<(), String> {
        let config = self.encoder.config();
        let pixels = config.width * config.height;
        match blocks {
            Some(blocks) => {
                self.mapped = true;
                let coded = blocks.iter().filter(|b| **b).count() as u32;
                self.coding = (coded * 16 * 16).min(pixels);
                self.encoder.set_active(blocks)
            }
            // A map once set stays: one of every block undoes it.
            None if self.mapped => {
                self.coding = pixels;
                let (across, down) = self.encoder.blocks();
                self.encoder.set_active(&vec![true; across * down])
            }
            None => {
                self.coding = pixels;
                Ok(())
            }
        }
    }

    /// Encodes `picture` at `at_ms`: a key frame if `key`.
    pub fn encode(&mut self, picture: &I420, at_ms: u64, key: bool) -> Result<AccessUnit, String> {
        let (w, h) = (
            usize::from(picture.geometry.coded_width),
            usize::from(picture.geometry.coded_height),
        );
        let planes = Planes {
            y: &picture.y,
            u: &picture.u,
            v: &picture.v,
            strides: (w, w / 2, w / 2),
            width: w,
            height: h,
        };
        // (A key frame is the picture whole, and the encoder's first is one whatever is asked.)
        let pixels = (w * h) as u32;
        let threads = match key || !self.started {
            true => threads(pixels),
            false => inter_threads(pixels, self.coding),
        };
        self.encoder.set_threads(threads)?;
        let unit = self.encoder.encode(planes, at_ms, key)?;
        self.started = true;
        Ok(AccessUnit {
            codec: unit.key.then(|| self.codec.clone()),
            droppable: unit.droppable,
            data: unit.data,
            key: unit.key,
            layer: unit.layer,
            qp: Some(qp_of(unit.qindex)),
        })
    }

    /// What its last temporal unit decodes to: the encoder's own reconstruction.
    pub fn shown(&mut self) -> Option<Shows<'_>> {
        let p = self.encoder.shown()?;
        Some(Shows {
            y: p.y,
            u: p.u,
            v: p.v,
            strides: p.strides,
            width: p.width,
            height: p.height,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qps_and_quantizers_map_by_their_steps() {
        // The scale's ends: AV1's finest quantizer is finer than QP 0, its coarsest about QP 51.
        assert_eq!(qp_of(0), 0);
        assert_eq!(qp_of(255), 51);
        assert_eq!(quantizer_of(0), 0);
        assert_eq!(quantizer_of(51), 63);
        // One sample a step is QP 4, and each 6 doubles it.
        assert_eq!(salsa_aom::step(1), 1.0);
        assert_eq!(qp_of(1), 4);
        assert_eq!(qp_of(9), 10, "a step of 2");
        assert_eq!(qp_of(25), 16, "a step of 4");
        // Monotonic both ways, and each QP comes back within a step of itself.
        for qp in 0..MAX_QP {
            assert!(quantizer_of(qp) <= quantizer_of(qp + 1), "QP {qp}");
        }
        for q in 0..255u8 {
            assert!(qp_of(q) <= qp_of(q + 1), "qindex {q}");
        }
        for qp in 6..=MAX_QP {
            let back = qp_of(QUANTIZERS[usize::from(quantizer_of(qp))]);
            assert!(back.abs_diff(qp) <= 1, "QP {qp} comes back {back}");
        }
    }

    /// A refinement at the model's least step sharpens the picture, from every QP a stream
    /// shows: the same picture coded again [`crate::cbr::Model::AV1`]'s `step` QPs finer (or at
    /// the least QP, where that is nearer) has at least a tenth less error. A step libaom
    /// codes nothing for would leave a soft screen settled as it is.
    #[test]
    fn a_refinement_at_the_model_s_least_step_sharpens_from_every_qp() {
        let model = crate::cbr::Model::AV1;
        assert_eq!(crate::cbr::Model::AV1_LAYERS.step, model.step);
        let g = Geometry::of(640, 368);
        // Text on a wallpaper: lines of dark strokes over a slope of grey with noise in it.
        let mut picture = I420::new(g);
        let (w, h) = (usize::from(g.coded_width), usize::from(g.coded_height));
        let mut seed = 0x9e37_79b9u32;
        for y in 0..h {
            for x in 0..w {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (seed >> 28) as u8;
                let stroke = y % 18 < 11 && (x * 7 + y / 18 * 13) % 9 < 3;
                picture.y[y * w + x] = if stroke {
                    30 + noise
                } else {
                    150 + (x / 8) as u8 + noise
                };
            }
        }
        let error = |e: &mut Av1| {
            let shown = e.shown().expect("a reconstruction");
            let mut sse = 0u64;
            for y in 0..h {
                for x in 0..w {
                    let d =
                        u64::from(shown.y[y * shown.strides.0 + x].abs_diff(picture.y[y * w + x]));
                    sse += d * d;
                }
            }
            sse as f64 / (w * h) as f64
        };
        let settings = |qp| Settings {
            qp_floor: 0,
            bitrate: 2_000_000,
            max_fps: 30.0,
            layers: 1,
            qp: Some(qp),
        };
        for from in (model.finest + 4..=MAX_QP).step_by(3) {
            let to = from.saturating_sub(model.step).max(model.finest);
            let mut e = Av1::new(&settings(from), &picture).unwrap();
            e.encode(&picture, 0, true).unwrap();
            let before = error(&mut e);
            assert!(e.retarget(&settings(to)).unwrap());
            e.active(None).unwrap();
            let au = e.encode(&picture, 33, false).unwrap();
            assert!(!au.key);
            let after = error(&mut e);
            assert!(
                after < before * 0.9,
                "QP {from} to {to}: the error {before:.1} to {after:.1} in {} bytes",
                au.data.len()
            );
        }
    }

    #[test]
    fn codec_strings_name_the_level_of_the_picture() {
        assert_eq!(codec_string(&Geometry::of(1280, 800)), "av01.0.05M.08");
        assert_eq!(codec_string(&Geometry::of(1920, 1080)), "av01.0.08M.08");
        assert_eq!(codec_string(&Geometry::of(3840, 2160)), "av01.0.12M.08");
        assert_eq!(codec_string(&Geometry::of(64, 48)), "av01.0.00M.08");
    }

    /// The tools' reading of a stream: a temporal unit's OBUs, its layer, and the stream's
    /// layers from its sequence header.
    #[test]
    fn temporal_units_tell_their_obus_and_layers() {
        let geometry = Geometry::of(64, 48);
        let picture = I420::new(geometry);
        for (layers, pattern) in [(1u8, [0u8, 0, 0, 0]), (2, [0, 1, 0, 1]), (3, [0, 2, 1, 2])] {
            let settings = Settings {
                qp_floor: 0,
                bitrate: 500_000,
                max_fps: 30.0,
                layers,
                qp: None,
            };
            let mut av1 = Av1::new(&settings, &picture).unwrap();
            for (i, layer) in pattern.into_iter().enumerate() {
                let unit = av1.encode(&picture, i as u64 * 33, i == 0).unwrap();
                let kinds: Vec<u8> = obus(&unit.data).unwrap().iter().map(|o| o.kind).collect();
                assert_eq!(
                    kinds[0],
                    obu::TEMPORAL_DELIMITER,
                    "{layers} layers, unit {i}"
                );
                assert_eq!(
                    kinds.contains(&obu::SEQUENCE_HEADER),
                    i == 0,
                    "{layers} layers, unit {i}: {kinds:?}"
                );
                assert_eq!(layer_of(&unit.data), layer, "{layers} layers, unit {i}");
                assert_eq!(unit.layer, layer);
                assert_eq!(layers_of(&unit.data), (i == 0).then_some(layers));
            }
        }
        assert!(obus(&[0x80]).is_err());
        assert!(obus(&[0x0A, 5, 0]).is_err(), "cut short");
        assert_eq!(layers_of(&[]), None);
    }

    #[test]
    fn small_pictures_take_one_thread() {
        assert_eq!(threads(64 * 48), 1);
        assert!((1..=2).contains(&threads(1280 * 800)));
        assert!((1..=4).contains(&threads(3840 * 2160)));
    }

    /// A picture that isn't a key frame takes one thread while it codes little, and the
    /// picture's threads when it codes much.
    #[test]
    fn pictures_that_code_little_take_one_thread() {
        let desktop = 1280 * 800;
        assert_eq!(inter_threads(desktop, 0), 1);
        assert_eq!(inter_threads(desktop, 16 * 16), 1, "a typed key");
        assert_eq!(inter_threads(desktop, 960 * 640), 1, "a dragged window");
        assert_eq!(inter_threads(desktop, desktop), threads(desktop));
        assert_eq!(
            inter_threads(3840 * 2160, 1920 * 1080),
            threads(3840 * 2160)
        );
        assert_eq!(inter_threads(64 * 48, 64 * 48), 1);
    }

    /// The encoder's threads follow what each access unit codes: its first, a key frame, takes
    /// the picture's; one that codes a few blocks takes one; one that codes the picture whole
    /// takes the picture's again, and so does a key frame asked for. Every one of them decodes,
    /// to what the encoder says it shows.
    #[test]
    fn the_threads_follow_what_an_access_unit_codes() {
        let g = Geometry::of(1280, 800);
        let (w, h) = (usize::from(g.coded_width), usize::from(g.coded_height));
        let mut picture = I420::new(g);
        let settings = Settings {
            qp_floor: 0,
            bitrate: 4_000_000,
            max_fps: 30.0,
            layers: 1,
            qp: Some(24),
        };
        let mut e = Av1::new(&settings, &picture).unwrap();
        let most = threads((w * h) as u32);
        let (across, down) = e.encoder.blocks();
        let mut decoder = salsa_aom::Decoder::new().unwrap();
        let mut seed = 0x2545_f491u32;
        // (what the access unit codes: a few blocks, or all; a key frame; its threads)
        let few: Vec<bool> = (0..across * down)
            .map(|i| i % across < 4 && i / across < 4)
            .collect();
        let steps = [
            (None, true, most),
            (Some(&few), false, 1),
            (Some(&few), false, 1),
            (None, false, most),
            (Some(&few), false, 1),
            (Some(&few), true, most),
            (Some(&few), false, 1),
        ];
        for (n, (blocks, key, threads)) in steps.into_iter().enumerate() {
            // New noise in the first 64 x 64 pixels, which the few blocks cover.
            for y in 0..64 {
                for x in 0..64 {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    picture.y[y * w + x] = (seed >> 24) as u8;
                }
            }
            e.active(blocks.map(Vec::as_slice)).unwrap();
            let au = e.encode(&picture, n as u64 * 33, key).unwrap();
            assert_eq!(au.key, key, "access unit {n}");
            assert_eq!(e.encoder.threads(), threads, "access unit {n}");
            let decoded = decoder.decode(&au.data).unwrap();
            let shown = e.shown().unwrap();
            for row in 0..h {
                assert_eq!(
                    decoded.y[row * w..(row + 1) * w],
                    shown.y[row * shown.strides.0..row * shown.strides.0 + w],
                    "access unit {n}, row {row}"
                );
            }
        }
    }
}
