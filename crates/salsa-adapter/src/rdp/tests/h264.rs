//! The Video profile's capability sets and confirm, and the AVC relay, with H.264 built
//! at test time by OpenH264's encoder from YUV planes the tests fill.

use openh264::OpenH264API;
use openh264::encoder::{Encoder, EncoderConfig, IntraFramePeriod};
use openh264::formats::YUVBuffer;
use salsa_h264::avc::{Avc420, Payload, Rect16, ViewKind};
use salsa_h264::{AvcCodec, nal};
use salsa_proto::display::{CODEC_AVC420, CODEC_AVC444V2};

use super::*;
use crate::rdp::gfx::GfxProfile;

/// `frames` access units of a `w` × `h` picture that changes each frame: the first an IDR with
/// its SPS and PPS, the rest P-slices.
pub(crate) fn h264_stream(w: usize, h: usize, frames: usize) -> Vec<Vec<u8>> {
    let config = EncoderConfig::new()
        .skip_frames(false)
        .intra_frame_period(IntraFramePeriod::from_num_frames(0))
        .scene_change_detect(false);
    let mut encoder = Encoder::with_api_config(OpenH264API::from_source(), config).unwrap();
    (0..frames)
        .map(|i| {
            let mut yuv = vec![0u8; w * h * 3 / 2];
            for (j, b) in yuv.iter_mut().enumerate() {
                *b = ((j / 7 + i * 13) % 200) as u8 + 28;
            }
            let picture = YUVBuffer::from_vec(yuv, w, h);
            let au = encoder.encode(&picture).unwrap().to_vec();
            assert!(!au.is_empty(), "OpenH264 encoded frame {i}");
            au
        })
        .collect()
}

fn rects(rects: &[(u16, u16, u16, u16)]) -> Vec<Rect16> {
    rects
        .iter()
        .map(|&(left, top, right, bottom)| Rect16 {
            left,
            top,
            right,
            bottom,
        })
        .collect()
}

/// An AVC420 bitmap stream of `au` with region rects `r`.
pub(crate) fn avc420(r: &[(u16, u16, u16, u16)], au: &[u8]) -> Vec<u8> {
    let quant = vec![22; r.len() * 2];
    Avc420 {
        kind: ViewKind::Main,
        rects: rects(r),
        quant: &quant,
        access_unit: au,
    }
    .build(au)
}

/// An AVC444 bitmap stream at LC 0: the main view, then the auxiliary view.
pub(crate) fn avc444(r: &[(u16, u16, u16, u16)], main: &[u8], aux: &[u8]) -> Vec<u8> {
    avc444_views(0, r, &[(ViewKind::Main, main), (ViewKind::Aux, aux)])
}

/// An AVC444v2 bitmap stream at `lc` with these views, each over the rects `r`.
fn avc444_views(lc: u8, r: &[(u16, u16, u16, u16)], views: &[(ViewKind, &[u8])]) -> Vec<u8> {
    let quant = vec![22; r.len() * 2];
    Payload {
        codec: AvcCodec::Avc444v2,
        lc: Some(lc),
        length_zero: false,
        views: views
            .iter()
            .map(|&(kind, au)| Avc420 {
                kind,
                rects: rects(r),
                quant: &quant,
                access_unit: au,
            })
            .collect(),
    }
    .build(&views.iter().map(|(_, au)| au.to_vec()).collect::<Vec<_>>())
}

fn confirm(avc: bool) -> GfxPdu {
    let flags = if avc {
        CapabilitiesV107Flags::SCALEDMAP_DISABLE
    } else {
        CapabilitiesV107Flags::AVC_DISABLED | CapabilitiesV107Flags::SCALEDMAP_DISABLE
    };
    GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu(RawCapabilitySet::from(
        &CapabilitySet::V10_7 { flags },
    )))
}

fn video_client() -> Client {
    Client {
        t: Translator::with_profile(GfxProfile::Video),
        ..Client::new()
    }
}

/// A Video client opened on a 64 × 48 surface 0 whose host confirmed `avc`.
fn video_opened(avc: bool) -> Client {
    let mut client = video_client();
    client
        .pdus(vec![
            confirm(avc),
            reset(64, 48),
            create(0, 64, 48),
            map(0, 0, 0),
        ])
        .unwrap();
    client.take();
    client
}

fn sets_of(pdu: &GfxPdu) -> Vec<CapabilitySet> {
    let GfxPdu::CapabilitiesAdvertise(advertise) = pdu else {
        panic!("not a CapabilitiesAdvertise: {pdu:?}");
    };
    advertise
        .0
        .iter()
        .map(|raw| raw.parsed().unwrap().unwrap())
        .collect()
}

fn has_avc_disabled(set: &CapabilitySet) -> bool {
    match set {
        CapabilitySet::V10_2 { flags } => flags.contains(CapabilitiesV10Flags::AVC_DISABLED),
        CapabilitySet::V10_3 { flags } => {
            flags.contains(ironrdp_egfx::pdu::CapabilitiesV103Flags::AVC_DISABLED)
        }
        CapabilitySet::V10_4 { flags }
        | CapabilitySet::V10_5 { flags }
        | CapabilitySet::V10_6 { flags } => flags.contains(CapabilitiesV104Flags::AVC_DISABLED),
        CapabilitySet::V10_7 { flags } => flags.contains(CapabilitiesV107Flags::AVC_DISABLED),
        other => panic!("a set that is never advertised: {other:?}"),
    }
}

/// Video's sets are Text's, in the same order, with `AVC_DISABLED` cleared and
/// V10.7's `SCALEDMAP_DISABLE` kept. A Video session's confirm may come with or without
/// `AVC_DISABLED`, and `gfx.avc` follows the latest one; Text's sets and confirm are unchanged.
#[test]
fn video_profile_advertises_avc() {
    let text = gfx::advertised_for(GfxProfile::Text);
    let video = gfx::advertised_for(GfxProfile::Video);
    assert_eq!(text, gfx::advertised());
    assert_eq!(
        video.iter().map(CapabilitySet::version).collect::<Vec<_>>(),
        text.iter().map(CapabilitySet::version).collect::<Vec<_>>()
    );
    assert_eq!(
        video.iter().map(CapabilitySet::version).collect::<Vec<_>>(),
        [
            CapabilityVersion::V10_7,
            CapabilityVersion::V10_6,
            CapabilityVersion::V10_5,
            CapabilityVersion::V10_4,
            CapabilityVersion::V10_3,
            CapabilityVersion::V10_2,
        ]
    );
    assert!(text.iter().all(has_avc_disabled));
    assert!(!video.iter().any(has_avc_disabled));
    assert_eq!(
        video[0],
        CapabilitySet::V10_7 {
            flags: CapabilitiesV107Flags::SCALEDMAP_DISABLE
        }
    );
    // Text's flags, as literals (not through `advertised()`, which is now
    // `advertised_for(Text)`): V10.7 AVC_DISABLED | SCALEDMAP_DISABLE, the rest AVC_DISABLED.
    let words = |sets: &[CapabilitySet]| {
        sets.iter()
            .map(|s| {
                let data = RawCapabilitySet::from(s).data;
                (
                    data.len(),
                    u32::from_le_bytes(data[..4].try_into().unwrap()),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        words(&text),
        [
            (4, 0xA0),
            (4, 0x20),
            (4, 0x20),
            (4, 0x20),
            (4, 0x20),
            (4, 0x20)
        ]
    );
    // Each flags field is AVC_DISABLED alone, or nothing (V10.7: and SCALEDMAP_DISABLE): never
    // SMALL_CACHE or AVC_THIN_CLIENT.
    for (t, v) in text.iter().zip(&video) {
        let raw = |s: &CapabilitySet| RawCapabilitySet::from(s).data;
        let (t, v) = (raw(t), raw(v));
        let word = |d: &[u8]| u32::from_le_bytes(d[..4].try_into().unwrap());
        assert_eq!(
            word(&t) & !word(&v),
            0x20,
            "only AVC_DISABLED (0x20) differs"
        );
        assert_eq!(word(&v) & !0x80, 0, "no flag but SCALEDMAP_DISABLE (0x80)");
    }
    assert_eq!(
        gfx::caps_advertise_for(GfxProfile::Text),
        gfx::caps_advertise()
    );
    assert_eq!(sets_of(&gfx::caps_advertise_for(GfxProfile::Video)), video);

    // The relay's start sends its profile's sets.
    for (profile, want) in [(GfxProfile::Text, &text), (GfxProfile::Video, &video)] {
        let mut relay = gfx::Relay::new(Arc::default()).with_profile(profile);
        let started = relay.start(9).unwrap();
        let bytes = encode_vec(started[0].as_ref()).unwrap();
        assert_eq!(
            &sets_of(&decode::<GfxPdu>(&bytes).unwrap()),
            want,
            "{profile:?}"
        );
    }

    // Video: the host allows AVC, or declines it. gfx.avc follows the latest confirm, a
    // re-advertise sends Video's sets, and the counts name the profile.
    for avc in [true, false] {
        let mut client = video_opened(avc);
        assert_eq!(client.t.counts.profile, "video");
        assert_eq!(client.t.counts.avc, avc);
        let json = client.t.counts.json();
        assert_eq!(
            (json["profile"].as_str(), json["avc"].as_bool()),
            (Some("video"), Some(avc))
        );
        let t0 = std::time::Instant::now();
        let pdu = client.t.readvertise(t0).unwrap();
        assert_eq!(sets_of(&pdu), video);
        client.pdus(vec![confirm(!avc), reset(64, 48)]).unwrap();
        assert_eq!(
            client.t.counts.avc, !avc,
            "gfx.avc follows the latest confirm"
        );
    }

    // Text: unchanged. Its confirm needs AVC_DISABLED, gfx.avc is false, and a re-advertise
    // sends Text's sets.
    let mut client = Client::new();
    assert_eq!(client.t.counts.profile, "text");
    let e = client.pdus(vec![confirm(true)]).unwrap_err();
    assert_eq!(e.code, FailCode::TargetProtocol);
    assert_eq!(e.detail, "a CapabilitiesConfirm without AVC_DISABLED");
    let mut client = Client::new();
    client.pdus(opening()).unwrap();
    assert!(!client.t.counts.avc);
    let pdu = client.t.readvertise(std::time::Instant::now()).unwrap();
    assert_eq!(pdu, gfx::caps_advertise());
    // An unadvertised version is refused under Video too.
    let mut client = video_client();
    let v10 = GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu(RawCapabilitySet::from(
        &CapabilitySet::V10 {
            flags: CapabilitiesV10Flags::empty(),
        },
    )));
    assert_eq!(
        client.pdus(vec![v10]).unwrap_err().code,
        FailCode::TargetProtocol
    );
}

/// The `Codec` messages in `out`.
fn codecs(out: &[Out]) -> Vec<Codec> {
    out.iter()
        .filter_map(|o| match o {
            Out::Display(DisplayMessage::Codec(c)) => Some(c.clone()),
            _ => None,
        })
        .collect()
}

/// The SPS NAL units of a forwarded payload's views.
fn sps_of(codec: AvcCodec, payload: &[u8]) -> Vec<Vec<u8>> {
    let p = Payload::parse(codec, payload).unwrap();
    p.views
        .iter()
        .flat_map(|v| nal::split(v.access_unit).unwrap())
        .filter(|n| n.kind() == nal::kind::SPS)
        .map(|n| n.bytes.to_vec())
        .collect()
}

/// AVC420 and AVC444v2 payloads built from OpenH264's output become codecs 7 and 9
/// with their SPSs rewritten; what breaks rule 6 is `target_protocol`; AVC after a confirm with
/// `AVC_DISABLED` is `target_unsupported`; and the counts.
#[test]
fn avc_payloads_are_checked_rewritten_and_forwarded() {
    let stream = h264_stream(64, 48, 4);
    let whole = [(0, 0, 64, 48)];

    // AVC420: codec 7, the destRect as the rect, the SPS rewritten, nothing else changed.
    let mut client = video_opened(true);
    let payload = avc420(&whole, &stream[0]);
    client
        .pdus(vec![
            start(1),
            wire(0, Codec1Type::Avc420, rect(0, 1, 64, 48), payload.clone()),
            end(1),
        ])
        .unwrap();
    let out = client.take();
    let sent = codecs(&out);
    assert_eq!(sent.len(), 1);
    let c = &sent[0];
    assert_eq!(
        (c.surface, c.codec, c.x, c.y, c.width, c.height),
        (1, CODEC_AVC420, 0, 1, 64, 47)
    );
    let original = sps_of(AvcCodec::Avc420, &payload);
    let forwarded = sps_of(AvcCodec::Avc420, &c.payload);
    assert_eq!(original.len(), 1);
    assert_eq!(forwarded, [salsa_h264::sps::rewrite(&original[0]).unwrap()]);
    let sps = salsa_h264::Sps::parse(&forwarded[0]).unwrap();
    assert_eq!(
        sps.vui.as_ref().unwrap().video_signal,
        Some(salsa_h264::sps::COLOUR)
    );
    // The rest of the access unit is as it came.
    let views = |codec, p: &[u8]| -> Vec<Vec<u8>> {
        let p = Payload::parse(codec, p).unwrap();
        p.views
            .iter()
            .flat_map(|v| nal::split(v.access_unit).unwrap())
            .filter(|n| n.kind() != nal::kind::SPS)
            .map(|n| n.bytes.to_vec())
            .collect()
    };
    assert_eq!(
        views(AvcCodec::Avc420, &c.payload),
        views(AvcCodec::Avc420, &payload)
    );
    // Then P-slices; never dropped as repaints, even the same payload twice.
    for au in [&stream[1], &stream[2], &stream[2]] {
        client
            .pdus(vec![
                start(2),
                wire(
                    0,
                    Codec1Type::Avc420,
                    rect(0, 0, 64, 48),
                    avc420(&[(8, 8, 16, 16)], au),
                ),
                end(2),
            ])
            .unwrap();
    }
    assert_eq!(codecs(&client.take()).len(), 3);
    let counts = &client.t.counts;
    assert_eq!(counts.codec("avc420"), 4);
    assert_eq!(
        (counts.h264.views, counts.h264.idr, counts.h264.sps),
        (4, 1, 1)
    );
    assert_eq!(counts.h264.codec.as_deref(), Some(sps.codec().as_str()));
    let json = counts.json();
    assert_eq!(json["h264"]["views"], 4);
    assert_eq!(json["h264"]["idr"], 1);
    assert_eq!(json["h264"]["sps"], 1);
    assert_eq!(json["h264"]["codec"], sps.codec());
    assert!(json["codec_bytes"]["avc420"].as_u64().unwrap() > 0);

    // AVC444v2 at LC 0: codec 9, both views' SPSs rewritten, two views a payload.
    let aux = h264_stream(64, 48, 2);
    let mut client = video_opened(true);
    let payload = avc444(&whole, &stream[0], &aux[0]);
    client
        .pdus(vec![
            start(1),
            wire(0, Codec1Type::Avc444v2, rect(0, 0, 64, 48), payload.clone()),
            end(1),
        ])
        .unwrap();
    let sent = codecs(&client.take());
    assert_eq!(sent[0].codec, CODEC_AVC444V2);
    let forwarded = sps_of(AvcCodec::Avc444v2, &sent[0].payload);
    let rewritten: Vec<Vec<u8>> = sps_of(AvcCodec::Avc444v2, &payload)
        .iter()
        .map(|s| salsa_h264::sps::rewrite(s).unwrap())
        .collect();
    assert_eq!(forwarded, rewritten);
    assert_eq!(forwarded.len(), 2);
    let p = Payload::parse(AvcCodec::Avc444v2, &sent[0].payload).unwrap();
    let first = u32::from_le_bytes(sent[0].payload[..4].try_into().unwrap()) & 0x3FFF_FFFF;
    assert_eq!(
        first as usize,
        sent[0].payload.len() - 4 - p.views[1].build(p.views[1].access_unit).len()
    );
    let counts = &client.t.counts;
    assert_eq!(counts.codec("avc444v2"), 1);
    assert_eq!(
        (counts.h264.views, counts.h264.idr, counts.h264.sps),
        (2, 2, 2)
    );

    // What breaks rule 6: target_protocol, and nothing of it forwarded.
    let mut sps20 =
        salsa_h264::Sps::parse(&sps_of(AvcCodec::Avc420, &avc420(&whole, &stream[0]))[0]).unwrap();
    sps20.profile_idc = 244;
    sps20.high = Some(salsa_h264::sps::HighFields {
        chroma_format_idc: 1,
        separate_colour_plane_flag: false,
        bit_depth_luma_minus8: 0,
        bit_depth_chroma_minus8: 0,
        qpprime_y_zero_transform_bypass_flag: false,
        scaling_matrix: None,
    });
    let with_sps = |sps: &[u8]| -> Vec<u8> {
        // The IDR access unit with its SPS replaced.
        let nals = nal::split(&stream[0]).unwrap();
        let mut au = Vec::new();
        for n in nals {
            au.extend([0, 0, 0, 1]);
            au.extend(if n.kind() == nal::kind::SPS {
                sps
            } else {
                n.bytes
            });
        }
        au
    };
    let mut small =
        salsa_h264::Sps::parse(&sps_of(AvcCodec::Avc420, &avc420(&whole, &stream[0]))[0]).unwrap();
    small.pic_width_in_mbs_minus1 = 1;
    let mut nal20 = stream[0].clone();
    nal20.extend([0, 0, 1, 0x74, 0x10]);
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        (
            "a region outside the surface",
            avc420(&[(0, 0, 65, 48)], &stream[0]),
            "region rect",
        ),
        ("a NAL unit of type 20", avc420(&whole, &nal20), "type 20"),
        (
            "a wrong-sized SPS",
            avc420(&whole, &with_sps(&small.write())),
            "macroblocks",
        ),
        (
            "a profile-244 SPS",
            avc420(&whole, &with_sps(&sps20.write())),
            "profile 244",
        ),
        ("an empty NAL unit", avc420(&whole, &[0, 0, 1]), "NAL unit"),
    ];
    for (what, payload, why) in cases {
        let mut client = video_opened(true);
        let e = client
            .pdus(vec![
                start(1),
                wire(0, Codec1Type::Avc420, rect(0, 0, 64, 48), payload),
            ])
            .unwrap_err();
        assert_eq!(e.code, FailCode::TargetProtocol, "{what}: {e:?}");
        assert!(e.detail.contains(why), "{what}: {}", e.detail);
        assert!(codecs(&client.take()).is_empty(), "{what}");
        assert_eq!(client.t.counts.h264.views, 0);
    }
    // A destRect outside the surface.
    let mut client = video_opened(true);
    let e = client
        .pdus(vec![
            start(1),
            wire(
                0,
                Codec1Type::Avc420,
                rect(0, 0, 65, 48),
                avc420(&whole, &stream[0]),
            ),
        ])
        .unwrap_err();
    assert_eq!(e.code, FailCode::TargetProtocol);

    // AVC after a confirm with AVC_DISABLED, under Video: target_unsupported. And under Text.
    for mut client in [video_opened(false), {
        let mut c = Client::new();
        c.pdus(opening()).unwrap();
        c.take();
        c
    }] {
        for codec in [Codec1Type::Avc420, Codec1Type::Avc444, Codec1Type::Avc444v2] {
            let e = client
                .pdus(vec![
                    start(1),
                    wire(0, codec, rect(0, 0, 64, 48), avc420(&whole, &stream[0])),
                ])
                .unwrap_err();
            assert_eq!(e.code, FailCode::TargetUnsupported, "{codec:?}");
            client.t.translate(end(1), &mut Vec::new()).ok();
        }
    }
    // A host that declined, then allowed it at a re-advertise's confirm: AVC is forwarded.
    let mut client = video_opened(false);
    client.t.readvertise(std::time::Instant::now()).unwrap();
    client
        .pdus(vec![
            confirm(true),
            reset(64, 48),
            create(0, 64, 48),
            start(1),
            wire(
                0,
                Codec1Type::Avc420,
                rect(0, 0, 64, 48),
                avc420(&whole, &stream[0]),
            ),
            end(1),
        ])
        .unwrap();
    assert_eq!(codecs(&client.take()).len(), 1);
}

/// Each surface's first view is an IDR with its SPS and PPS: after its
/// `CreateSurface`, so after every `Epoch`, and after a replacing `CreateSurface`.
#[test]
fn the_first_h264_frame_of_a_surface_is_an_idr() {
    let stream = h264_stream(64, 48, 3);
    let whole = [(0, 0, 64, 48)];
    let frame = |id: u32, au: &[u8]| {
        vec![
            start(id),
            wire(
                0,
                Codec1Type::Avc420,
                rect(0, 0, 64, 48),
                avc420(&whole, au),
            ),
            end(id),
        ]
    };
    let detail = "the first H.264 frame on surface 0 isn't an IDR with its SPS and PPS";

    // A P-slice first.
    let mut client = video_opened(true);
    let e = client.pdus(frame(1, &stream[1])).unwrap_err();
    assert_eq!(
        (e.code, e.detail.as_str()),
        (FailCode::TargetProtocol, detail)
    );
    // What an ARC reconnect may take the session past (`reconnect`): this break alone, in a
    // session that keeps its login, once before the next IDR.
    assert!(client.t.not_idr());
    let idr = client.t.counts.h264.idr;
    assert!(crate::rdp::reconnect::past_not_idr(true, true, idr, None));
    assert!(!crate::rdp::reconnect::past_not_idr(true, false, idr, None));
    assert!(!crate::rdp::reconnect::past_not_idr(false, true, idr, None));
    assert!(!crate::rdp::reconnect::past_not_idr(
        true,
        true,
        idr,
        Some(idr)
    ));
    assert!(crate::rdp::reconnect::past_not_idr(
        true,
        true,
        idr + 1,
        Some(idr)
    ));
    let mut other = video_opened(true);
    assert!(other.pdus(vec![start(1), start(2)]).is_err());
    assert!(!other.t.not_idr());
    // An IDR without its SPS and PPS first.
    let idr_alone: Vec<u8> = nal::split(&stream[0])
        .unwrap()
        .iter()
        .filter(|n| n.kind() == nal::kind::IDR)
        .flat_map(|n| [&[0u8, 0, 1][..], n.bytes].concat())
        .collect();
    let mut client = video_opened(true);
    let e = client.pdus(frame(1, &idr_alone)).unwrap_err();
    assert_eq!(e.detail, detail);

    // The IDR, then P-slices.
    let mut client = video_opened(true);
    client.pdus(frame(1, &stream[0])).unwrap();
    client.pdus(frame(2, &stream[1])).unwrap();
    client.pdus(frame(3, &stream[2])).unwrap();
    assert_eq!(codecs(&client.take()).len(), 3);

    // After an Epoch (a re-advertise, its confirm and the reset) and the new CreateSurface,
    // the next view must be an IDR again.
    let t0 = std::time::Instant::now();
    client.t.readvertise(t0).unwrap();
    client
        .pdus(vec![confirm(true), reset(64, 48), create(0, 64, 48)])
        .unwrap();
    assert!(client.take().iter().any(|o| matches!(
        o,
        Out::Display(DisplayMessage::Epoch {
            reason: EpochReason::Reset,
            ..
        })
    )));
    let e = client.pdus(frame(4, &stream[1])).unwrap_err();
    assert_eq!(
        (e.code, e.detail.as_str()),
        (FailCode::TargetProtocol, detail)
    );
    let mut client = video_opened(true);
    client.pdus(frame(1, &stream[0])).unwrap();
    client.t.readvertise(t0).unwrap();
    client
        .pdus(vec![confirm(true), reset(64, 48), create(0, 64, 48)])
        .unwrap();
    client.pdus(frame(2, &stream[0])).unwrap();
    client.pdus(frame(3, &stream[1])).unwrap();

    // A replaced surface: the same.
    let mut client = video_opened(true);
    client.pdus(frame(1, &stream[0])).unwrap();
    client.pdus(vec![create(0, 64, 48)]).unwrap();
    let e = client.pdus(frame(2, &stream[1])).unwrap_err();
    assert_eq!(e.detail, detail);
    let mut client = video_opened(true);
    client.pdus(frame(1, &stream[0])).unwrap();
    client.pdus(vec![create(0, 64, 48)]).unwrap();
    client.pdus(frame(2, &stream[0])).unwrap();
    client.pdus(frame(3, &stream[1])).unwrap();
    // A second surface has its own stream.
    client.pdus(vec![create(1, 64, 48)]).unwrap();
    let e = client
        .pdus(vec![
            start(9),
            wire(
                1,
                Codec1Type::Avc420,
                rect(0, 0, 64, 48),
                avc420(&whole, &stream[1]),
            ),
        ])
        .unwrap_err();
    assert_eq!(
        e.detail,
        "the first H.264 frame on surface 1 isn't an IDR with its SPS and PPS"
    );
}

/// An AVC444v2 payload at `lc` (1: the main view alone, 2: the auxiliary view alone) of `au`.
fn avc444_one(lc: u8, r: &[(u16, u16, u16, u16)], au: &[u8]) -> Vec<u8> {
    let kind = if lc == 1 {
        ViewKind::Main
    } else {
        ViewKind::Aux
    };
    avc444_views(lc, r, &[(kind, au)])
}

/// Each payload as a frame of its own (1, 2, …) on surface 0's whole 64 × 48.
fn draw_frames(client: &mut Client, payloads: Vec<(Codec1Type, Vec<u8>)>) {
    for (i, (codec, payload)) in payloads.into_iter().enumerate() {
        let f = i as u32 + 1;
        client
            .pdus(vec![
                start(f),
                wire(0, codec, rect(0, 0, 64, 48), payload),
                end(f),
            ])
            .unwrap_or_else(|e| panic!("payload {i}: {e:?}"));
    }
}

/// Each AVC444 and AVC444v2 payload forwarded is counted by its LC; AVC420
/// counts none, and a refused payload isn't counted.
#[test]
fn avc444_payloads_are_counted_by_their_lc() {
    let stream = h264_stream(64, 48, 6);
    let whole = [(0, 0, 64, 48)];
    let mut client = video_opened(true);
    assert_eq!(client.t.counts.h264.lc, [0; 3]);
    let json = client.t.counts.json();
    assert_eq!(
        json["h264"]["lc"],
        serde_json::json!({"both": 0, "main": 0, "aux": 0})
    );
    let payloads = vec![
        (Codec1Type::Avc444v2, avc444(&whole, &stream[0], &stream[0])),
        (Codec1Type::Avc444, avc444(&whole, &stream[1], &stream[1])),
        (Codec1Type::Avc444v2, avc444_one(1, &whole, &stream[2])),
        (Codec1Type::Avc444v2, avc444_one(1, &whole, &stream[3])),
        (Codec1Type::Avc444, avc444_one(2, &whole, &stream[4])),
        (Codec1Type::Avc420, avc420(&whole, &stream[5])),
    ];
    draw_frames(&mut client, payloads);
    assert_eq!(client.t.counts.h264.lc, [2, 2, 1]);
    assert_eq!(
        client.t.counts.json()["h264"]["lc"],
        serde_json::json!({"both": 2, "main": 2, "aux": 1})
    );
    // A payload that fails its checks counts nothing.
    let before = client.t.counts.h264.lc;
    let broken = avc444_one(1, &[(0, 0, 65, 48)], &stream[1]);
    let _ = client
        .pdus(vec![
            start(9),
            wire(0, Codec1Type::Avc444v2, rect(0, 0, 64, 48), broken),
        ])
        .unwrap_err();
    assert_eq!(client.t.counts.h264.lc, before);
}

/// `au` with its SPS's `pic_order_cnt` replaced by `poc`.
fn with_poc(au: &[u8], poc: salsa_h264::sps::PicOrderCnt) -> Vec<u8> {
    let nals = nal::split(au).unwrap();
    let sps = nals.iter().find(|n| n.kind() == nal::kind::SPS).unwrap();
    let mut parsed = salsa_h264::Sps::parse(sps.bytes).unwrap();
    parsed.pic_order_cnt = poc;
    let mut out = au[..sps.start].to_vec();
    out.extend(parsed.write());
    out.extend(&au[sps.end()..]);
    out
}

/// Each SPS forwarded is counted by its `pic_order_cnt_type`, in every view;
/// the counts sum to `sps`.
#[test]
fn sps_poc_types_are_counted() {
    use salsa_h264::sps::PicOrderCnt;
    let stream = h264_stream(64, 48, 2);
    let whole = [(0, 0, 64, 48)];
    let type0 = || PicOrderCnt::Type0 {
        log2_max_pic_order_cnt_lsb_minus4: 2,
    };
    let type1 = PicOrderCnt::Type1 {
        delta_pic_order_always_zero_flag: false,
        offset_for_non_ref_pic: -2,
        offset_for_top_to_bottom_field: 0,
        offset_for_ref_frame: vec![2],
    };
    let au0 = with_poc(&stream[0], type0());
    let au1 = with_poc(&stream[0], type1);
    let au2 = with_poc(&stream[0], PicOrderCnt::Type2);
    let mut client = video_opened(true);
    let json = client.t.counts.json();
    assert_eq!(
        json["h264"]["poc_types"],
        serde_json::json!({"0": 0, "1": 0, "2": 0})
    );
    let payloads = vec![
        (Codec1Type::Avc420, avc420(&whole, &au0)),
        (Codec1Type::Avc420, avc420(&whole, &au2)),
        // Both views of an AVC444 payload: two SPSs.
        (Codec1Type::Avc444v2, avc444(&whole, &au1, &au0)),
        // A P-slice: no SPS.
        (Codec1Type::Avc420, avc420(&whole, &stream[1])),
    ];
    draw_frames(&mut client, payloads);
    let h264 = &client.t.counts.h264;
    assert_eq!(h264.poc_types, [2, 1, 1]);
    assert_eq!(h264.poc_types.iter().sum::<u64>(), h264.sps);
    assert_eq!(
        client.t.counts.json()["h264"]["poc_types"],
        serde_json::json!({"0": 2, "1": 1, "2": 1})
    );
}

/// `readvertise_as` advertises the other profile's sets, and checks the
/// confirm that answers, and what follows, as that profile's: a Text session asked as Video takes
/// a confirm that allows AVC, then H.264; a Video session asked as Text refuses one without
/// `AVC_DISABLED`. `readvertise` is `readvertise_as` with the session's own profile.
#[test]
fn readvertise_as_another_profile_checks_its_confirm_by_that_profile() {
    let t0 = std::time::Instant::now();
    let stream = h264_stream(64, 48, 1);
    let whole = [(0, 0, 64, 48)];
    let video_sets = sets_of(&gfx::caps_advertise_for(GfxProfile::Video));
    let text_sets = sets_of(&gfx::caps_advertise_for(GfxProfile::Text));
    assert_ne!(video_sets, text_sets);

    // Text, asked as Video.
    let mut client = Client::new();
    client
        .pdus(vec![
            confirm(false),
            reset(64, 48),
            create(0, 64, 48),
            map(0, 0, 0),
        ])
        .unwrap();
    client.take();
    let pdu = client.t.readvertise_as(GfxProfile::Video, t0).unwrap();
    assert_eq!(sets_of(&pdu), video_sets);
    assert_eq!(client.t.counts.readvertises, 1);
    client
        .pdus(vec![
            confirm(true),
            reset(64, 48),
            create(0, 64, 48),
            map(0, 0, 0),
        ])
        .unwrap();
    assert!(client.t.counts.avc, "the confirm allows AVC");
    assert_eq!(client.t.counts.resets, 1);
    assert_eq!(client.t.counts.profile, "video");
    client
        .pdus(vec![
            start(1),
            wire(
                0,
                Codec1Type::Avc420,
                rect(0, 0, 64, 48),
                avc420(&whole, &stream[0]),
            ),
            end(1),
        ])
        .unwrap();
    assert_eq!(client.t.counts.h264.views, 1, "H.264 forwarded as Video's");

    // Video, asked as Text: a confirm without AVC_DISABLED is a protocol error.
    let mut client = video_opened(true);
    let pdu = client.t.readvertise_as(GfxProfile::Text, t0).unwrap();
    assert_eq!(sets_of(&pdu), text_sets);
    let e = client.pdus(vec![confirm(true)]).unwrap_err();
    assert_eq!(e.code, FailCode::TargetProtocol);
    assert_eq!(e.detail, "a CapabilitiesConfirm without AVC_DISABLED");
    // And with it, AVC is off.
    let mut client = video_opened(true);
    client.t.readvertise_as(GfxProfile::Text, t0).unwrap();
    client.pdus(vec![confirm(false), reset(64, 48)]).unwrap();
    assert!(!client.t.counts.avc);

    // readvertise is readvertise_as with the session's profile; none while one waits.
    let mut client = video_opened(true);
    assert_eq!(sets_of(&client.t.readvertise(t0).unwrap()), video_sets);
    assert!(client.t.readvertise_as(GfxProfile::Text, t0).is_none());
}
