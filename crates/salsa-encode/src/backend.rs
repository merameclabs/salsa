//! The encoder seam: what [`crate::stream::Stream`] runs on. A started rung has
//! one [`Picture`] from its [`Backend`]: the rung's picture, kept up to date from the memfd's
//! damage, and the encoder that turns it into access units. The `Stream` decides which access unit
//! to make when (rungs, pacing, holds, levels, key frames, refinement, the QP floor's rebuild over
//! the cap) the same way on every backend.
//!
//! [`Software`] is `salsa encode`'s: an I420 picture at BT.709 full range, encoded by libaom
//! (AV1) or OpenH264 (H.264), which is given only what changed ([`crate::shown`]). The GPU encode
//! broker (`salsa-broker`) has the others: its
//! software stand-in and NVENC, whose pictures are surfaces from its pool.

use salsa_ipc::encode::{Rung, VideoCodec, VideoColor};
use salsa_ipc::picture::Rect;

use crate::av1::Av1;
#[cfg(feature = "h264")]
use crate::h264::H264;
use crate::picture::{Geometry, I420, Memfd};
use crate::shown::{Sent, Shown};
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

    /// [`Picture::update`], where the viewer was sent `quiet` of the damage as it is
    /// ([`salsa_ipc::picture::FrameToEncode::Quiet`]): the picture takes all of it, and codes
    /// the quiet rects only where an access unit would show them anew. Whether anything is left
    /// for an access unit to code: always, on a picture that isn't given only what changed.
    fn update_quiet(
        &mut self,
        memfd: &Memfd,
        damage: &[Rect],
        _quiet: &[Rect],
    ) -> Result<bool, StreamError> {
        self.update(memfd, damage)?;
        Ok(true)
    }

    /// The quiet rects are coded after all (the viewer takes no exact parts any more): whether
    /// there were any.
    fn unquiet(&mut self) -> bool {
        false
    }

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

    /// The codec string of the stream its primed encoder makes ([`Picture::prime`]), until that
    /// encoder goes: what the stream's first access unit will name, known before any picture is
    /// taken. `None` on a picture that isn't primed, or whose backend doesn't prime.
    fn primed_codec(&self) -> Option<&str> {
        None
    }

    /// Drops the encoder: the next [`Picture::encode`] makes a new one, whose first access unit
    /// is an IDR.
    fn drop_encoder(&mut self);

    /// The parts of the picture its last access unit codes, where its encoder was told which:
    /// everywhere else that access unit decodes to what the one before it does. `None`: the
    /// whole picture, or an encoder that isn't told.
    fn coded(&mut self) -> Option<Vec<salsa_ipc::picture::Rect>> {
        None
    }

    /// Encodes the picture as it is now, making the encoder from `settings` first if it has none:
    /// an IDR if `key`, or if the encoder decides to. None if it produced nothing.
    fn encode(
        &mut self,
        settings: &Settings,
        at_ms: u64,
        key: bool,
    ) -> Result<Option<AccessUnit>, StreamError>;

    /// What the stream's CBR ([`crate::cbr`]) knows of its encoder: its first guesses of an
    /// access unit's cost, and how far a refinement must go to sharpen anything.
    fn model(&self) -> crate::cbr::Model {
        crate::cbr::Model::H264
    }

    /// Whether its encoder's own rate control picks the QPs while the link holds the stream at
    /// the bitrate rule or over it. False where the stream's CBR does there too, at the rule's
    /// rate: libaom, which keeps to the last quantizer it was given (there is no way back to its
    /// rate control short of a new encoder), and whose rate control leaves a still picture's
    /// refinement to a cyclic refresh the stream can't steer.
    fn rate_control(&self) -> bool {
        true
    }

    /// The next access unit is a refinement that sharpens a band of what changed, of about
    /// `pixels` ([`crate::cbr::Cbr::band`]): the pixels of the band it takes, which that access
    /// unit settles. `None` on a picture that is refined whole.
    fn band(&mut self, _pixels: f64) -> Option<f64> {
        None
    }

    /// The viewer has `rects` (surface pixels) of the picture exact by another way
    /// ([`salsa_ipc::encode::ToEncode::Sharpen`]): they need no refinement. Ignored by a picture
    /// that isn't given only what changed ([`crate::shown`]), and by one scaled from its
    /// surface, whose viewer is sent no exact parts.
    fn exact(&mut self, _rects: &[Rect]) {}

    /// Refinement of the picture ended: what the stream shows is as good as it makes it. A
    /// picture that is given only what changed ([`crate::shown`]) encodes only what changes
    /// after it; the others ignore it.
    fn settled(&mut self) {}

    /// Whether refining the picture as it is now would sharpen it: false once its last access
    /// unit shows it as well as a refinement would ([`crate::shown::GOOD_MSE`]). True on the
    /// backends that can't tell, which refine as before.
    fn refining(&self) -> bool {
        true
    }
}

/// The bitrate rule: 8 Mbps per 1080p of picture, from 1 to 16 Mbps.
pub fn bitrate(geometry: &Geometry) -> u32 {
    let pixels = f64::from(geometry.picture_width) * f64::from(geometry.picture_height);
    (8_000_000.0 * pixels / 2_073_600.0)
        .round()
        .clamp(1_000_000.0, 16_000_000.0) as u32
}

/// Why a build without the `h264` feature makes no H.264.
pub const NO_H264: &str = "this build has no H.264 encoder: Salsa's streams are AV1, and its \
     H.264 encoder (OpenH264) is a cargo feature, `h264`, that the builds Salsa ships leave out";

/// A software encoder of one stream, in one of the codecs `salsa encode` makes.
pub enum Coder {
    /// libaom ([`crate::av1`]).
    Av1(Box<Av1>),
    /// OpenH264 ([`crate::h264`]), in a build with the `h264` feature.
    #[cfg(feature = "h264")]
    H264(Box<H264>),
}

impl Coder {
    /// An encoder of `codec` for `picture`'s geometry and colour, made with `settings`.
    pub fn new(codec: VideoCodec, settings: &Settings, picture: &I420) -> Result<Self, String> {
        match codec {
            VideoCodec::Av1 => Ok(Self::Av1(Box::new(Av1::new(settings, picture)?))),
            #[cfg(feature = "h264")]
            VideoCodec::H264 => Ok(Self::H264(Box::new(H264::new(settings, picture.color)?))),
            #[cfg(not(feature = "h264"))]
            VideoCodec::H264 => Err(NO_H264.into()),
        }
    }

    pub fn codec(&self) -> VideoCodec {
        match self {
            Self::Av1(_) => VideoCodec::Av1,
            #[cfg(feature = "h264")]
            Self::H264(_) => VideoCodec::H264,
        }
    }

    /// Retargets it to the settings' bitrate and QP as it goes, with no key frame; false when
    /// it can't, and a new encoder must be made.
    fn retarget(&mut self, settings: &Settings) -> Result<bool, String> {
        match self {
            Self::Av1(av1) => av1.retarget(settings),
            #[cfg(feature = "h264")]
            Self::H264(h264) => h264.retarget(settings.bitrate, settings.qp).map(|()| true),
        }
    }

    fn encode(
        &mut self,
        picture: &I420,
        at_ms: u64,
        key: bool,
    ) -> Result<Option<AccessUnit>, String> {
        match self {
            Self::Av1(av1) => av1.encode(picture, at_ms, key).map(Some),
            #[cfg(feature = "h264")]
            Self::H264(h264) => h264.encode(picture, at_ms, key),
        }
    }
}

/// `salsa encode`'s backend: a software encoder ([`Coder`]) from an I420 picture at BT.709 full
/// range, in the session's codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Software {
    codec: VideoCodec,
}

/// The codec `salsa encode` makes unless its edge names another (`ToEncode::Codec`).
pub const DEFAULT_CODEC: VideoCodec = VideoCodec::Av1;

/// The codecs this build's software encoder makes, its first choice first: AV1, and H.264 with
/// the `h264` feature.
pub const CODECS: &[VideoCodec] = &[
    VideoCodec::Av1,
    #[cfg(feature = "h264")]
    VideoCodec::H264,
];

impl Default for Software {
    fn default() -> Self {
        Self::new(DEFAULT_CODEC)
    }
}

impl Software {
    /// The backend, making `codec`.
    pub fn new(codec: VideoCodec) -> Self {
        Self { codec }
    }
}

/// [`Software`]'s picture.
pub struct SoftwarePicture {
    codec: VideoCodec,
    i420: I420,
    coder: Option<Coder>,
    /// None for an H.264 picture over [`crate::shown::MAX_PIXELS`], encoded whole.
    shown: Option<Shown>,
    /// An H.264 stream's decoder, which says what each access unit shows ([`crate::shown`]):
    /// none before the first, nor after one that didn't decode until the next key frame. An AV1
    /// stream has none: its encoder says.
    #[cfg(feature = "h264")]
    decoder: Option<openh264::decoder::Decoder>,
    /// Its encoder was primed, and has made no access unit of the stream since.
    primed: bool,
    /// The codec string the primed encoder's access unit named.
    primed_codec: Option<String>,
    /// libaom is told which blocks each access unit codes ([`crate::av1::Av1::active`]): an AV1
    /// stream of one layer, whose every access unit refers to the one before it. With layers
    /// the blocks an access unit must code depend on which earlier one it refers to.
    blocks: bool,
    /// The band the next access unit, a refinement, sharpens ([`Picture::band`]).
    band: Option<Vec<bool>>,
    /// The parts of the picture the last access unit codes ([`Picture::coded`]).
    coded: Option<Vec<salsa_ipc::picture::Rect>>,
}

impl SoftwarePicture {
    /// An access unit went out: what it shows, for [`Shown::sent`]. One no later access unit
    /// refers to changes nothing: the next is coded against the reference before it.
    fn sent(&mut self, au: &AccessUnit) {
        let Some(shown) = self.shown.as_mut() else {
            return;
        };
        if !au.key && au.droppable {
            shown.sent(false, Sent::Unchanged, &self.i420);
            return;
        }
        match self.coder.as_mut() {
            // The encoder's own reconstruction of it.
            Some(Coder::Av1(av1)) => {
                shown.sent(au.key, Sent::Shows(av1.shown()), &self.i420);
                if self.blocks {
                    // What it shows well needs no refinement, block by block.
                    shown.settle_good(&self.i420);
                }
            }
            // Decoded.
            #[cfg(feature = "h264")]
            Some(Coder::H264(_)) => {
                if !au.key && !shown.has_reference() && self.decoder.is_none() {
                    // Nothing to decode it against.
                    shown.sent(false, Sent::Unchanged, &self.i420);
                    return;
                }
                let geometry = self.i420.geometry;
                let decoded = decode(&mut self.decoder, &au.data);
                let shows = decoded.as_ref().map(|d| {
                    use openh264::formats::YUVSource;
                    let (width, height) = d.dimensions();
                    crate::shown::Shows {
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
                if lost {
                    // Its decoder missed a picture: what it decodes next isn't what the viewers
                    // show.
                    self.decoder = None;
                }
            }
            None => {}
        }
    }
}

/// Decodes `data` with `decoder`, made first if there is none.
#[cfg(feature = "h264")]
fn decode<'a>(
    decoder: &'a mut Option<openh264::decoder::Decoder>,
    data: &[u8],
) -> Option<openh264::decoder::DecodedYUV<'a>> {
    if decoder.is_none() {
        *decoder = Some(openh264::decoder::Decoder::new().ok()?);
    }
    decoder.as_mut()?.decode(data).ok()?
}

impl Backend for Software {
    type Picture = SoftwarePicture;

    fn color(&self) -> VideoColor {
        VideoColor::Bt709Full
    }

    fn codec(&self) -> VideoCodec {
        self.codec
    }

    fn set_codec(&mut self, codec: VideoCodec) -> Result<(), StreamError> {
        if !CODECS.contains(&codec) {
            return Err(StreamError::Encoder(NO_H264.into()));
        }
        self.codec = codec;
        Ok(())
    }

    fn picture(&mut self, rung: Rung, geometry: Geometry) -> Result<SoftwarePicture, StreamError> {
        let i420 = I420::new(geometry);
        // An H.264 stream's decoder holds about as much as its encoder, which a 4K picture
        // can't afford; AV1's reference is its encoder's own.
        let applies = self.codec == VideoCodec::Av1 || crate::shown::applies(&geometry);
        let shown = applies.then(|| Shown::new(geometry, &i420));
        Ok(SoftwarePicture {
            codec: self.codec,
            i420,
            coder: None,
            shown,
            #[cfg(feature = "h264")]
            decoder: None,
            primed: false,
            primed_codec: None,
            // The native rung's stream has one layer.
            blocks: self.codec == VideoCodec::Av1 && rung == Rung::Native,
            band: None,
            coded: None,
        })
    }

    fn encoder(&self) -> serde_json::Value {
        let backend = match self.codec {
            VideoCodec::Av1 => "libaom",
            VideoCodec::H264 => "openh264",
        };
        serde_json::json!({"kind": "process", "backend": backend})
    }
}

impl Picture for SoftwarePicture {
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

    fn update_quiet(
        &mut self,
        memfd: &Memfd,
        damage: &[Rect],
        quiet: &[Rect],
    ) -> Result<bool, StreamError> {
        let scaled = self.i420.geometry.scale != 1;
        if !self.blocks || scaled || self.shown.is_none() {
            self.update(memfd, damage)?;
            return Ok(true);
        }
        self.i420.update(memfd, damage)?;
        let shown = self.shown.as_mut().expect("checked above");
        let mut code = false;
        // The quiet ones first: a block that another rect damages as well is coded.
        let (still, moved): (Vec<Rect>, Vec<Rect>) = damage.iter().partition(|r| quiet.contains(r));
        shown.quiet_rects(&still);
        if !moved.is_empty() {
            shown.damaged_rects(&moved);
            code = true;
        }
        Ok(code)
    }

    fn unquiet(&mut self) -> bool {
        self.shown.as_mut().is_some_and(Shown::unquiet)
    }

    fn has_encoder(&self) -> bool {
        self.coder.is_some()
    }

    fn exact(&mut self, rects: &[Rect]) {
        let geometry = self.i420.geometry;
        if let Some(shown) = self.shown.as_mut().filter(|_| geometry.scale == 1) {
            for r in rects {
                shown.exact((r.x.into(), r.y.into(), r.right(), r.bottom()));
            }
        }
    }

    /// An encoder's start is mostly the kernel's: its memory, and its first encode's, faulted in
    /// (OpenH264: about 3,100 pages for a 1192 × 712 desktop, and 3,600 for the
    /// decoder of [`crate::shown`], about 5 ms of the first access unit's 13), and libaom's
    /// worker threads started.
    fn prime(&mut self, settings: &Settings, at_ms: u64) -> Result<(), StreamError> {
        if self.coder.is_some() {
            return Ok(());
        }
        let au = encode_i420(
            &mut self.coder,
            self.codec,
            &self.i420,
            settings,
            at_ms,
            true,
        )?;
        #[cfg(feature = "h264")]
        if let (Some(au), Some(_), Some(Coder::H264(_))) = (&au, &self.shown, &self.coder) {
            // Decoded, so that the decoder is made and its memory touched before the stream's
            // first access unit; no viewer is sent it, and no reference comes of it.
            if decode(&mut self.decoder, &au.data).is_none() {
                self.decoder = None;
            }
        }
        self.primed_codec = au.and_then(|au| au.codec);
        self.primed = true;
        Ok(())
    }

    fn primed_codec(&self) -> Option<&str> {
        self.primed_codec
            .as_deref()
            .filter(|_| self.coder.is_some())
    }

    fn drop_encoder(&mut self) {
        self.coder = None;
        self.primed = false;
        self.primed_codec = None;
        #[cfg(feature = "h264")]
        {
            self.decoder = None;
        }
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
        // libaom is told the blocks to code, and skips the others outright: a refinement's band
        // of what changed, or else what was damaged since the last access unit (the rest of
        // what changed waits for its refinement).
        let band = self.band.take().filter(|_| !key);
        self.coded = None;
        if let (true, Some(Coder::Av1(av1)), Some(shown)) =
            (self.blocks, self.coder.as_mut(), self.shown.as_mut())
        {
            // With the quiet blocks that it would show anew ([`Shown::with_quiet`]).
            let most = salsa_ipc::encode::MAX_CODED;
            let blocks = match (&band, key) {
                (_, true) => None,
                (Some(band), _) => Some(shown.with_quiet(band, most)),
                (None, _) => {
                    let fresh = shown.fresh().to_vec();
                    Some(shown.with_quiet(&fresh, most))
                }
            };
            av1.active(blocks.as_deref())
                .map_err(StreamError::Encoder)?;
            self.coded = blocks.and_then(|b| shown.coded(&b, most));
        }
        let input = match self.shown.as_mut() {
            Some(shown) if !key && self.coder.is_some() => shown.input(&self.i420),
            _ => &self.i420,
        };
        let au = encode_i420(&mut self.coder, self.codec, input, settings, at_ms, key)?;
        if let Some(au) = &au {
            self.sent(au);
            // A band coded at the least QP is as sharp as the stream makes it.
            if let (Some(band), Some(shown), false) = (&band, self.shown.as_mut(), au.key) {
                shown.settle(band);
            }
        }
        Ok(au)
    }

    fn coded(&mut self) -> Option<Vec<salsa_ipc::picture::Rect>> {
        self.coded.take()
    }

    fn model(&self) -> crate::cbr::Model {
        match (self.codec, self.blocks) {
            (VideoCodec::Av1, true) => crate::cbr::Model::AV1,
            (VideoCodec::Av1, false) => crate::cbr::Model::AV1_LAYERS,
            (VideoCodec::H264, _) => crate::cbr::Model::H264,
        }
    }

    fn band(&mut self, pixels: f64) -> Option<f64> {
        let shown = self.shown.as_ref().filter(|_| self.blocks)?;
        let band = shown.band(pixels);
        let blocks = band.iter().filter(|b| **b).count();
        self.band = Some(band);
        Some((blocks as u32 * crate::shown::BLOCK * crate::shown::BLOCK) as f64)
    }

    fn rate_control(&self) -> bool {
        self.codec == VideoCodec::H264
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

/// Encodes an I420 picture with `codec`'s software encoder, making the encoder first if there is
/// none (or if the one there can't take the settings as it goes), and retargeting it to the
/// settings' bitrate and QP first if they changed: `salsa encode`'s, and the broker's software
/// stand-in's, at the picture's colour.
pub fn encode_i420(
    coder: &mut Option<Coder>,
    codec: VideoCodec,
    i420: &I420,
    settings: &Settings,
    at_ms: u64,
    key: bool,
) -> Result<Option<AccessUnit>, StreamError> {
    if let Some(c) = coder.as_mut()
        && !c.retarget(settings).map_err(StreamError::Encoder)?
    {
        *coder = None;
    }
    let encoder = match coder {
        Some(encoder) => encoder,
        None => coder.insert(Coder::new(codec, settings, i420).map_err(StreamError::Encoder)?),
    };
    encoder
        .encode(i420, at_ms, key)
        .map_err(StreamError::Encoder)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture primed before any is taken has its encoder at once; its stream's first access
    /// unit is still a key frame that names the codec, of the picture whole, that settles it; the
    /// one after codes what was damaged against it; and a build without the `h264` feature makes
    /// no H.264.
    #[test]
    fn a_primed_picture_starts_its_stream_with_a_key_frame() {
        let geometry = Geometry::of(64, 48);
        assert_eq!(Software::default().codec(), VideoCodec::Av1);
        let mut p = Software::default().picture(Rung::Native, geometry).unwrap();
        let settings = Settings {
            qp_floor: 0,
            bitrate: bitrate(&geometry),
            max_fps: 30.0,
            layers: 1,
            qp: Some(20),
        };
        assert!(!p.has_encoder());
        p.prime(&settings, 0).unwrap();
        assert!(p.has_encoder(), "made before any picture");
        // A grey picture, as taken from the memfd.
        p.i420.y.fill(128);
        p.shown.as_mut().unwrap().damaged((0, 0, 64, 48));
        let first = p.encode(&settings, 33, false).unwrap().unwrap();
        assert!(first.key, "the stream's first access unit is a key frame");
        assert_eq!(first.codec.as_deref(), Some("av01.0.00M.08"));
        assert!(!p.refining(), "a flat picture shown as it is");
        p.i420.y[..64 * 16].fill(30);
        p.shown.as_mut().unwrap().damaged((0, 0, 64, 16));
        let fresh: Vec<bool> = p.shown.as_ref().unwrap().fresh().to_vec();
        assert_eq!(fresh.iter().filter(|f| **f).count(), 4, "one row of blocks");
        let next = p.encode(&settings, 66, false).unwrap().unwrap();
        assert!(!next.key && next.codec.is_none() && !next.droppable);
        p.drop_encoder();
        let rebuilt = p.encode(&settings, 99, false).unwrap().unwrap();
        assert!(rebuilt.key, "a new encoder's first access unit");

        let mut software = Software::default();
        let h264 = software.set_codec(VideoCodec::H264);
        assert_eq!(h264.is_ok(), cfg!(feature = "h264"));
        if let Err(StreamError::Encoder(why)) = h264 {
            // What a person reads in the session's failure: one sentence, spaced as one.
            assert!(why == NO_H264 && !why.contains("  "), "{why:?}");
        }
        assert_eq!(CODECS.contains(&VideoCodec::H264), cfg!(feature = "h264"));
        assert_eq!(CODECS[0], DEFAULT_CODEC);
    }

    /// An H.264 picture primed before any is taken has its encoder, and the decoder of what it
    /// shows, at once; its stream's first access unit is still an IDR with its SPS, of the
    /// picture whole, that settles it, and the one after is coded against it.
    #[cfg(feature = "h264")]
    #[test]
    fn a_primed_picture_starts_its_stream_with_an_idr() {
        let geometry = Geometry::of(64, 48);
        let mut p = Software::new(VideoCodec::H264)
            .picture(Rung::Native, geometry)
            .unwrap();
        let settings = Settings {
            qp_floor: 0,
            bitrate: bitrate(&geometry),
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
    #[cfg(feature = "h264")]
    #[test]
    fn an_access_unit_that_doesnt_decode_leaves_no_reference_until_a_key_frame() {
        let geometry = Geometry::of(64, 48);
        let mut p = Software::new(VideoCodec::H264)
            .picture(Rung::Native, geometry)
            .unwrap();
        let settings = Settings {
            qp_floor: 0,
            bitrate: 1_000_000,
            max_fps: 30.0,
            layers: 1,
            qp: None,
        };
        // The stream's encoder is the picture's own, for `sent` to know its codec.
        let au = |p: &mut SoftwarePicture, at_ms: u64, key| {
            for (i, y) in p.i420.y.iter_mut().enumerate() {
                *y = (i as u64 * 7 + at_ms * 13) as u8;
            }
            encode_i420(&mut p.coder, p.codec, &p.i420, &settings, at_ms, key)
                .unwrap()
                .expect("an access unit")
        };
        let has = |p: &SoftwarePicture| p.shown.as_ref().unwrap().has_reference();
        let idr = au(&mut p, 0, true);
        p.sent(&idr);
        assert!(has(&p), "the key frame decoded");
        // An access unit cut short.
        let mut cut = au(&mut p, 33, false);
        cut.data.truncate(cut.data.len() / 2);
        p.sent(&cut);
        assert!(!has(&p));
        assert!(p.decoder.is_none());
        let next = au(&mut p, 66, false);
        p.sent(&next);
        assert!(!has(&p), "no reference until the next key frame");
        let idr = au(&mut p, 99, true);
        p.sent(&idr);
        assert!(has(&p));
        // One no later access unit refers to isn't decoded, and changes nothing.
        let mut top = au(&mut p, 132, false);
        top.droppable = true;
        top.data.truncate(4);
        p.sent(&top);
        assert!(has(&p));
    }
}
