//! The encoder seam: what [`crate::stream::Stream`] runs on. A started rung has
//! one [`Picture`] from its [`Backend`]: the rung's picture, kept up to date from the memfd's
//! damage, and the encoder that turns it into access units. The `Stream` decides which access unit
//! to make when (rungs, pacing, holds, levels, key frames, refinement, the QP floor's rebuild over
//! the cap) the same way on every backend.
//!
//! [`OpenH264`] is `salsa encode`'s: an I420 picture at BT.709 full range, encoded by OpenH264,
//! which is given only what changed ([`crate::shown`]) up to
//! [`crate::shown::MAX_PIXELS`]. The GPU encode broker (`salsa-broker`) has the others: its
//! software stand-in and NVENC, whose pictures are surfaces from its pool.

use salsa_ipc::encode::{Rung, VideoCodec, VideoColor};
use salsa_ipc::picture::Rect;

use crate::h264::H264;
use crate::picture::{Geometry, I420, Memfd};
use crate::shown::{Sent, Shown, Shows};
use crate::stream::StreamError;

/// The coarsest QP. The streams' QPs are on one scale whatever the codec, H.264's: 0 to 51, the
/// quantizer's step doubling every 6. The rate control's models ([`crate::cbr`],
/// [`crate::constraint`]) count in it, and a backend of another codec maps it to its own
/// quantizer by that rule: the QP whose step is its quantizer's.
pub const MAX_QP: u8 = 51;

/// What a rung's encoder is made with: the `Stream` gives them at each encode, and a backend
/// makes its encoder from them when it has none.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// The QP floor ([`MAX_QP`]'s scale): 0, raised by 8 at each access unit over the cap.
    pub qp_floor: u8,
    /// The bitrate rule for the rung's picture, halved at `half_rate`, and no more than
    /// the edge's rate control asks. A change of it alone retargets the encoder as it
    /// goes, with no IDR.
    pub bitrate: u32,
    /// The rung's access units a second at most: 30 on the native rung, the level's on the watch.
    pub max_fps: f32,
    /// Temporal layers: 1 on the native rung, 3 on the watch rung (L1T3).
    pub layers: u8,
    /// The QP of the next access unit, from the stream's own rate control ([`crate::cbr`]) while
    /// the edge's rate is under the rule; `None` lets the encoder's rate control pick it, at
    /// `bitrate`. A change of it alone changes the encoder as it goes, with no IDR.
    pub qp: Option<u8>,
}

/// One access unit, as its codec's WebCodecs decoder takes it (H.264: Annex B).
#[derive(Debug)]
pub struct AccessUnit {
    pub data: Vec<u8>,
    pub key: bool,
    /// The stream's WebCodecs codec string, which a key frame names (`avc1.640028`,
    /// `av01.0.08M.08`): a stream's `Config` carries its first key frame's.
    pub codec: Option<String>,
    /// No later access unit refers to it (the watch rung's top layer): a viewer may miss it
    /// alone, and the picture it shows is no reference ([`crate::shown`]).
    pub droppable: bool,
    /// Its temporal layer (its temporal id): 0 for a key frame and the base layer, up to the
    /// settings' `layers` less 1.
    pub layer: u8,
    /// Its average QP, if the encoder says: the stream's own rate control learns from those its
    /// encoder's rate control picks ([`crate::cbr`]).
    pub qp: Option<u8>,
}

/// An encoder backend: it makes each started rung's [`Picture`].
pub trait Backend {
    type Picture: Picture;

    /// The colour its streams have, which each `Config` says.
    fn color(&self) -> VideoColor;

    /// The codec its next pictures' streams are made in.
    fn codec(&self) -> VideoCodec;

    /// `ToEncode::Codec`: its next pictures' streams are made in `codec`. A backend that makes
    /// one codec refuses any other.
    fn set_codec(&mut self, codec: VideoCodec) -> Result<(), StreamError> {
        if codec == self.codec() {
            Ok(())
        } else {
            Err(StreamError::Encoder(format!(
                "this encoder makes {}, not {}",
                self.codec().name(),
                codec.name()
            )))
        }
    }

    /// A black picture of `geometry` for `rung`, with no encoder yet. The rung's previous
    /// picture, if any, has been dropped already.
    fn picture(&mut self, rung: Rung, geometry: Geometry) -> Result<Self::Picture, StreamError>;

    /// The dev stats' `encoder` object.
    fn encoder(&self) -> serde_json::Value;

    /// The most temporal layers its encoder makes: the watch rung's three (L1T3) unless it says
    /// fewer.
    fn max_layers(&self) -> u8 {
        3
    }
}

/// A started rung's picture and its encoder.
pub trait Picture {
    fn geometry(&self) -> Geometry;

    /// Reads `damage` (surface rects, each within the surface) from the memfd into the picture,
    /// at the rung's scale.
    fn update(&mut self, memfd: &Memfd, damage: &[Rect]) -> Result<(), StreamError>;

    /// Whether it has an encoder: none before the stream's first access unit (unless primed),
    /// after a rebuild and after a level change.
    fn has_encoder(&self) -> bool;

    /// Makes its encoder from `settings` before any picture is taken, and pays its start there:
    /// the black picture is encoded once, and the access unit dropped. The stream's first access
    /// unit is then an IDR by that encoder, which doesn't pay it. A no-op on the backends that
    /// don't need it.
    fn prime(&mut self, _settings: &Settings, _at_ms: u64) -> Result<(), StreamError> {
        Ok(())
    }

    /// Drops the encoder: the next [`Picture::encode`] makes a new one, whose first access unit
    /// is an IDR.
    fn drop_encoder(&mut self);

    /// Encodes the picture as it is now, making the encoder from `settings` first if it has none:
    /// an IDR if `key`, or if the encoder decides to. None if it produced nothing.
    fn encode(
        &mut self,
        settings: &Settings,
        at_ms: u64,
        key: bool,
    ) -> Result<Option<AccessUnit>, StreamError>;

    /// Refinement of the picture ended: what the stream shows is as good as it makes it. OpenH264's
    /// picture encodes only what changes after it ([`crate::shown`]); the others ignore it.
    fn settled(&mut self) {}

    /// Whether refining the picture as it is now would sharpen it: false once its last access
    /// unit shows it as well as a refinement would ([`crate::shown::GOOD_MSE`]). True on the
    /// backends that can't tell, which refine as before.
    fn refining(&self) -> bool {
        true
    }
}

/// `salsa encode`'s backend: OpenH264 from an I420 picture at BT.709 full range.
#[derive(Debug, Default)]
pub struct OpenH264;

/// [`OpenH264`]'s picture.
pub struct OpenH264Picture {
    i420: I420,
    h264: Option<H264>,
    /// None for a picture over [`crate::shown::MAX_PIXELS`], encoded whole.
    shown: Option<Shown>,
    /// The decoder of its stream, which says what each access unit shows ([`crate::shown`]):
    /// none before the first, nor after one that didn't decode until the next key frame.
    decoder: Option<openh264::decoder::Decoder>,
    /// Its encoder was primed, and has made no access unit of the stream since.
    primed: bool,
}

impl OpenH264Picture {
    /// An access unit went out: what it shows, decoded, for [`Shown::sent`]. One no later access
    /// unit refers to isn't decoded: the next is coded against the reference before it.
    fn sent(&mut self, au: &AccessUnit) {
        let Some(shown) = self.shown.as_mut() else {
            return;
        };
        if !au.key && (au.droppable || (!shown.has_reference() && self.decoder.is_none())) {
            // The second: nothing to decode it against.
            shown.sent(false, Sent::Unchanged, &self.i420);
            return;
        }
        let geometry = self.i420.geometry;
        let decoded = decode(&mut self.decoder, &au.data);
        let shows = decoded.as_ref().map(|d| {
            use openh264::formats::YUVSource;
            let (width, height) = d.dimensions();
            Shows {
                y: d.y(),
                u: d.u(),
                v: d.v(),
                strides: d.strides(),
                width,
                height,
            }
        });
        let lost = shows.is_none_or(|s| {
            (s.width, s.height)
                != (
                    usize::from(geometry.coded_width),
                    usize::from(geometry.coded_height),
                )
        });
        shown.sent(au.key, Sent::Shows(shows), &self.i420);
        drop(decoded);
        if lost {
            // Its decoder missed a picture: what it decodes next isn't what the viewers show.
            self.decoder = None;
        }
    }
}

/// Decodes `data` with `decoder`, made first if there is none.
fn decode<'a>(
    decoder: &'a mut Option<openh264::decoder::Decoder>,
    data: &[u8],
) -> Option<openh264::decoder::DecodedYUV<'a>> {
    if decoder.is_none() {
        *decoder = Some(openh264::decoder::Decoder::new().ok()?);
    }
    decoder.as_mut()?.decode(data).ok()?
}

impl Backend for OpenH264 {
    type Picture = OpenH264Picture;

    fn color(&self) -> VideoColor {
        VideoColor::Bt709Full
    }

    fn codec(&self) -> VideoCodec {
        VideoCodec::H264
    }

    fn picture(&mut self, _rung: Rung, geometry: Geometry) -> Result<OpenH264Picture, StreamError> {
        let i420 = I420::new(geometry);
        let shown = crate::shown::applies(&geometry).then(|| Shown::new(geometry, &i420));
        Ok(OpenH264Picture {
            i420,
            h264: None,
            shown,
            decoder: None,
            primed: false,
        })
    }

    fn encoder(&self) -> serde_json::Value {
        serde_json::json!({"kind": "process", "backend": "openh264"})
    }
}

impl Picture for OpenH264Picture {
    fn geometry(&self) -> Geometry {
        self.i420.geometry
    }

    fn update(&mut self, memfd: &Memfd, damage: &[Rect]) -> Result<(), StreamError> {
        self.i420.update(memfd, damage)?;
        if let Some(shown) = self.shown.as_mut() {
            shown.damaged_rects(damage);
        }
        Ok(())
    }

    fn has_encoder(&self) -> bool {
        self.h264.is_some()
    }

    /// OpenH264's start is mostly the kernel's: a new encoder's memory, and its first encode's,
    /// faulted in (about 3,100 pages for a 1192 × 712 desktop, and 3,600 for the
    /// decoder of [`crate::shown`], about 5 ms of the first access unit's 13).
    fn prime(&mut self, settings: &Settings, at_ms: u64) -> Result<(), StreamError> {
        if self.h264.is_some() {
            return Ok(());
        }
        let au = encode_i420(&mut self.h264, &self.i420, settings, at_ms, true)?;
        if let (Some(au), Some(_)) = (au, self.shown.as_ref()) {
            // Decoded, so that the decoder is made and its memory touched before the stream's
            // first access unit; no viewer is sent it, and no reference comes of it.
            if decode(&mut self.decoder, &au.data).is_none() {
                self.decoder = None;
            }
        }
        self.primed = true;
        Ok(())
    }

    fn drop_encoder(&mut self) {
        self.h264 = None;
        self.primed = false;
        self.decoder = None;
        if let Some(shown) = self.shown.as_mut() {
            shown.reset();
        }
    }

    fn encode(
        &mut self,
        settings: &Settings,
        at_ms: u64,
        key: bool,
    ) -> Result<Option<AccessUnit>, StreamError> {
        // A key frame, and a new encoder's first access unit, from the picture whole: a primed
        // encoder's first of the stream is a key frame.
        let key = key || std::mem::take(&mut self.primed);
        let input = match self.shown.as_mut() {
            Some(shown) if !key && self.h264.is_some() => shown.input(&self.i420),
            _ => &self.i420,
        };
        let au = encode_i420(&mut self.h264, input, settings, at_ms, key)?;
        if let Some(au) = &au {
            self.sent(au);
        }
        Ok(au)
    }

    fn settled(&mut self) {
        if let Some(shown) = self.shown.as_mut() {
            shown.settled();
        }
    }

    fn refining(&self) -> bool {
        self.shown.as_ref().is_none_or(Shown::refining)
    }
}

/// Encodes an I420 picture with OpenH264, making the encoder first if there is none, and
/// retargeting it to the settings' bitrate and QP first if they changed: `salsa encode`'s, and
/// the broker's software stand-in's, at the picture's colour.
pub fn encode_i420(
    h264: &mut Option<H264>,
    i420: &I420,
    settings: &Settings,
    at_ms: u64,
    key: bool,
) -> Result<Option<AccessUnit>, StreamError> {
    let encoder = match h264 {
        Some(encoder) => {
            encoder
                .retarget(settings.bitrate, settings.qp)
                .map_err(StreamError::Encoder)?;
            encoder
        }
        None => h264.insert(H264::new(settings, i420.color).map_err(StreamError::Encoder)?),
    };
    encoder
        .encode(i420, at_ms, key)
        .map_err(StreamError::Encoder)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture primed before any is taken has its encoder, and the decoder of what it shows,
    /// at once; its stream's first access unit is still an IDR with its SPS, of the picture
    /// whole, that settles it, and the one after is coded against it.
    #[test]
    fn a_primed_picture_starts_its_stream_with_an_idr() {
        let geometry = Geometry::of(64, 48);
        let mut p = OpenH264.picture(Rung::Native, geometry).unwrap();
        let settings = Settings {
            qp_floor: 0,
            bitrate: crate::h264::bitrate(&geometry),
            max_fps: 30.0,
            layers: 1,
            qp: None,
        };
        assert!(!p.has_encoder());
        p.prime(&settings, 0).unwrap();
        assert!(p.has_encoder(), "made before any picture");
        assert!(p.decoder.is_some(), "its decoder made before any picture");
        // A grey picture, as taken from the memfd.
        p.i420.y.fill(128);
        p.shown.as_mut().unwrap().damaged((0, 0, 64, 48));
        let first = p.encode(&settings, 33, false).unwrap().unwrap();
        assert!(first.key, "the stream's first access unit is an IDR");
        assert!(
            crate::h264::codec_string(&first.data).is_some(),
            "with its SPS"
        );
        assert!(!p.refining(), "a flat picture shown as it is");
        p.i420.y[..64 * 16].fill(30);
        p.shown.as_mut().unwrap().damaged((0, 0, 64, 16));
        let next = p.encode(&settings, 66, false).unwrap().unwrap();
        assert!(!next.key);
        p.drop_encoder();
        let rebuilt = p.encode(&settings, 99, false).unwrap().unwrap();
        assert!(rebuilt.key, "a new encoder's first access unit");
    }

    /// An access unit that doesn't decode leaves no reference until the next key frame: its
    /// decoder lost a picture, so what it decodes after it isn't what the viewers show.
    #[test]
    fn an_access_unit_that_doesnt_decode_leaves_no_reference_until_a_key_frame() {
        let geometry = Geometry::of(64, 48);
        let mut p = OpenH264.picture(Rung::Native, geometry).unwrap();
        let settings = Settings {
            qp_floor: 0,
            bitrate: 1_000_000,
            max_fps: 30.0,
            layers: 1,
            qp: None,
        };
        let mut h264 = None;
        let mut au = |picture: &mut I420, at_ms: u64, key| {
            for (i, y) in picture.y.iter_mut().enumerate() {
                *y = (i as u64 * 7 + at_ms * 13) as u8;
            }
            encode_i420(&mut h264, picture, &settings, at_ms, key)
                .unwrap()
                .expect("an access unit")
        };
        let has = |p: &OpenH264Picture| p.shown.as_ref().unwrap().has_reference();
        let idr = au(&mut p.i420, 0, true);
        p.sent(&idr);
        assert!(has(&p), "the key frame decoded");
        // An access unit cut short.
        let mut cut = au(&mut p.i420, 33, false);
        cut.data.truncate(cut.data.len() / 2);
        p.sent(&cut);
        assert!(!has(&p));
        assert!(p.decoder.is_none());
        let next = au(&mut p.i420, 66, false);
        p.sent(&next);
        assert!(!has(&p), "no reference until the next key frame");
        let idr = au(&mut p.i420, 99, true);
        p.sent(&idr);
        assert!(has(&p));
        // One no later access unit refers to isn't decoded, and changes nothing.
        let mut top = au(&mut p.i420, 132, false);
        top.droppable = true;
        top.data.truncate(4);
        p.sent(&top);
        assert!(has(&p));
    }
}
