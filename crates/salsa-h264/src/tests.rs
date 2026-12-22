//! The tests of `salsa-h264`: SPSs from the reference machine's AVC host, and SPSs built by hand.

use crate::avc::{self, AvcCodec, Payload, Rect16, ViewKind};
use crate::nal;
use crate::sps::{self, BitstreamRestriction, Hrd, PicOrderCnt, Sps, Vui};

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// The reference machine's AVC420 SPSs, header byte included.
const SPS_1024: &str = "6742c01f8c68040061a01e1108d4";
const SPS_1080: &str = "6742c0288c680780227e5807844235";
const PPS: &str = "68ce3c80";

/// A hand-built SPS: Constrained Baseline 3.1, 64 × 48 macroblocks, POC type 2, no VUI.
fn built() -> Sps {
    Sps {
        header: 0x67,
        profile_idc: 66,
        constraint_flags: 0xC0,
        level_idc: 31,
        seq_parameter_set_id: 0,
        high: None,
        log2_max_frame_num_minus4: 0,
        pic_order_cnt: PicOrderCnt::Type2,
        max_num_ref_frames: 1,
        gaps_in_frame_num_value_allowed_flag: false,
        pic_width_in_mbs_minus1: 63,
        pic_height_in_map_units_minus1: 47,
        frame_mbs_only_flag: true,
        mb_adaptive_frame_field_flag: false,
        direct_8x8_inference_flag: true,
        frame_cropping: None,
        vui: None,
    }
}

fn high() -> sps::HighFields {
    sps::HighFields {
        chroma_format_idc: 1,
        separate_colour_plane_flag: false,
        bit_depth_luma_minus8: 0,
        bit_depth_chroma_minus8: 0,
        qpprime_y_zero_transform_bypass_flag: false,
        scaling_matrix: None,
    }
}

fn parse(nal_unit: &[u8]) -> Sps {
    Sps::parse(nal_unit).unwrap()
}

#[test]
fn sps_rewrite_tags_colour_and_limits_reordering() {
    // The reference machine's SPS: its bitstream_restriction kept as it is, and the colour
    // description added.
    let original = parse(&hex(SPS_1024));
    let restriction = original
        .vui
        .as_ref()
        .and_then(|v| v.bitstream_restriction)
        .expect("the reference machine's SPS has a bitstream_restriction");
    assert_eq!(
        (
            restriction.max_num_reorder_frames,
            restriction.max_dec_frame_buffering
        ),
        (0, 1)
    );
    assert_eq!(original.vui.as_ref().unwrap().video_signal, None);
    let rewritten = parse(&sps::rewrite(&hex(SPS_1024)).unwrap());
    let vui = rewritten.vui.as_ref().unwrap();
    let signal = vui.video_signal.unwrap();
    assert_eq!(signal.video_format, 5);
    assert!(signal.video_full_range_flag);
    assert_eq!(signal.colour, Some((1, 13, 1)));
    assert_eq!(vui.bitstream_restriction, Some(restriction));
    // Nothing else changed.
    let mut expected = original.clone();
    expected.vui.as_mut().unwrap().video_signal = Some(sps::COLOUR);
    assert_eq!(rewritten, expected);

    // A host's own colour values are replaced: RDP's AVC is BT.709 full range.
    let mut limited = original.clone();
    limited.vui.as_mut().unwrap().video_signal = Some(sps::VideoSignal {
        video_format: 2,
        video_full_range_flag: false,
        colour: Some((6, 6, 6)),
    });
    let r = parse(&sps::rewrite(&limited.write()).unwrap());
    assert_eq!(r.vui.unwrap().video_signal, Some(sps::COLOUR));

    // No VUI: one is added, with the colour and a bitstream_restriction whose reorder is 0 for
    // POC type 2, and max_num_ref_frames for types 0 and 1.
    for (poc, refs, reorder) in [
        (PicOrderCnt::Type2, 1, 0),
        (PicOrderCnt::Type2, 4, 0),
        (
            PicOrderCnt::Type0 {
                log2_max_pic_order_cnt_lsb_minus4: 2,
            },
            3,
            3,
        ),
        (
            PicOrderCnt::Type1 {
                delta_pic_order_always_zero_flag: false,
                offset_for_non_ref_pic: -2,
                offset_for_top_to_bottom_field: 1,
                offset_for_ref_frame: vec![0, 2, -3],
            },
            2,
            2,
        ),
    ] {
        let mut s = built();
        s.pic_order_cnt = poc.clone();
        s.max_num_ref_frames = refs;
        let r = parse(&sps::rewrite(&s.write()).unwrap());
        let vui = r.vui.clone().expect("a VUI is added");
        assert_eq!(vui.video_signal, Some(sps::COLOUR));
        assert_eq!(
            vui.bitstream_restriction,
            Some(BitstreamRestriction {
                motion_vectors_over_pic_boundaries_flag: true,
                max_bytes_per_pic_denom: 2,
                max_bits_per_mb_denom: 1,
                log2_max_mv_length_horizontal: 16,
                log2_max_mv_length_vertical: 16,
                max_num_reorder_frames: reorder,
                max_dec_frame_buffering: refs,
            }),
            "{poc:?}"
        );
        assert_eq!(vui.aspect_ratio, None);
        assert_eq!(vui.timing, None);
        assert_eq!(r.pic_order_cnt, poc);
    }

    // Timing, HRD, aspect ratio, overscan, chroma location and pic_struct survive.
    let hrd = Hrd {
        bit_rate_scale: 4,
        cpb_size_scale: 3,
        cpbs: vec![(1999, 3999, false), (2999, 5999, true)],
        initial_cpb_removal_delay_length_minus1: 23,
        cpb_removal_delay_length_minus1: 23,
        dpb_output_delay_length_minus1: 23,
        time_offset_length: 24,
    };
    let mut s = built();
    s.vui = Some(Vui {
        aspect_ratio: Some((255, Some((4, 3)))),
        overscan: Some(false),
        video_signal: None,
        chroma_loc: Some((1, 1)),
        timing: Some((1, 60, true)),
        nal_hrd: Some(hrd.clone()),
        vcl_hrd: Some(hrd),
        low_delay_hrd_flag: true,
        pic_struct_present_flag: true,
        bitstream_restriction: None,
    });
    let r = parse(&sps::rewrite(&s.write()).unwrap());
    let (before, after) = (s.vui.unwrap(), r.vui.unwrap());
    assert_eq!(after.aspect_ratio, before.aspect_ratio);
    assert_eq!(after.overscan, before.overscan);
    assert_eq!(after.chroma_loc, before.chroma_loc);
    assert_eq!(after.timing, before.timing);
    assert_eq!(after.nal_hrd, before.nal_hrd);
    assert_eq!(after.vcl_hrd, before.vcl_hrd);
    assert!(after.low_delay_hrd_flag && after.pic_struct_present_flag);
    assert_eq!(after.video_signal, Some(sps::COLOUR));
    assert_eq!(
        after.bitstream_restriction.unwrap().max_num_reorder_frames,
        0
    );

    // The NAL header byte is kept.
    let mut s = built();
    s.header = 0x27;
    assert_eq!(sps::rewrite(&s.write()).unwrap()[0], 0x27);
}

#[test]
fn sps_rewrite_is_a_pure_function_of_the_sps() {
    for sps_hex in [SPS_1024, SPS_1080] {
        let a = sps::rewrite(&hex(sps_hex)).unwrap();
        let b = sps::rewrite(&hex(sps_hex)).unwrap();
        assert_eq!(a, b, "equal SPSs give equal bytes");
        // A rewritten SPS rewrites to itself.
        assert_eq!(sps::rewrite(&a).unwrap(), a);
        // It parses back to the SPS with the new fields.
        let mut want = parse(&hex(sps_hex));
        want.vui.as_mut().unwrap().video_signal = Some(sps::COLOUR);
        assert_eq!(parse(&a), want);
    }
    // OpenH264 rotates seq_parameter_set_id. Two SPSs that differ only in their id give outputs
    // that differ only there.
    for id in [1, 7, 31] {
        let base = parse(&hex(SPS_1080));
        let mut other = base.clone();
        other.seq_parameter_set_id = id;
        let (a, b) = (
            parse(&sps::rewrite(&base.write()).unwrap()),
            parse(&sps::rewrite(&other.write()).unwrap()),
        );
        assert_ne!(a, b);
        let mut b_as_a = b.clone();
        b_as_a.seq_parameter_set_id = base.seq_parameter_set_id;
        assert_eq!(a, b_as_a, "id {id}");
    }
    // A built SPS with no VUI, and one with a high profile's fields and scaling lists.
    let mut s = built();
    s.profile_idc = 100;
    s.constraint_flags = 0;
    s.high = Some(sps::HighFields {
        scaling_matrix: Some(vec![
            Some(vec![3, -4, -7]),
            None,
            Some(vec![-8]),
            None,
            None,
            None,
            Some(vec![1; 64]),
            None,
        ]),
        ..high()
    });
    let written = s.write();
    assert_eq!(
        parse(&written),
        s,
        "the writer writes back what the parser read"
    );
    let r = sps::rewrite(&written).unwrap();
    assert_eq!(sps::rewrite(&r).unwrap(), r);
    assert_eq!(sps::rewrite(&written).unwrap(), r);
}

#[test]
fn sps_limits_refuse_what_salsa_frame_and_browsers_may_not_decode() {
    let ok = built();
    ok.check_limits(1024, 768).unwrap();
    parse(&hex(SPS_1024)).check_limits(1024, 768).unwrap();
    parse(&hex(SPS_1080)).check_limits(1920, 1080).unwrap();
    let mut main = built();
    main.profile_idc = 77;
    main.check_limits(1024, 768).unwrap();
    let mut hi = built();
    hi.profile_idc = 100;
    hi.high = Some(high());
    hi.check_limits(1024, 768).unwrap();

    let refused = |s: Sps, w: u16, h: u16, why: &str| {
        // Each refusal also survives a write and a parse: it is the SPS's, not the struct's.
        let s = parse(&s.write());
        let e = s.check_limits(w, h).unwrap_err();
        assert!(e.0.contains(why), "{why}: {e}");
    };
    let mut s = built();
    s.profile_idc = 244;
    s.high = Some(high());
    refused(s, 1024, 768, "profile 244");
    let mut s = built();
    s.profile_idc = 100;
    s.high = Some(sps::HighFields {
        chroma_format_idc: 3,
        ..high()
    });
    refused(s, 1024, 768, "chroma_format_idc 3");
    let mut s = built();
    s.profile_idc = 100;
    s.high = Some(sps::HighFields {
        bit_depth_luma_minus8: 2,
        bit_depth_chroma_minus8: 2,
        ..high()
    });
    refused(s, 1024, 768, "10 and 10 bits");
    let mut s = built();
    s.profile_idc = 100;
    s.high = Some(sps::HighFields {
        qpprime_y_zero_transform_bypass_flag: true,
        ..high()
    });
    refused(s, 1024, 768, "transform_bypass");
    let mut s = built();
    s.frame_mbs_only_flag = false;
    s.pic_height_in_map_units_minus1 = 23;
    refused(s, 1024, 768, "interlaced");
    let mut s = built();
    s.level_idc = 60;
    refused(s, 1024, 768, "level_idc 60");
    let mut s = built();
    s.max_num_ref_frames = 17;
    refused(s, 1024, 768, "17 reference frames");
    // 8192 × 4608 is 512 × 288 macroblocks: 147,456.
    let mut s = built();
    s.pic_width_in_mbs_minus1 = 511;
    s.pic_height_in_map_units_minus1 = 287;
    refused(s, 8192, 4608, "over 36864");
    // 4096 × 2304 is exactly 36,864: allowed.
    let mut s = built();
    s.pic_width_in_mbs_minus1 = 255;
    s.pic_height_in_map_units_minus1 = 143;
    s.level_idc = 52;
    s.check_limits(4096, 2304).unwrap();
    // Macroblocks that aren't the surface rounded up to 16.
    refused(built(), 1040, 768, "for a 1040 × 768 surface");
    refused(built(), 1024, 752, "for a 1024 × 752 surface");
    built().check_limits(1009, 753).unwrap();
    // Across, the surface rounded up to 32 also passes (Windows' AVC444v2):
    // 1000 is 63 macroblocks, padded to 64. Not further: 990 is 62, and 64 is two more. Down,
    // only 16 (1024 × 752 above).
    built().check_limits(1000, 768).unwrap();
    refused(built(), 990, 768, "for a 990 × 768 surface");
    // A cropping that leaves less than the surface.
    let mut s = built();
    s.frame_cropping = Some([0, 0, 0, 4]);
    refused(s.clone(), 1024, 768, "doesn't cover");
    refused(s.clone(), 1024, 761, "doesn't cover");
    s.check_limits(1024, 760).unwrap();

    // A hostile SPS: an exp-Golomb code with 32 leading zeros, and one that ends early.
    let mut bad = vec![0x67, 66, 0xC0, 31];
    bad.extend([0, 0, 0, 0, 0x80]);
    assert!(Sps::parse(&bad).is_err());
    assert!(Sps::parse(&hex(SPS_1024)[..8]).is_err());
    assert!(Sps::parse(&[0x67]).is_err());
    assert!(Sps::parse(&[]).is_err());
    assert!(Sps::parse(&hex(PPS)).is_err());

    // Random bytes after a valid start never panic, never read past the input, and whatever
    // parses writes back to what it parsed.
    let mut rng = Rng(0x3636_3636);
    let base = hex(SPS_1080);
    for _ in 0..20_000 {
        let mut bytes = base[..4].to_vec();
        let len = (rng.next() % 40) as usize;
        bytes.extend((0..len).map(|_| rng.next() as u8));
        if let Ok(s) = Sps::parse(&bytes) {
            assert_eq!(parse(&s.write()), s);
            let r = s.rewritten();
            assert_eq!(parse(&r.write()), r);
        }
        let _ = avc::checked(AvcCodec::Avc444, 1920, 1080, &bytes);
    }
}

/// An access unit: start codes, then each NAL unit.
fn au(nals: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, n) in nals.iter().enumerate() {
        out.extend(if i == 0 {
            &[0, 0, 0, 1][..]
        } else {
            &[0, 0, 1][..]
        });
        out.extend(*n);
    }
    out
}

fn avc420(rects: &[Rect16], access_unit: &[u8]) -> Vec<u8> {
    let mut out = (rects.len() as u32).to_le_bytes().to_vec();
    for r in rects {
        for v in [r.left, r.top, r.right, r.bottom] {
            out.extend(v.to_le_bytes());
        }
    }
    for i in 0..rects.len() {
        out.extend([22, 100 - (i % 100) as u8]);
    }
    out.extend(access_unit);
    out
}

fn avc444(lc: u32, first: u32, streams: &[&[u8]]) -> Vec<u8> {
    let mut out = (lc << 30 | first).to_le_bytes().to_vec();
    for s in streams {
        out.extend(*s);
    }
    out
}

const IDR: &[u8] = &[0x65, 0x88, 0x84, 0x21];
const P: &[u8] = &[0x41, 0x9a, 0x02, 0x04];

fn rect(left: u16, top: u16, right: u16, bottom: u16) -> Rect16 {
    Rect16 {
        left,
        top,
        right,
        bottom,
    }
}

#[test]
fn avc_bitmap_streams_parse_and_rebuild() {
    let sps = hex(SPS_1024);
    let pps = hex(PPS);
    let key = au(&[&sps, &pps, IDR]);
    let inter = au(&[P]);
    let rects = [rect(0, 0, 1024, 768), rect(64, 64, 128, 128)];
    let main = avc420(&rects, &key);
    let aux = avc420(&rects[1..], &inter);

    // AVC420: one main view.
    let p = Payload::parse(AvcCodec::Avc420, &main).unwrap();
    assert_eq!(p.views.len(), 1);
    assert_eq!(p.views[0].kind, ViewKind::Main);
    assert_eq!(p.views[0].rects, rects);
    assert_eq!(p.views[0].quant, &[22, 100, 22, 99]);
    assert_eq!(p.views[0].access_unit, key.as_slice());
    assert_eq!(p.build(std::slice::from_ref(&key)), main);
    let (_, infos) = avc::checked(AvcCodec::Avc420, 1024, 768, &main).unwrap();
    assert!(infos[0].starts_stream());
    assert_eq!(infos[0].codec.as_deref(), Some("avc1.42c01f"));
    assert_eq!(infos[0].picture, Some((1024, 768)));

    // AVC444, LC 0: the main view in the first cbAvc420EncodedBitstream1 bytes, then the
    // auxiliary view.
    for codec in [AvcCodec::Avc444, AvcCodec::Avc444v2] {
        let both = avc444(0, main.len() as u32, &[&main, &aux]);
        let p = Payload::parse(codec, &both).unwrap();
        assert_eq!(p.lc, Some(0));
        assert_eq!(
            p.views.iter().map(|v| v.kind).collect::<Vec<_>>(),
            [ViewKind::Main, ViewKind::Aux]
        );
        assert_eq!(p.views[1].access_unit, inter.as_slice());
        assert_eq!(p.build(&[key.clone(), inter.clone()]), both);
        let (_, infos) = avc::checked(codec, 1024, 768, &both).unwrap();
        assert!(infos[0].idr && !infos[1].idr);
        // LC 1 (main only) and LC 2 (auxiliary only), each with both encodings of the length.
        for (lc, kind, stream) in [(1, ViewKind::Main, &main), (2, ViewKind::Aux, &aux)] {
            for first in [0, stream.len() as u32] {
                let one = avc444(lc, first, &[stream]);
                let p = Payload::parse(codec, &one).unwrap();
                assert_eq!(
                    (p.lc, p.views.len(), p.views[0].kind),
                    (Some(lc as u8), 1, kind)
                );
                assert_eq!(p.length_zero, first == 0);
                assert_eq!(
                    p.build(&[p.views[0].access_unit.to_vec()]),
                    one,
                    "LC {lc}, length {first}"
                );
            }
        }
    }

    // Refused: LC 3, a length past the end, LC 1 with another length, 8,193 rects, a rect
    // outside the surface, rects past the end, no access unit.
    let refused = |codec, data: &[u8], why: &str| {
        let e = avc::checked(codec, 1024, 768, data).unwrap_err();
        assert!(e.0.contains(why), "{why}: {e}");
    };
    refused(AvcCodec::Avc444, &avc444(3, 0, &[&main]), "LC 3");
    refused(
        AvcCodec::Avc444v2,
        &avc444(0, main.len() as u32 + aux.len() as u32 + 1, &[&main, &aux]),
        "run past its end",
    );
    refused(AvcCodec::Avc444, &avc444(1, 5, &[&main]), "neither 0 nor");
    refused(
        AvcCodec::Avc420,
        &avc420(&vec![rect(0, 0, 1, 1); 8193], &key),
        "8193 region rects",
    );
    avc::checked(
        AvcCodec::Avc420,
        1024,
        768,
        &avc420(&vec![rect(0, 0, 1, 1); 8192], &key),
    )
    .unwrap();
    refused(
        AvcCodec::Avc420,
        &avc420(&[rect(0, 0, 1025, 768)], &key),
        "region rect",
    );
    refused(
        AvcCodec::Avc420,
        &avc420(&[rect(10, 0, 9, 768)], &key),
        "region rect",
    );
    refused(AvcCodec::Avc420, &main[..20], "run past its end");
    refused(AvcCodec::Avc420, &avc420(&rects, &[]), "no access unit");
    refused(AvcCodec::Avc420, &[1, 0], "fewer than 4 bytes");
    // A view's NAL units: an unknown type, no slice, both kinds of slice, no start code.
    refused(
        AvcCodec::Avc420,
        &avc420(&rects, &au(&[&sps, &pps, &[0x74, 1], IDR])),
        "type 20",
    );
    refused(
        AvcCodec::Avc420,
        &avc420(&rects, &au(&[&sps, &pps])),
        "no slice",
    );
    refused(
        AvcCodec::Avc420,
        &avc420(&rects, &au(&[IDR, P])),
        "both IDR and non-IDR",
    );
    refused(
        AvcCodec::Avc420,
        &avc420(&rects, &[0x65, 1, 2]),
        "start code",
    );
    // An SPS of another size than the surface.
    let e = avc::checked(AvcCodec::Avc420, 1920, 1080, &main).unwrap_err();
    assert!(e.0.contains("1920 × 1080 surface"), "{e}");

    // A rebuild with a longer SPS sets the new length: LC 0's first length, and AVC420's.
    for codec in [AvcCodec::Avc444, AvcCodec::Avc444v2] {
        let both = avc444(0, main.len() as u32, &[&main, &aux]);
        let p = Payload::parse(codec, &both).unwrap();
        let (rebuilt, rewritten) = avc::rewrite_payload(&p).unwrap();
        assert_eq!(rewritten, 1);
        assert!(rebuilt.len() > both.len());
        let q = Payload::parse(codec, &rebuilt).unwrap();
        let first = u32::from_le_bytes(rebuilt[..4].try_into().unwrap());
        assert_eq!(
            first as usize,
            4 + 2 * 8 + 2 * 2 + q.views[0].access_unit.len()
        );
        assert_eq!(q.views[1].access_unit, inter.as_slice());
        let nals = nal::split(q.views[0].access_unit).unwrap();
        assert_eq!(nals[0].bytes, sps::rewrite(&sps).unwrap());
        assert_eq!(nals[1].bytes, pps.as_slice());
        assert_eq!(nals[2].bytes, IDR);
        // LC 1 with length 0 keeps 0; with the rest's length gets the new rest's.
        for first in [0, main.len() as u32] {
            let one = avc444(1, first, &[&main]);
            let (rebuilt, _) = avc::rewrite_payload(&Payload::parse(codec, &one).unwrap()).unwrap();
            let got = u32::from_le_bytes(rebuilt[..4].try_into().unwrap());
            let want = if first == 0 {
                0
            } else {
                (rebuilt.len() - 4) as u32
            };
            assert_eq!(got, 1 << 30 | want);
        }
    }
    let p = Payload::parse(AvcCodec::Avc420, &main).unwrap();
    let (rebuilt, _) = avc::rewrite_payload(&p).unwrap();
    let q = Payload::parse(AvcCodec::Avc420, &rebuilt).unwrap();
    assert_eq!(q.views[0].rects, rects);
    assert_eq!(q.views[0].quant, p.views[0].quant);
}

/// A small deterministic generator (xorshift).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn nal_units_round_trip_emulation_prevention() {
    let mut rng = Rng(0x05a1_5a36);
    for case in 0..2000 {
        let len = (rng.next() % 64) as usize;
        // Mostly zeros and small bytes, so that 00 00 0x runs are common.
        let mut rbsp: Vec<u8> = (0..len)
            .map(|_| match rng.next() % 8 {
                0..=3 => 0,
                4 => 1,
                5 => 2,
                6 => 3,
                _ => rng.next() as u8,
            })
            .collect();
        // An RBSP ends in its stop bit, and a CABAC slice's may then have cabac_zero_words.
        rbsp.push(0x80);
        for _ in 0..case % 3 {
            rbsp.extend([0, 0]);
        }
        let ebsp = nal::escape(&rbsp);
        assert_eq!(nal::unescape(&ebsp), rbsp, "case {case}: {rbsp:02x?}");
        // No start code or forbidden run survives: 00 00 then 00, 01, 02 or 03 never appears
        // unescaped.
        for w in ebsp.windows(3) {
            assert!(
                !(w[0] == 0 && w[1] == 0 && w[2] <= 2),
                "case {case}: {ebsp:02x?}"
            );
        }
        assert_ne!(ebsp.last(), Some(&0));
        if case % 3 > 0 {
            assert!(ebsp.ends_with(&[0, 0, 3]), "case {case}: {ebsp:02x?}");
        }
        // A NAL unit built from it splits back out of an access unit, either start code.
        let mut unit = vec![0x06];
        unit.extend(&ebsp);
        let stream = au(&[&unit, IDR]);
        let nals = nal::split(&stream).unwrap();
        assert_eq!(nals.len(), 2);
        assert_eq!(nals[0].bytes, unit.as_slice());
        assert_eq!(nals[0].start, 4);
        assert_eq!(nals[1].bytes, IDR);
    }
    // Known cases.
    assert_eq!(nal::escape(&[5, 0, 0]), [5, 0, 0, 3]);
    assert_eq!(nal::unescape(&[5, 0, 0, 3]), [5, 0, 0]);
    assert_eq!(nal::escape(&[0, 0, 1, 0, 0, 3]), [0, 0, 3, 1, 0, 0, 3, 3]);
    assert_eq!(nal::escape(&[0, 0, 4]), [0, 0, 4]);
    assert_eq!(nal::unescape(&[0, 0, 3, 3]), [0, 0, 3]);
    // Splitting: trailing zero bytes belong to no NAL unit; a forbidden bit is refused.
    let stream = [0, 0, 1, 0x67, 1, 0, 0, 0, 0, 1, 0x68, 2, 0, 0];
    let nals = nal::split(&stream).unwrap();
    assert_eq!(
        nals.iter().map(|n| n.bytes).collect::<Vec<_>>(),
        [&[0x67, 1][..], &[0x68, 2]]
    );
    assert!(nal::split(&[0, 0, 1, 0xE5, 1]).is_err());
    assert!(nal::split(&[0, 0, 1]).is_err());
    assert!(nal::split(&[1, 0, 0, 1, 0x65]).is_err());
}

#[test]
fn codec_string_and_picture_size_from_the_sps() {
    let s = parse(&hex(SPS_1024));
    assert_eq!(s.codec(), "avc1.42c01f");
    assert_eq!(s.macroblocks(), (64, 48));
    assert_eq!(s.picture_size().unwrap(), (1024, 768));
    assert_eq!(s.pic_order_cnt, PicOrderCnt::Type2);
    let s = parse(&hex(SPS_1080));
    assert_eq!(s.codec(), "avc1.42c028");
    assert_eq!(s.macroblocks(), (120, 68));
    assert_eq!(s.frame_cropping, Some([0, 0, 0, 4]));
    assert_eq!(s.picture_size().unwrap(), (1920, 1080));
    // The rewrite changes neither.
    let r = parse(&sps::rewrite(&hex(SPS_1080)).unwrap());
    assert_eq!(
        (r.codec(), r.picture_size().unwrap()),
        (s.codec(), (1920, 1080))
    );
    // A high profile's codec string, and cropping on the left and right.
    let mut h = built();
    h.profile_idc = 100;
    h.constraint_flags = 0;
    h.level_idc = 40;
    h.high = Some(high());
    h.frame_cropping = Some([1, 2, 0, 0]);
    assert_eq!(h.codec(), "avc1.640028");
    assert_eq!(h.picture_size().unwrap(), (1018, 768));
    // A crop of the whole picture is refused.
    let mut c = built();
    c.frame_cropping = Some([0, 0, 0, 384]);
    assert!(c.picture_size().is_err());
}

/// Windows Server 2025's AVC444v2 SPS (the AVC GPO, a 1254 × 300 surface; from
/// testdata/rdp/gfx/hosts/server2025-gpo-video.sgfx): its width is padded to 32, 80 macroblocks
/// where 1254 needs 79, and no cropping (a 1280 × 304 picture). It passes; a width whose
/// macroblocks are already even doesn't, and the height isn't padded.
#[test]
fn windows_avc444v2_sps_padded_across_to_32_passes() {
    const SPS_WINDOWS_1254: &str = "674d401f959005009e9b20000003002000000781b41108c9";
    let s = parse(&hex(SPS_WINDOWS_1254));
    assert_eq!(s.macroblocks(), (80, 19));
    assert_eq!(s.picture_size().unwrap(), (1280, 304));
    s.check_limits(1254, 300).unwrap();
    s.check_limits(1250, 301).unwrap();
    // 1248 is 78 macroblocks, even: only 78 passes there.
    let e = s.check_limits(1248, 300).unwrap_err();
    assert!(e.0.contains("for a 1248 × 300 surface"), "{e}");
    // Down, only 16: 19 macroblocks are 289–304 rows, not 280.
    s.check_limits(1254, 289).unwrap();
    let e = s.check_limits(1254, 280).unwrap_err();
    assert!(e.0.contains("for a 1254 × 280 surface"), "{e}");
}

/// An access unit is droppable when it holds VCL NAL units and every one is a
/// non-IDR slice with `nal_ref_idc` 0; a key frame or any reference slice makes it not; SPS, PPS,
/// SEI and access unit delimiters are ignored. The edge and the probes read it from these headers
/// alone.
#[test]
fn an_access_unit_is_droppable_when_no_nal_unit_is_a_reference() {
    use crate::nal::droppable;
    let au = |nals: &[&[u8]]| -> Vec<u8> {
        nals.iter()
            .flat_map(|n| [&[0u8, 0, 0, 1][..], n].concat())
            .collect()
    };
    // nal_unit_type 1 with nal_ref_idc 0 (0x01) is droppable; with 1–3 (0x21, 0x41, 0x61) isn't.
    assert!(droppable(&au(&[&[0x01, 0x88, 0x84]])));
    for header in [0x21, 0x41, 0x61] {
        assert!(!droppable(&au(&[&[header, 0x88, 0x84]])), "{header:#x}");
    }
    // An IDR slice never is, whatever its nal_ref_idc says.
    assert!(!droppable(&au(&[
        &[0x67, 0x42],
        &[0x68, 0xce],
        &[0x65, 0x88]
    ])));
    assert!(!droppable(&au(&[&[0x05, 0x88]])));
    // Non-VCL units are ignored: an AUD, SEI, SPS and PPS beside a non-reference slice.
    assert!(droppable(&au(&[
        &[0x09, 0xf0],
        &[0x06, 0x05, 0x01],
        &[0x67, 0x42],
        &[0x68, 0xce],
        &[0x01, 0x9a]
    ])));
    // Every slice must be non-reference: two slices, one a reference, isn't.
    assert!(droppable(&au(&[&[0x01, 0x9a], &[0x01, 0x9b]])));
    assert!(!droppable(&au(&[&[0x01, 0x9a], &[0x41, 0x9b]])));
    // No VCL unit at all, or bytes that don't split, isn't.
    assert!(!droppable(&au(&[&[0x06, 0x05], &[0x09, 0xf0]])));
    assert!(!droppable(&[0x01, 0x02, 0x03]));
    assert!(!droppable(&[]));
    assert!(!droppable(&au(&[&[0x81, 0x00]])), "forbidden_zero_bit");
}
