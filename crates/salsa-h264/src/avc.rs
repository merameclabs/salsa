//! RDP's AVC bitmap streams (MS-RDPEGFX 2.2.4.4–2.2.4.6): their parse and rebuild, and rule 6's
//! and rule 8's checks of each view.

use crate::Error;
use crate::nal::{self, Nal, kind};
use crate::sps::Sps;

/// The most region rects a view may have.
pub const MAX_REGION_RECTS: usize = 8192;

/// The three AVC codecs, as SWP's `Codec.codec` 7, 8 and 9 carry them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvcCodec {
    /// `RDPGFX_CODECID_AVC420`: one main view.
    Avc420,
    /// `RDPGFX_CODECID_AVC444`: a main view and an auxiliary view.
    Avc444,
    /// `RDPGFX_CODECID_AVC444v2`: as AVC444, with another auxiliary layout.
    Avc444v2,
}

impl AvcCodec {
    /// Its SWP `Codec.codec`: 7, 8 or 9 (`salsa_proto::display::CODEC_AVC*`).
    pub const fn swp(self) -> u64 {
        match self {
            Self::Avc420 => 7,
            Self::Avc444 => 8,
            Self::Avc444v2 => 9,
        }
    }

    /// The AVC codec of SWP's `Codec.codec`, if it is one.
    pub const fn from_swp(codec: u64) -> Option<Self> {
        match codec {
            7 => Some(Self::Avc420),
            8 => Some(Self::Avc444),
            9 => Some(Self::Avc444v2),
            _ => None,
        }
    }
}

/// An `RDPGFX_RECT16`: left, top, right and bottom, right and bottom exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect16 {
    pub left: u16,
    pub top: u16,
    pub right: u16,
    pub bottom: u16,
}

/// Which view an AVC420 bitmap stream carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewKind {
    /// The 4:2:0 picture the receivers draw.
    Main,
    /// AVC444's auxiliary view: decoded, so that the stream stays whole, and never drawn.
    Aux,
}

/// One `RFX_AVC420_BITMAP_STREAM`: its region rects, their quantQuality pairs and its access unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Avc420<'a> {
    pub kind: ViewKind,
    pub rects: Vec<Rect16>,
    /// `numRegionRects` × 2 bytes: each rect's qpVal and qualityVal.
    pub quant: &'a [u8],
    /// One H.264 access unit, Annex B.
    pub access_unit: &'a [u8],
}

/// A parsed AVC payload: its views in stream order, and how its `streamInfo` said it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payload<'a> {
    pub codec: AvcCodec,
    /// AVC444's LC: 0 (both views), 1 (main only) or 2 (auxiliary only). `None` for AVC420.
    pub lc: Option<u8>,
    /// For LC 1 and 2: whether `cbAvc420EncodedBitstream1` was 0 rather than the rest's length
    /// (F7: both are accepted, and a rebuild keeps the form received).
    pub length_zero: bool,
    pub views: Vec<Avc420<'a>>,
}

impl<'a> Avc420<'a> {
    /// Parses one AVC420 bitmap stream: `numRegionRects` (u32 LE), the rects, the quantQuality
    /// pairs, then the access unit, which must not be empty.
    pub fn parse(kind: ViewKind, data: &'a [u8]) -> Result<Self, Error> {
        let Some((count, rest)) = data.split_first_chunk::<4>() else {
            return Err(Error::new("an AVC420 bitmap stream of fewer than 4 bytes"));
        };
        let count = u32::from_le_bytes(*count) as usize;
        if count > MAX_REGION_RECTS {
            return Err(Error::new(format!(
                "an AVC420 bitmap stream of {count} region rects, over {MAX_REGION_RECTS}"
            )));
        }
        let (rects_bytes, rest) = rest.split_at_checked(count * 8).ok_or_else(|| {
            Error::new("an AVC420 bitmap stream whose region rects run past its end")
        })?;
        let (quant, access_unit) = rest.split_at_checked(count * 2).ok_or_else(|| {
            Error::new("an AVC420 bitmap stream whose quantQuality pairs run past its end")
        })?;
        if access_unit.is_empty() {
            return Err(Error::new("an AVC420 bitmap stream with no access unit"));
        }
        let u16_at = |b: &[u8; 8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        let rects = rects_bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|r| Rect16 {
                left: u16_at(r, 0),
                top: u16_at(r, 2),
                right: u16_at(r, 4),
                bottom: u16_at(r, 6),
            })
            .collect();
        Ok(Self {
            kind,
            rects,
            quant,
            access_unit,
        })
    }

    /// The stream's bytes, with `access_unit` in place of its own.
    pub fn build(&self, access_unit: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(4 + self.rects.len() * 10 + access_unit.len());
        out.extend((self.rects.len() as u32).to_le_bytes());
        for r in &self.rects {
            for v in [r.left, r.top, r.right, r.bottom] {
                out.extend(v.to_le_bytes());
            }
        }
        out.extend(self.quant);
        out.extend(access_unit);
        out
    }
}

impl<'a> Payload<'a> {
    /// Parses an AVC payload of `codec`: one AVC420 bitmap stream, or an AVC444 one (a u32 LE
    /// `streamInfo`, its low 30 bits `cbAvc420EncodedBitstream1` and its top 2 bits LC, then one or
    /// two AVC420 streams).
    pub fn parse(codec: AvcCodec, data: &'a [u8]) -> Result<Self, Error> {
        if codec == AvcCodec::Avc420 {
            return Ok(Self {
                codec,
                lc: None,
                length_zero: false,
                views: vec![Avc420::parse(ViewKind::Main, data)?],
            });
        }
        let Some((info, rest)) = data.split_first_chunk::<4>() else {
            return Err(Error::new("an AVC444 bitmap stream of fewer than 4 bytes"));
        };
        let info = u32::from_le_bytes(*info);
        let first = (info & 0x3FFF_FFFF) as usize;
        let lc = (info >> 30) as u8;
        let (views, length_zero) = match lc {
            0 => {
                let (main, aux) = rest.split_at_checked(first).ok_or_else(|| {
                    Error::new(format!(
                        "an AVC444 bitmap stream whose first view's {first} bytes run past its end"
                    ))
                })?;
                let views = vec![
                    Avc420::parse(ViewKind::Main, main)?,
                    Avc420::parse(ViewKind::Aux, aux)?,
                ];
                (views, false)
            }
            1 | 2 => {
                if first != 0 && first != rest.len() {
                    return Err(Error::new(format!(
                        "an AVC444 bitmap stream of LC {lc} whose length {first} is neither 0 nor \
                         the rest's {}",
                        rest.len()
                    )));
                }
                let kind = if lc == 1 {
                    ViewKind::Main
                } else {
                    ViewKind::Aux
                };
                (vec![Avc420::parse(kind, rest)?], first == 0)
            }
            _ => return Err(Error::new("an AVC444 bitmap stream of LC 3")),
        };
        Ok(Self {
            codec,
            lc: Some(lc),
            length_zero,
            views,
        })
    }

    /// The payload's bytes with each view's access unit replaced by `access_units`' (in order).
    /// LC 0's `cbAvc420EncodedBitstream1` is the main view's new length; LC 1 and 2 keep the form
    /// received: 0, or the rest's new length.
    pub fn build(&self, access_units: &[Vec<u8>]) -> Vec<u8> {
        debug_assert_eq!(access_units.len(), self.views.len());
        let streams: Vec<Vec<u8>> = self
            .views
            .iter()
            .zip(access_units)
            .map(|(v, au)| v.build(au))
            .collect();
        let Some(lc) = self.lc else {
            return streams.into_iter().next().unwrap_or_default();
        };
        let first = if lc != 0 && self.length_zero {
            0
        } else {
            streams[0].len() as u32
        };
        let mut out = Vec::with_capacity(4 + streams.iter().map(Vec::len).sum::<usize>());
        out.extend((u32::from(lc) << 30 | first).to_le_bytes());
        for s in streams {
            out.extend(s);
        }
        out
    }
}

/// What a checked view holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewInfo {
    pub kind: ViewKind,
    /// Its picture is an IDR.
    pub idr: bool,
    /// It holds an SPS and a PPS.
    pub sps: bool,
    pub pps: bool,
    /// The codec string and picture size of its last SPS, if it has one.
    pub codec: Option<String>,
    pub picture: Option<(u32, u32)>,
    /// Its SPSs by `pic_order_cnt_type` (0, 1 and 2).
    pub poc_types: [u64; 3],
}

impl ViewInfo {
    /// Whether it may start its surface's stream (rule 8): an IDR with an SPS and a PPS.
    pub fn starts_stream(&self) -> bool {
        self.idr && self.sps && self.pps
    }
}

/// Checks a view for a surface of `width` × `height` (rule 6): each region rect within the
/// surface; an access unit of only the allowed NAL types, with one picture (at least one slice,
/// all IDR or none); and each SPS within the limits.
pub fn check_view(view: &Avc420, width: u16, height: u16) -> Result<ViewInfo, Error> {
    for r in &view.rects {
        if r.left > r.right || r.top > r.bottom || r.right > width || r.bottom > height {
            return Err(Error::new(format!(
                "a region rect ({}, {})–({}, {}) of the {width} × {height} surface",
                r.left, r.top, r.right, r.bottom
            )));
        }
    }
    let nals = nal::split(view.access_unit)?;
    let mut info = ViewInfo {
        kind: view.kind,
        idr: false,
        sps: false,
        pps: false,
        codec: None,
        picture: None,
        poc_types: [0; 3],
    };
    let (mut idr, mut non_idr) = (0, 0);
    for n in &nals {
        match n.kind() {
            kind::SLICE => non_idr += 1,
            kind::IDR => idr += 1,
            kind::SPS => {
                let sps = Sps::parse(n.bytes)?;
                sps.check_limits(width, height)?;
                info.sps = true;
                info.codec = Some(sps.codec());
                info.picture = Some(sps.picture_size()?);
                info.poc_types[sps.pic_order_cnt.kind() as usize] += 1;
            }
            kind::PPS => info.pps = true,
            t if nal::ALLOWED.contains(&t) => {}
            t => return Err(Error::new(format!("a NAL unit of type {t} in a view"))),
        }
    }
    if idr + non_idr == 0 {
        return Err(Error::new("a view with no slice"));
    }
    if idr > 0 && non_idr > 0 {
        return Err(Error::new("a view with both IDR and non-IDR slices"));
    }
    info.idr = idr > 0;
    Ok(info)
}

/// Parses and checks an AVC payload for a surface of `width` × `height`: its views in stream
/// order, each checked by [`check_view`].
pub fn checked<'a>(
    codec: AvcCodec,
    width: u16,
    height: u16,
    data: &'a [u8],
) -> Result<(Payload<'a>, Vec<ViewInfo>), Error> {
    let payload = Payload::parse(codec, data)?;
    let infos = payload
        .views
        .iter()
        .map(|v| check_view(v, width, height))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((payload, infos))
}

/// An access unit with each SPS rewritten ([`crate::sps::rewrite`]); every other byte as it was.
/// The SPSs rewritten are counted into `rewritten`.
pub fn rewrite_access_unit(access_unit: &[u8], rewritten: &mut u64) -> Result<Vec<u8>, Error> {
    let nals: Vec<Nal> = nal::split(access_unit)?;
    let mut out = Vec::with_capacity(access_unit.len() + 16);
    let mut at = 0;
    for n in nals.iter().filter(|n| n.kind() == kind::SPS) {
        out.extend(&access_unit[at..n.start]);
        out.extend(crate::sps::rewrite(n.bytes)?);
        at = n.end();
        *rewritten += 1;
    }
    out.extend(&access_unit[at..]);
    Ok(out)
}

/// The payload with every SPS rewritten, rebuilt, and the SPSs rewritten.
pub fn rewrite_payload(payload: &Payload) -> Result<(Vec<u8>, u64), Error> {
    let mut count = 0;
    let aus = payload
        .views
        .iter()
        .map(|v| rewrite_access_unit(v.access_unit, &mut count))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((payload.build(&aus), count))
}
