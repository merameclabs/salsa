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

/// A libaom encoder for one geometry.
pub struct Av1 {
    encoder: Encoder,
    codec: String,
    /// An active map was set ([`Av1::active`]).
    mapped: bool,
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
        match blocks {
            Some(blocks) => {
                self.mapped = true;
                self.encoder.set_active(blocks)
            }
            // A map once set stays: one of every block undoes it.
            None if self.mapped => {
                let (across, down) = self.encoder.blocks();
                self.encoder.set_active(&vec![true; across * down])
            }
            None => Ok(()),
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
        let unit = self.encoder.encode(planes, at_ms, key)?;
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
}
