//! The sequence parameter set (H.264 7.3.2.1.1), its VUI (E.1.1) and HRD parameters (E.1.2):
//! parsed whole, written back, checked against rule 6's limits, and rewritten for low-latency
//! decoding in the right colours.

use crate::Error;
use crate::bits::{BitReader, BitWriter};
use crate::nal;

/// The highest `level_idc` (5.2), and the most macroblocks a picture may have (5.2's
/// 4096 × 2304).
pub const MAX_LEVEL: u8 = 52;
pub const MAX_MACROBLOCKS: u64 = 36_864;
/// The most reference frames.
pub const MAX_REF_FRAMES: u32 = 16;

/// The profiles with `chroma_format_idc` and the rest in the SPS (7.3.2.1.1).
const HIGH_PROFILES: [u8; 13] = [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135];

/// One parsed SPS. Every field is kept so that it writes back to the same RBSP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sps {
    /// The NAL header byte.
    pub header: u8,
    pub profile_idc: u8,
    /// `constraint_set0_flag` to `constraint_set5_flag` and `reserved_zero_2bits`.
    pub constraint_flags: u8,
    pub level_idc: u8,
    pub seq_parameter_set_id: u32,
    pub high: Option<HighFields>,
    pub log2_max_frame_num_minus4: u32,
    pub pic_order_cnt: PicOrderCnt,
    pub max_num_ref_frames: u32,
    pub gaps_in_frame_num_value_allowed_flag: bool,
    pub pic_width_in_mbs_minus1: u32,
    pub pic_height_in_map_units_minus1: u32,
    pub frame_mbs_only_flag: bool,
    /// Present when `frame_mbs_only_flag` is 0.
    pub mb_adaptive_frame_field_flag: bool,
    pub direct_8x8_inference_flag: bool,
    /// Left, right, top and bottom offsets, when `frame_cropping_flag` is 1.
    pub frame_cropping: Option<[u32; 4]>,
    pub vui: Option<Vui>,
}

/// The fields the high profiles carry (7.3.2.1.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighFields {
    pub chroma_format_idc: u32,
    pub separate_colour_plane_flag: bool,
    pub bit_depth_luma_minus8: u32,
    pub bit_depth_chroma_minus8: u32,
    pub qpprime_y_zero_transform_bypass_flag: bool,
    /// `seq_scaling_matrix_present_flag`, and then each list's: absent, or its `delta_scale`s as
    /// read.
    pub scaling_matrix: Option<Vec<Option<Vec<i32>>>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PicOrderCnt {
    Type0 {
        log2_max_pic_order_cnt_lsb_minus4: u32,
    },
    Type1 {
        delta_pic_order_always_zero_flag: bool,
        offset_for_non_ref_pic: i32,
        offset_for_top_to_bottom_field: i32,
        offset_for_ref_frame: Vec<i32>,
    },
    Type2,
}

impl PicOrderCnt {
    pub fn kind(&self) -> u32 {
        match self {
            Self::Type0 { .. } => 0,
            Self::Type1 { .. } => 1,
            Self::Type2 => 2,
        }
    }
}

/// The VUI (E.1.1).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Vui {
    /// `aspect_ratio_idc`, and the SAR when it is 255 (`Extended_SAR`).
    pub aspect_ratio: Option<(u8, Option<(u16, u16)>)>,
    pub overscan: Option<bool>,
    pub video_signal: Option<VideoSignal>,
    /// `chroma_sample_loc_type_top_field` and `_bottom_field`.
    pub chroma_loc: Option<(u32, u32)>,
    /// `num_units_in_tick`, `time_scale` and `fixed_frame_rate_flag`.
    pub timing: Option<(u32, u32, bool)>,
    pub nal_hrd: Option<Hrd>,
    pub vcl_hrd: Option<Hrd>,
    /// Present when either HRD is.
    pub low_delay_hrd_flag: bool,
    pub pic_struct_present_flag: bool,
    pub bitstream_restriction: Option<BitstreamRestriction>,
}

/// `video_signal_type`'s fields (E.1.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoSignal {
    pub video_format: u8,
    pub video_full_range_flag: bool,
    /// `colour_primaries`, `transfer_characteristics` and `matrix_coefficients`.
    pub colour: Option<(u8, u8, u8)>,
}

/// The HRD parameters (E.1.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hrd {
    pub bit_rate_scale: u8,
    pub cpb_size_scale: u8,
    /// Each CPB's `bit_rate_value_minus1`, `cpb_size_value_minus1` and `cbr_flag`.
    pub cpbs: Vec<(u32, u32, bool)>,
    pub initial_cpb_removal_delay_length_minus1: u8,
    pub cpb_removal_delay_length_minus1: u8,
    pub dpb_output_delay_length_minus1: u8,
    pub time_offset_length: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BitstreamRestriction {
    pub motion_vectors_over_pic_boundaries_flag: bool,
    pub max_bytes_per_pic_denom: u32,
    pub max_bits_per_mb_denom: u32,
    pub log2_max_mv_length_horizontal: u32,
    pub log2_max_mv_length_vertical: u32,
    pub max_num_reorder_frames: u32,
    pub max_dec_frame_buffering: u32,
}

/// The colour tags the rewrite writes: RDP's AVC is BT.709 at full range.
pub const COLOUR: VideoSignal = VideoSignal {
    // Unspecified.
    video_format: 5,
    video_full_range_flag: true,
    // BT.709 primaries, sRGB's transfer (IEC 61966-2-1) and the BT.709 matrix.
    colour: Some((1, 13, 1)),
};

impl Sps {
    /// Parses an SPS NAL unit: its header byte, then its payload with emulation prevention.
    pub fn parse(nal_unit: &[u8]) -> Result<Self, Error> {
        let Some((&header, ebsp)) = nal_unit.split_first() else {
            return Err(Error::new("an empty SPS"));
        };
        if header & 0x1F != nal::kind::SPS {
            return Err(Error::new("a NAL unit that isn't an SPS"));
        }
        let rbsp = nal::unescape(ebsp);
        let mut r = BitReader::new(&rbsp);
        let profile_idc = r.u8()?;
        let constraint_flags = r.u8()?;
        let level_idc = r.u8()?;
        let seq_parameter_set_id = r.ue_max(31, "seq_parameter_set_id")?;
        let high = if HIGH_PROFILES.contains(&profile_idc) {
            let chroma_format_idc = r.ue_max(3, "chroma_format_idc")?;
            let separate_colour_plane_flag = chroma_format_idc == 3 && r.flag()?;
            let bit_depth_luma_minus8 = r.ue_max(6, "bit_depth_luma_minus8")?;
            let bit_depth_chroma_minus8 = r.ue_max(6, "bit_depth_chroma_minus8")?;
            let qpprime_y_zero_transform_bypass_flag = r.flag()?;
            let scaling_matrix = if r.flag()? {
                let lists = if chroma_format_idc == 3 { 12 } else { 8 };
                let mut matrix = Vec::with_capacity(lists);
                for i in 0..lists {
                    matrix.push(if r.flag()? {
                        Some(scaling_list(&mut r, if i < 6 { 16 } else { 64 })?)
                    } else {
                        None
                    });
                }
                Some(matrix)
            } else {
                None
            };
            Some(HighFields {
                chroma_format_idc,
                separate_colour_plane_flag,
                bit_depth_luma_minus8,
                bit_depth_chroma_minus8,
                qpprime_y_zero_transform_bypass_flag,
                scaling_matrix,
            })
        } else {
            None
        };
        let log2_max_frame_num_minus4 = r.ue_max(12, "log2_max_frame_num_minus4")?;
        let pic_order_cnt = match r.ue()? {
            0 => PicOrderCnt::Type0 {
                log2_max_pic_order_cnt_lsb_minus4: r
                    .ue_max(12, "log2_max_pic_order_cnt_lsb_minus4")?,
            },
            1 => {
                let delta_pic_order_always_zero_flag = r.flag()?;
                let offset_for_non_ref_pic = r.se()?;
                let offset_for_top_to_bottom_field = r.se()?;
                let n = r.ue_max(255, "num_ref_frames_in_pic_order_cnt_cycle")?;
                let mut offset_for_ref_frame = Vec::with_capacity(n as usize);
                for _ in 0..n {
                    offset_for_ref_frame.push(r.se()?);
                }
                PicOrderCnt::Type1 {
                    delta_pic_order_always_zero_flag,
                    offset_for_non_ref_pic,
                    offset_for_top_to_bottom_field,
                    offset_for_ref_frame,
                }
            }
            2 => PicOrderCnt::Type2,
            other => {
                return Err(Error::new(format!(
                    "an SPS whose pic_order_cnt_type is {other}"
                )));
            }
        };
        let max_num_ref_frames = r.ue()?;
        let gaps_in_frame_num_value_allowed_flag = r.flag()?;
        let pic_width_in_mbs_minus1 = r.ue()?;
        let pic_height_in_map_units_minus1 = r.ue()?;
        let frame_mbs_only_flag = r.flag()?;
        let mb_adaptive_frame_field_flag = !frame_mbs_only_flag && r.flag()?;
        let direct_8x8_inference_flag = r.flag()?;
        let frame_cropping = if r.flag()? {
            Some([r.ue()?, r.ue()?, r.ue()?, r.ue()?])
        } else {
            None
        };
        let vui = if r.flag()? {
            Some(Vui::parse(&mut r)?)
        } else {
            None
        };
        // rbsp_trailing_bits: a 1, then nothing but 0s.
        if !r.bit()? {
            return Err(Error::new("an SPS without its rbsp_stop_one_bit"));
        }
        while r.left() > 0 {
            if r.bit()? {
                return Err(Error::new("an SPS with data after its rbsp_trailing_bits"));
            }
        }
        Ok(Self {
            header,
            profile_idc,
            constraint_flags,
            level_idc,
            seq_parameter_set_id,
            high,
            log2_max_frame_num_minus4,
            pic_order_cnt,
            max_num_ref_frames,
            gaps_in_frame_num_value_allowed_flag,
            pic_width_in_mbs_minus1,
            pic_height_in_map_units_minus1,
            frame_mbs_only_flag,
            mb_adaptive_frame_field_flag,
            direct_8x8_inference_flag,
            frame_cropping,
            vui,
        })
    }

    /// The SPS NAL unit: its header byte, then its RBSP with emulation prevention.
    pub fn write(&self) -> Vec<u8> {
        let mut w = BitWriter::default();
        w.u8(self.profile_idc);
        w.u8(self.constraint_flags);
        w.u8(self.level_idc);
        w.ue(self.seq_parameter_set_id);
        if let Some(h) = &self.high {
            w.ue(h.chroma_format_idc);
            if h.chroma_format_idc == 3 {
                w.flag(h.separate_colour_plane_flag);
            }
            w.ue(h.bit_depth_luma_minus8);
            w.ue(h.bit_depth_chroma_minus8);
            w.flag(h.qpprime_y_zero_transform_bypass_flag);
            w.flag(h.scaling_matrix.is_some());
            for list in h.scaling_matrix.iter().flatten() {
                w.flag(list.is_some());
                for &delta in list.iter().flatten() {
                    w.se(delta);
                }
            }
        }
        w.ue(self.log2_max_frame_num_minus4);
        w.ue(self.pic_order_cnt.kind());
        match &self.pic_order_cnt {
            PicOrderCnt::Type0 {
                log2_max_pic_order_cnt_lsb_minus4,
            } => w.ue(*log2_max_pic_order_cnt_lsb_minus4),
            PicOrderCnt::Type1 {
                delta_pic_order_always_zero_flag,
                offset_for_non_ref_pic,
                offset_for_top_to_bottom_field,
                offset_for_ref_frame,
            } => {
                w.flag(*delta_pic_order_always_zero_flag);
                w.se(*offset_for_non_ref_pic);
                w.se(*offset_for_top_to_bottom_field);
                w.ue(offset_for_ref_frame.len() as u32);
                for &o in offset_for_ref_frame {
                    w.se(o);
                }
            }
            PicOrderCnt::Type2 => {}
        }
        w.ue(self.max_num_ref_frames);
        w.flag(self.gaps_in_frame_num_value_allowed_flag);
        w.ue(self.pic_width_in_mbs_minus1);
        w.ue(self.pic_height_in_map_units_minus1);
        w.flag(self.frame_mbs_only_flag);
        if !self.frame_mbs_only_flag {
            w.flag(self.mb_adaptive_frame_field_flag);
        }
        w.flag(self.direct_8x8_inference_flag);
        w.flag(self.frame_cropping.is_some());
        for &o in self.frame_cropping.iter().flatten() {
            w.ue(o);
        }
        w.flag(self.vui.is_some());
        if let Some(vui) = &self.vui {
            vui.write(&mut w);
        }
        let mut out = vec![self.header];
        out.extend(nal::escape(&w.finish()));
        out
    }

    /// `chroma_format_idc`: 1 (4:2:0) unless a high profile's SPS says otherwise.
    pub fn chroma_format_idc(&self) -> u32 {
        self.high.as_ref().map_or(1, |h| h.chroma_format_idc)
    }

    /// The picture's macroblocks across and down (a frame's: `frame_mbs_only_flag` 1 counts map
    /// units as macroblocks).
    pub fn macroblocks(&self) -> (u64, u64) {
        let height = u64::from(self.pic_height_in_map_units_minus1) + 1;
        let frames = if self.frame_mbs_only_flag { 1 } else { 2 };
        (u64::from(self.pic_width_in_mbs_minus1) + 1, height * frames)
    }

    /// The picture's size: its macroblocks less the frame cropping (7.4.2.1.1).
    pub fn picture_size(&self) -> Result<(u32, u32), Error> {
        let (mw, mh) = self.macroblocks();
        let (w, h) = (mw * 16, mh * 16);
        let (sub_w, sub_h) = match (self.chroma_format_idc(), &self.high) {
            (_, Some(h)) if h.separate_colour_plane_flag => (1, 1),
            (0, _) | (3, _) => (1, 1),
            (2, _) => (2, 1),
            _ => (2, 2),
        };
        let (crop_x, crop_y) = (sub_w, sub_h * if self.frame_mbs_only_flag { 1 } else { 2 });
        let [left, right, top, bottom] = self.frame_cropping.unwrap_or_default();
        let cw = crop_x * (u64::from(left) + u64::from(right));
        let ch = crop_y * (u64::from(top) + u64::from(bottom));
        if cw >= w || ch >= h {
            return Err(Error::new("an SPS that crops its whole picture"));
        }
        let (pw, ph) = (w - cw, h - ch);
        match (u32::try_from(pw), u32::try_from(ph)) {
            (Ok(pw), Ok(ph)) => Ok((pw, ph)),
            _ => Err(Error::new("an SPS whose picture is too large")),
        }
    }

    /// The codec string (RFC 6381): `avc1.` and the lowercase hex of `profile_idc`, the
    /// constraint flags' byte and `level_idc`.
    pub fn codec(&self) -> String {
        format!(
            "avc1.{:02x}{:02x}{:02x}",
            self.profile_idc, self.constraint_flags, self.level_idc
        )
    }

    /// Rule 6's limits, for a surface of `width` × `height`: profile 66, 77 or 100 (for 100,
    /// 4:2:0, 8 bits and no transform bypass); progressive frames; level at most 5.2; at most 16
    /// reference frames; and macroblocks that are the surface's sides rounded up to 16 (its width
    /// may be rounded up to 32 instead), at most 36,864 of them, whose cropped picture covers the
    /// surface.
    pub fn check_limits(&self, width: u16, height: u16) -> Result<(), Error> {
        let refuse = |what: String| Err(Error::new(format!("an SPS {what}")));
        if ![66, 77, 100].contains(&self.profile_idc) {
            return refuse(format!("of profile {}", self.profile_idc));
        }
        if let Some(h) = &self.high {
            if h.chroma_format_idc != 1 {
                return refuse(format!("of chroma_format_idc {}", h.chroma_format_idc));
            }
            if h.bit_depth_luma_minus8 != 0 || h.bit_depth_chroma_minus8 != 0 {
                return refuse(format!(
                    "of {} and {} bits",
                    h.bit_depth_luma_minus8 + 8,
                    h.bit_depth_chroma_minus8 + 8
                ));
            }
            if h.qpprime_y_zero_transform_bypass_flag {
                return refuse("with qpprime_y_zero_transform_bypass_flag".into());
            }
        }
        if !self.frame_mbs_only_flag {
            return refuse("of interlaced fields (frame_mbs_only_flag 0)".into());
        }
        if self.level_idc > MAX_LEVEL {
            return refuse(format!("of level_idc {}, over {MAX_LEVEL}", self.level_idc));
        }
        if self.max_num_ref_frames > MAX_REF_FRAMES {
            return refuse(format!(
                "of {} reference frames, over {MAX_REF_FRAMES}",
                self.max_num_ref_frames
            ));
        }
        let (mw, mh) = self.macroblocks();
        if mw * mh > MAX_MACROBLOCKS {
            return refuse(format!(
                "of {mw} × {mh} macroblocks, over {MAX_MACROBLOCKS}"
            ));
        }
        // Across, the surface rounded up to 16 or to 32: Windows pads an AVC444v2 picture's
        // width to 32, so that its auxiliary view's halves are whole
        // macroblocks. Down, rounded up to 16.
        let across = u64::from(width).div_ceil(16);
        let want = (across, u64::from(height).div_ceil(16));
        if !(mw == across || mw == across.next_multiple_of(2)) || mh != want.1 {
            return refuse(format!(
                "of {mw} × {mh} macroblocks for a {width} × {height} surface ({} × {})",
                want.0, want.1
            ));
        }
        // Its picture (the macroblocks less the cropping) covers the surface: every region rect
        // within the surface lies within the picture.
        let (pw, ph) = self.picture_size()?;
        if pw < u32::from(width) || ph < u32::from(height) {
            return refuse(format!(
                "whose {pw} × {ph} picture doesn't cover its {width} × {height} surface"
            ));
        }
        Ok(())
    }

    /// The gateway's rewrite: a pure function of the SPS. The VUI is added
    /// if absent; its colour is BT.709 at full range ([`COLOUR`]); a `bitstream_restriction` is
    /// kept as it is, or added with the values implied when absent, `max_dec_frame_buffering` =
    /// `max_num_ref_frames`, and `max_num_reorder_frames` 0 for `pic_order_cnt_type` 2, or
    /// `max_num_ref_frames` for types 0 and 1 (the conservative value).
    pub fn rewritten(&self) -> Self {
        let mut sps = self.clone();
        let refs = sps.max_num_ref_frames;
        let reorder = match sps.pic_order_cnt {
            PicOrderCnt::Type2 => 0,
            PicOrderCnt::Type0 { .. } | PicOrderCnt::Type1 { .. } => refs,
        };
        let vui = sps.vui.get_or_insert_with(Vui::default);
        vui.video_signal = Some(COLOUR);
        vui.bitstream_restriction
            .get_or_insert(BitstreamRestriction {
                motion_vectors_over_pic_boundaries_flag: true,
                max_bytes_per_pic_denom: 2,
                max_bits_per_mb_denom: 1,
                log2_max_mv_length_horizontal: 16,
                log2_max_mv_length_vertical: 16,
                max_num_reorder_frames: reorder,
                max_dec_frame_buffering: refs,
            });
        sps
    }
}

/// Rewrites an SPS NAL unit's bytes ([`Sps::rewritten`]).
pub fn rewrite(nal_unit: &[u8]) -> Result<Vec<u8>, Error> {
    Ok(Sps::parse(nal_unit)?.rewritten().write())
}

/// One `scaling_list()` (7.3.2.1.1.1): its `delta_scale`s as read. It stops where the syntax
/// does, at a `nextScale` of 0.
fn scaling_list(r: &mut BitReader, size: usize) -> Result<Vec<i32>, Error> {
    let mut deltas = Vec::new();
    let (mut last, mut next) = (8i32, 8i32);
    for _ in 0..size {
        if next != 0 {
            let delta = r.se()?;
            if !(-128..=127).contains(&delta) {
                return Err(Error::new(format!(
                    "a scaling list's delta_scale of {delta}"
                )));
            }
            deltas.push(delta);
            next = (last + delta + 256).rem_euclid(256);
        }
        if next != 0 {
            last = next;
        }
    }
    Ok(deltas)
}

impl Vui {
    fn parse(r: &mut BitReader) -> Result<Self, Error> {
        let aspect_ratio = if r.flag()? {
            let idc = r.u8()?;
            let sar = if idc == 255 {
                Some((r.bits(16)? as u16, r.bits(16)? as u16))
            } else {
                None
            };
            Some((idc, sar))
        } else {
            None
        };
        let overscan = if r.flag()? { Some(r.flag()?) } else { None };
        let video_signal = if r.flag()? {
            let video_format = r.bits(3)? as u8;
            let video_full_range_flag = r.flag()?;
            let colour = if r.flag()? {
                Some((r.u8()?, r.u8()?, r.u8()?))
            } else {
                None
            };
            Some(VideoSignal {
                video_format,
                video_full_range_flag,
                colour,
            })
        } else {
            None
        };
        let chroma_loc = if r.flag()? {
            Some((
                r.ue_max(5, "chroma_sample_loc_type_top_field")?,
                r.ue_max(5, "chroma_sample_loc_type_bottom_field")?,
            ))
        } else {
            None
        };
        let timing = if r.flag()? {
            Some((r.bits(32)?, r.bits(32)?, r.flag()?))
        } else {
            None
        };
        let nal_hrd = if r.flag()? {
            Some(Hrd::parse(r)?)
        } else {
            None
        };
        let vcl_hrd = if r.flag()? {
            Some(Hrd::parse(r)?)
        } else {
            None
        };
        let low_delay_hrd_flag = (nal_hrd.is_some() || vcl_hrd.is_some()) && r.flag()?;
        let pic_struct_present_flag = r.flag()?;
        let bitstream_restriction = if r.flag()? {
            Some(BitstreamRestriction {
                motion_vectors_over_pic_boundaries_flag: r.flag()?,
                max_bytes_per_pic_denom: r.ue_max(16, "max_bytes_per_pic_denom")?,
                max_bits_per_mb_denom: r.ue_max(16, "max_bits_per_mb_denom")?,
                log2_max_mv_length_horizontal: r.ue_max(16, "log2_max_mv_length_horizontal")?,
                log2_max_mv_length_vertical: r.ue_max(16, "log2_max_mv_length_vertical")?,
                max_num_reorder_frames: r.ue()?,
                max_dec_frame_buffering: r.ue()?,
            })
        } else {
            None
        };
        Ok(Self {
            aspect_ratio,
            overscan,
            video_signal,
            chroma_loc,
            timing,
            nal_hrd,
            vcl_hrd,
            low_delay_hrd_flag,
            pic_struct_present_flag,
            bitstream_restriction,
        })
    }

    fn write(&self, w: &mut BitWriter) {
        w.flag(self.aspect_ratio.is_some());
        if let Some((idc, sar)) = self.aspect_ratio {
            w.u8(idc);
            if idc == 255 {
                let (sw, sh) = sar.unwrap_or_default();
                w.bits(u32::from(sw), 16);
                w.bits(u32::from(sh), 16);
            }
        }
        w.flag(self.overscan.is_some());
        if let Some(o) = self.overscan {
            w.flag(o);
        }
        w.flag(self.video_signal.is_some());
        if let Some(v) = self.video_signal {
            w.bits(u32::from(v.video_format), 3);
            w.flag(v.video_full_range_flag);
            w.flag(v.colour.is_some());
            if let Some((p, t, m)) = v.colour {
                w.u8(p);
                w.u8(t);
                w.u8(m);
            }
        }
        w.flag(self.chroma_loc.is_some());
        if let Some((top, bottom)) = self.chroma_loc {
            w.ue(top);
            w.ue(bottom);
        }
        w.flag(self.timing.is_some());
        if let Some((units, scale, fixed)) = self.timing {
            w.bits(units, 32);
            w.bits(scale, 32);
            w.flag(fixed);
        }
        for hrd in [&self.nal_hrd, &self.vcl_hrd] {
            w.flag(hrd.is_some());
            if let Some(hrd) = hrd {
                hrd.write(w);
            }
        }
        if self.nal_hrd.is_some() || self.vcl_hrd.is_some() {
            w.flag(self.low_delay_hrd_flag);
        }
        w.flag(self.pic_struct_present_flag);
        w.flag(self.bitstream_restriction.is_some());
        if let Some(b) = self.bitstream_restriction {
            w.flag(b.motion_vectors_over_pic_boundaries_flag);
            w.ue(b.max_bytes_per_pic_denom);
            w.ue(b.max_bits_per_mb_denom);
            w.ue(b.log2_max_mv_length_horizontal);
            w.ue(b.log2_max_mv_length_vertical);
            w.ue(b.max_num_reorder_frames);
            w.ue(b.max_dec_frame_buffering);
        }
    }
}

impl Hrd {
    fn parse(r: &mut BitReader) -> Result<Self, Error> {
        let count = r.ue_max(31, "cpb_cnt_minus1")? + 1;
        let bit_rate_scale = r.bits(4)? as u8;
        let cpb_size_scale = r.bits(4)? as u8;
        let mut cpbs = Vec::with_capacity(count as usize);
        for _ in 0..count {
            cpbs.push((r.ue()?, r.ue()?, r.flag()?));
        }
        Ok(Self {
            bit_rate_scale,
            cpb_size_scale,
            cpbs,
            initial_cpb_removal_delay_length_minus1: r.bits(5)? as u8,
            cpb_removal_delay_length_minus1: r.bits(5)? as u8,
            dpb_output_delay_length_minus1: r.bits(5)? as u8,
            time_offset_length: r.bits(5)? as u8,
        })
    }

    fn write(&self, w: &mut BitWriter) {
        w.ue(self.cpbs.len() as u32 - 1);
        w.bits(u32::from(self.bit_rate_scale), 4);
        w.bits(u32::from(self.cpb_size_scale), 4);
        for &(rate, size, cbr) in &self.cpbs {
            w.ue(rate);
            w.ue(size);
            w.flag(cbr);
        }
        w.bits(u32::from(self.initial_cpb_removal_delay_length_minus1), 5);
        w.bits(u32::from(self.cpb_removal_delay_length_minus1), 5);
        w.bits(u32::from(self.dpb_output_delay_length_minus1), 5);
        w.bits(u32::from(self.time_offset_length), 5);
    }
}
