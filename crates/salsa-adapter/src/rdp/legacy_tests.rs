use ironrdp_core::WriteCursor;
use ironrdp_pdu::bitmap::{BitmapData, BitmapUpdateData, Compression};
use ironrdp_pdu::fast_path::{
    EncryptionFlags, FastPathHeader, FastPathUpdatePdu, Fragmentation, UpdateCode,
};
use ironrdp_pdu::geometry::InclusiveRectangle;
use salsa_proto::display::{BitmapHeader, CODEC_BITMAP, Codec, DisplayMessage, EpochReason};

use super::*;

fn encode(e: &impl ironrdp_core::Encode) -> Vec<u8> {
    let mut out = vec![0; e.size()];
    e.encode(&mut WriteCursor::new(&mut out)).expect("encodes");
    out
}

/// One fast-path update, as the server sends it.
fn update(code: UpdateCode, fragmentation: Fragmentation, data: &[u8]) -> Vec<u8> {
    encode(&FastPathUpdatePdu {
        fragmentation,
        update_code: code,
        compression_flags: None,
        compression_type: None,
        data,
    })
}

/// A fast-path PDU of `updates`.
fn pdu(updates: &[Vec<u8>]) -> Vec<u8> {
    let body = updates.concat();
    let mut out = encode(&FastPathHeader::new(EncryptionFlags::empty(), body.len()));
    out.extend(body);
    out
}

/// One bitmap of a Bitmap Update: its destination (left, top, right, bottom, inclusive), its
/// size and depth, compressed or not, and its data.
type Rect<'a> = ([u16; 4], u16, u16, u16, bool, &'a [u8]);

/// A Bitmap Update's data.
fn bitmaps(rects: &[Rect<'_>]) -> Vec<u8> {
    encode(&BitmapUpdateData {
        rectangles: rects
            .iter()
            .map(
                |&([left, top, right, bottom], width, height, bpp, compressed, data)| BitmapData {
                    rectangle: InclusiveRectangle {
                        left,
                        top,
                        right,
                        bottom,
                    },
                    width,
                    height,
                    bits_per_pixel: bpp,
                    compression_flags: if compressed {
                        Compression::BITMAP_COMPRESSION | Compression::NO_BITMAP_COMPRESSION_HDR
                    } else {
                        Compression::empty()
                    },
                    compressed_data_header: None,
                    bitmap_data: data,
                },
            )
            .collect(),
    })
}

/// A pointer position update's data.
fn position() -> Vec<u8> {
    update(
        UpdateCode::PositionPointer,
        Fragmentation::Single,
        &[10, 0, 20, 0],
    )
}

#[test]
fn legacy_split_leaves_ironrdp_what_doesnt_draw() {
    let mut s = Splitter::default();
    // A PDU with no drawing goes on as it came.
    let pointer = pdu(&[position()]);
    let split = s.split(&pointer).unwrap();
    assert!(!split.drawing && split.drawn.is_empty() && split.rest.is_none());
    // A bitmap and a pointer: the bitmap comes out, and the pointer goes on in a PDU of its own.
    let data = [7u8; 4 * 2 * 4];
    let draw = update(
        UpdateCode::Bitmap,
        Fragmentation::Single,
        &bitmaps(&[([0, 0, 3, 1], 4, 2, 32, false, &data)]),
    );
    let split = s.split(&pdu(&[draw.clone(), position()])).unwrap();
    assert!(split.drawing);
    assert_eq!(split.rest, Some(pointer));
    assert_eq!(
        split.drawn,
        [Drawn::Bitmap(Bitmap {
            dest: [0, 0, 3, 1],
            width: 4,
            height: 2,
            bpp: 32,
            compressed: false,
            data: data.to_vec(),
        })]
    );
    // A bitmap alone leaves nothing for IronRDP.
    let split = s.split(&pdu(&[draw])).unwrap();
    assert_eq!(split.rest, Some(Vec::new()));
    assert_eq!(split.drawn.len(), 1);
}

#[test]
fn legacy_split_reassembles_fragments() {
    let mut s = Splitter::default();
    let data = [9u8; 64 * 2 * 3];
    let whole = bitmaps(&[([0, 0, 63, 1], 64, 2, 24, false, &data)]);
    let (a, rest) = whole.split_at(100);
    let (b, c) = rest.split_at(200);
    let first = s
        .split(&pdu(&[update(UpdateCode::Bitmap, Fragmentation::First, a)]))
        .unwrap();
    assert!(first.drawing && first.drawn.is_empty());
    let next = s
        .split(&pdu(&[
            update(UpdateCode::Bitmap, Fragmentation::Next, b),
            position(),
        ]))
        .unwrap();
    assert!(next.drawn.is_empty());
    assert_eq!(next.rest, Some(pdu(&[position()])));
    let last = s
        .split(&pdu(&[update(UpdateCode::Bitmap, Fragmentation::Last, c)]))
        .unwrap();
    let [Drawn::Bitmap(b)] = &last.drawn[..] else {
        panic!("{:?}", last.drawn)
    };
    assert_eq!(b.data, data);
    // A fragment with no first, and a new update inside another's fragments, break the protocol.
    let lone = s.split(&pdu(&[update(UpdateCode::Bitmap, Fragmentation::Last, c)]));
    assert_eq!(lone.unwrap_err().code, FailCode::TargetProtocol);
    s.split(&pdu(&[update(UpdateCode::Bitmap, Fragmentation::First, a)]))
        .unwrap();
    let inside = s.split(&pdu(&[update(
        UpdateCode::Bitmap,
        Fragmentation::Single,
        &whole,
    )]));
    assert_eq!(inside.unwrap_err().code, FailCode::TargetProtocol);
}

#[test]
fn legacy_split_refuses_what_wasnt_advertised() {
    let mut s = Splitter::default();
    let orders = s.split(&pdu(&[update(
        UpdateCode::Orders,
        Fragmentation::Single,
        &[1, 0, 0],
    )]));
    let orders = orders.unwrap_err();
    assert_eq!(orders.code, FailCode::TargetUnsupported);
    // It ends the session saying what the host draws with, which the opener is told: not NLA.
    let super::super::Ended::Failed((code, message)) = super::super::failed(orders) else {
        panic!("a broken stream fails");
    };
    assert_eq!(code, FailCode::TargetUnsupported);
    assert_eq!(
        salsa_ipc::unsupported_why(&message),
        Some("drawing"),
        "{message}"
    );
    assert!(message.ends_with("drawing orders, which Salsa doesn't advertise"));
    let compressed = encode(&FastPathUpdatePdu {
        fragmentation: Fragmentation::Single,
        update_code: UpdateCode::Bitmap,
        compression_flags: Some(ironrdp_pdu::rdp::headers::CompressionFlags::COMPRESSED),
        compression_type: Some(ironrdp_pdu::rdp::client_info::CompressionType::K8),
        data: &[0; 4],
    });
    let compressed = Splitter::default().split(&pdu(&[compressed]));
    assert_eq!(compressed.unwrap_err().code, FailCode::TargetProtocol);
}

fn bitmap(
    dest: [u16; 4],
    width: u16,
    height: u16,
    bpp: u16,
    compressed: bool,
    data: Vec<u8>,
) -> Drawn {
    Drawn::Bitmap(Bitmap {
        dest,
        width,
        height,
        bpp,
        compressed,
        data,
    })
}

#[test]
fn legacy_stream_is_a_layout_epoch_with_one_surface() {
    let (mut l, start) = Legacy::start(64, 48).unwrap();
    assert_eq!(
        start,
        [
            DisplayMessage::Epoch {
                epoch: 1,
                reason: EpochReason::Start
            },
            DisplayMessage::Layout {
                width: 64,
                height: 48
            },
            DisplayMessage::CreateSurface {
                surface: SURFACE,
                width: 64,
                height: 48
            },
            DisplayMessage::MapSurfaceToOutput {
                surface: SURFACE,
                x: 0,
                y: 0
            },
        ]
    );
    // One frame for a PDU's bitmaps; the destination's top-left is the rect's.
    let data = vec![1u8; 4 * 2 * 4];
    let out = l
        .draw(vec![bitmap([8, 4, 10, 5], 4, 2, 32, false, data.clone())])
        .unwrap();
    let header = BitmapHeader {
        width: 4,
        height: 2,
        bpp: 32,
        compressed: false,
    };
    assert_eq!(
        out,
        [
            DisplayMessage::FrameBegin { frame: 1 },
            DisplayMessage::Codec(Codec {
                surface: SURFACE,
                codec: CODEC_BITMAP,
                x: 8,
                y: 4,
                width: 3,
                height: 2,
                payload: header.payload(&data),
            }),
            DisplayMessage::FrameEnd { frame: 1 },
        ]
    );
    // Clipped to the desktop, and dropped wholly outside it: no frame for nothing.
    let out = l
        .draw(vec![bitmap([62, 47, 65, 47], 4, 1, 32, false, vec![0; 16])])
        .unwrap();
    let DisplayMessage::Codec(c) = &out[1] else {
        panic!("{out:?}")
    };
    assert_eq!((c.x, c.y, c.width, c.height), (62, 47, 2, 1));
    assert!(
        l.draw(vec![bitmap([64, 0, 67, 0], 4, 1, 32, false, vec![0; 16])])
            .unwrap()
            .is_empty()
    );
    assert_eq!((l.counts.clipped, l.counts.outside, l.frame()), (1, 1, 2));
    // A resize makes the surface again; the same size changes nothing.
    assert!(l.resize(64, 48).unwrap().is_empty());
    assert_eq!(
        l.resize(80, 60).unwrap(),
        [
            DisplayMessage::DeleteSurface { surface: SURFACE },
            DisplayMessage::Layout {
                width: 80,
                height: 60
            },
            DisplayMessage::CreateSurface {
                surface: SURFACE,
                width: 80,
                height: 60
            },
            DisplayMessage::MapSurfaceToOutput {
                surface: SURFACE,
                x: 0,
                y: 0
            },
        ]
    );
    assert_eq!(l.desktop(), (80, 60));
}

#[test]
fn legacy_bitmaps_are_checked_before_they_go() {
    let (mut l, _) = Legacy::start(64, 48).unwrap();
    let code = |l: &mut Legacy, b| l.draw(vec![b]).unwrap_err().code;
    // A bitmap smaller than its destination, or an empty destination.
    assert_eq!(
        code(&mut l, bitmap([0, 0, 7, 0], 4, 1, 32, false, vec![0; 16])),
        FailCode::TargetProtocol
    );
    assert_eq!(
        code(&mut l, bitmap([4, 0, 3, 0], 4, 1, 32, false, vec![0; 16])),
        FailCode::TargetProtocol
    );
    // 8 bpp, which Salsa never asks for.
    assert_eq!(
        code(&mut l, bitmap([0, 0, 3, 0], 4, 1, 8, false, vec![0; 4])),
        FailCode::TargetUnsupported
    );
    // Uncompressed data of the wrong length, and an RDP 6.0 stream that doesn't fill its bitmap.
    assert_eq!(
        code(&mut l, bitmap([0, 0, 3, 0], 4, 1, 24, false, vec![0; 11])),
        FailCode::TargetProtocol
    );
    assert_eq!(
        code(&mut l, bitmap([0, 0, 3, 0], 4, 1, 32, true, vec![0x20, 1])),
        FailCode::TargetProtocol
    );
    // Interleaved RLE goes as it came: only salsa frame's decoder checks it.
    assert_eq!(
        l.draw(vec![bitmap([0, 0, 3, 0], 4, 1, 16, true, vec![0x64, 1, 2])])
            .unwrap()
            .len(),
        3
    );
    assert_eq!(l.counts.interleaved, 1);
    assert!(Legacy::start(8192, 8192).is_err());
}

#[test]
fn legacy_repaints_of_a_rect_are_dropped_until_something_overlaps_it() {
    let (mut l, _) = Legacy::start(64, 48).unwrap();
    let tile = |x, v: u8| bitmap([x, 0, x + 3, 0], 4, 1, 32, false, vec![v; 16]);
    assert_eq!(l.draw(vec![tile(0, 1), tile(4, 1)]).unwrap().len(), 4);
    // The same tiles again: nothing to draw, and no frame.
    assert!(l.draw(vec![tile(0, 1), tile(4, 1)]).unwrap().is_empty());
    assert_eq!(l.counts.repeats, 2);
    // A tile that changed goes; then a bitmap over both makes them forget.
    assert_eq!(l.draw(vec![tile(0, 2), tile(4, 1)]).unwrap().len(), 3);
    assert_eq!(
        l.draw(vec![bitmap([2, 0, 5, 0], 4, 1, 32, false, vec![9; 16])])
            .unwrap()
            .len(),
        3
    );
    assert_eq!(l.draw(vec![tile(0, 2), tile(4, 1)]).unwrap().len(), 4);
    // A resize forgets every rect.
    l.resize(80, 60).unwrap();
    assert_eq!(l.draw(vec![tile(0, 2)]).unwrap().len(), 3);
}

/// A slow-path Update PDU on `channel`, its data `data` (an updateType and its body), as xrdp
/// 0.9 sends its bitmaps; or a compressed one. By hand: IronRDP encodes no Update PDU.
fn slow(channel: u16, data: Vec<u8>, compressed: bool) -> Vec<u8> {
    use ironrdp_pdu::mcs::{McsMessage, SendDataIndication};
    use ironrdp_pdu::x224::X224;
    let total = 6 + 4 + 12 + data.len();
    let mut share = Vec::with_capacity(total);
    share.extend((total as u16).to_le_bytes());
    // PDUTYPE_DATAPDU, version 1; the server's channel; the share.
    share.extend(0x17u16.to_le_bytes());
    share.extend(1002u16.to_le_bytes());
    share.extend(0x1_03eau32.to_le_bytes());
    // pad, STREAM_MED, uncompressedLength, PDUTYPE2_UPDATE, compressedType, compressedLength.
    share.extend([0, 2]);
    share.extend(((4 + data.len()) as u16).to_le_bytes());
    share.push(2);
    share.push(if compressed { 0x20 } else { 0 });
    share.extend(0u16.to_le_bytes());
    share.extend(data);
    encode(&X224(McsMessage::SendDataIndication(SendDataIndication {
        initiator_id: 1002,
        channel_id: channel,
        user_data: share.into(),
    })))
}

/// xrdp hosts: the slow path's Bitmap Updates on the io channel come out whole, as the fast
/// path's do; its orders end the session, and the rest (a palette, a PDU of another channel)
/// goes on to IronRDP.
#[test]
fn legacy_slow_path_bitmaps_come_out_of_the_io_channel() {
    let data = [9u8; 4 * 2 * 4];
    let update = bitmaps(&[([2, 3, 5, 4], 4, 2, 32, false, &data)]);
    let got = slow_path(&slow(1003, update.clone(), false), 1003).unwrap();
    assert_eq!(
        got,
        Some(vec![Drawn::Bitmap(Bitmap {
            dest: [2, 3, 5, 4],
            width: 4,
            height: 2,
            bpp: 32,
            compressed: false,
            data: data.to_vec(),
        })])
    );
    // Another channel's, and a palette (updateType 2), aren't drawing.
    assert_eq!(
        slow_path(&slow(1004, update.clone(), false), 1003).unwrap(),
        None
    );
    assert_eq!(
        slow_path(&slow(1003, vec![2, 0, 0, 0], false), 1003).unwrap(),
        None
    );
    // Orders (updateType 0) weren't advertised.
    let orders = slow_path(&slow(1003, vec![0, 0, 0, 0], false), 1003).unwrap_err();
    assert_eq!(orders.code, FailCode::TargetUnsupported);
    // A compressed one is never taken for bitmaps (IronRDP refuses it, or it ends here).
    assert!(!matches!(
        slow_path(&slow(1003, update, true), 1003),
        Ok(Some(_))
    ));
    // A fast-path PDU isn't one.
    assert_eq!(slow_path(&pdu(&[position()]), 1003).unwrap(), None);
}

/// A RemoteFX message of one frame: a region of `rects` (x, y, width, height) and one tile at
/// tile index (1, 0), whose data `salsa frame` would decode but the adapter only parses.
pub(crate) fn remotefx(rects: &[(u16, u16, u16, u16)]) -> Vec<u8> {
    use ironrdp_pdu::codecs::rfx::{
        Block, CodecChannel, EntropyAlgorithm, FrameBeginPdu, FrameEndPdu, Quant, RegionPdu,
        RfxRectangle, Tile, TileSetPdu,
    };
    let quant = Quant {
        ll3: 6,
        lh3: 6,
        hl3: 6,
        hh3: 6,
        lh2: 7,
        hl2: 7,
        hh2: 8,
        lh1: 8,
        hl1: 8,
        hh1: 9,
    };
    let data = [0u8; 8];
    let blocks = [
        Block::CodecChannel(CodecChannel::FrameBegin(FrameBeginPdu {
            index: 0,
            number_of_regions: 1,
        })),
        Block::CodecChannel(CodecChannel::Region(RegionPdu {
            rectangles: rects
                .iter()
                .map(|&(x, y, width, height)| RfxRectangle {
                    x,
                    y,
                    width,
                    height,
                })
                .collect(),
        })),
        Block::CodecChannel(CodecChannel::TileSet(TileSetPdu {
            entropy_algorithm: EntropyAlgorithm::Rlgr3,
            quants: vec![quant],
            tiles: vec![Tile {
                y_quant_index: 0,
                cb_quant_index: 0,
                cr_quant_index: 0,
                x: 1,
                y: 0,
                y_data: &data,
                cb_data: &data,
                cr_data: &data,
            }],
        })),
        Block::CodecChannel(CodecChannel::FrameEnd(FrameEndPdu)),
    ];
    blocks.iter().flat_map(encode).collect()
}

/// One Stream Surface Bits: its destination, codec id, width, height and data.
type Bits<'a> = ([u16; 4], u8, u16, u16, &'a [u8]);

/// A Surface Commands update of `bits`, bracketed by frame markers of `frame` when it is some.
fn surface_update(bits: &[Bits<'_>], frame: Option<u32>) -> Vec<u8> {
    use ironrdp_pdu::geometry::ExclusiveRectangle;
    use ironrdp_pdu::surface_commands::{
        ExtendedBitmapDataPdu, FrameAction, FrameMarkerPdu, SurfaceBitsPdu, SurfaceCommand,
    };
    let marker = |frame_action| {
        frame.map(|id| {
            SurfaceCommand::FrameMarker(FrameMarkerPdu {
                frame_action,
                frame_id: Some(id),
            })
        })
    };
    let mut commands: Vec<SurfaceCommand<'_>> = marker(FrameAction::Begin).into_iter().collect();
    for &([left, top, right, bottom], codec_id, width, height, data) in bits {
        commands.push(SurfaceCommand::StreamSurfaceBits(SurfaceBitsPdu {
            destination: ExclusiveRectangle {
                left,
                top,
                right,
                bottom,
            },
            extended_bitmap_data: ExtendedBitmapDataPdu {
                bpp: 32,
                codec_id,
                width,
                height,
                header: None,
                data,
            },
        }));
    }
    commands.extend(marker(FrameAction::End));
    let body: Vec<u8> = commands.iter().flat_map(encode).collect();
    pdu(&[update(
        UpdateCode::SurfaceCommands,
        Fragmentation::Single,
        &body,
    )])
}

/// An NSCodec stream of raw planes for `pixels` pixels, no alpha plane.
fn nscodec(pixels: usize) -> Vec<u8> {
    let mut s = Vec::new();
    for n in [pixels, pixels, pixels, 0] {
        s.extend((n as u32).to_le_bytes());
    }
    s.extend([3, 0, 0, 0]);
    s.extend(vec![0x40; pixels * 3]);
    s
}

/// RemoteFX and NSCodec: a host's surface bits come out of the fast path with its frame markers'
/// ends, and nothing goes on to IronRDP.
#[test]
fn legacy_split_takes_surface_bits_and_frame_ends() {
    let rfx = remotefx(&[(0, 0, 64, 64)]);
    let split = Splitter::default()
        .split(&surface_update(
            &[([0, 0, 128, 64], 3, 128, 64, &rfx)],
            Some(7),
        ))
        .unwrap();
    assert!(split.drawing);
    assert_eq!(split.rest, Some(Vec::new()));
    assert_eq!(
        split.drawn,
        [
            Drawn::Surface(SurfaceBits {
                dest: [0, 0, 128, 64],
                codec: 3,
                width: 128,
                height: 64,
                data: rfx,
            }),
            Drawn::FrameEnd(7),
        ]
    );
}

/// Surface bits are relayed as SWP's `remotefx` and `nscodec` codecs, clipped to the desktop, each
/// checked as `salsa frame` will; another codec ends the session as one Salsa doesn't draw.
#[test]
fn legacy_surface_bits_are_remotefx_and_nscodec_codecs() {
    let (mut l, _) = Legacy::start(100, 48).unwrap();
    let surface = |dest, codec, width, height, data: Vec<u8>| {
        Drawn::Surface(SurfaceBits {
            dest,
            codec,
            width,
            height,
            data,
        })
    };
    let rfx = remotefx(&[(64, 0, 64, 48)]);
    let out = l
        .draw(vec![surface([0, 0, 128, 48], 3, 128, 48, rfx.clone())])
        .unwrap();
    assert_eq!(
        out[1],
        DisplayMessage::Codec(Codec {
            surface: SURFACE,
            codec: salsa_proto::display::CODEC_REMOTEFX,
            x: 0,
            y: 0,
            width: 100,
            height: 48,
            payload: rfx,
        })
    );
    let nsc = nscodec(6);
    let out = l
        .draw(vec![surface([10, 20, 13, 22], 1, 3, 2, nsc.clone())])
        .unwrap();
    let header = salsa_proto::display::NscodecHeader {
        width: 3,
        height: 2,
    };
    assert_eq!(
        out[1],
        DisplayMessage::Codec(Codec {
            surface: SURFACE,
            codec: salsa_proto::display::CODEC_NSCODEC,
            x: 10,
            y: 20,
            width: 3,
            height: 2,
            payload: header.payload(&nsc),
        })
    );
    assert_eq!(
        (l.counts.remotefx, l.counts.nscodec, l.counts.clipped),
        (1, 1, 1)
    );
    let code = |l: &mut Legacy, d| l.draw(vec![d]).unwrap_err().code;
    // A RemoteFX message that doesn't parse, an NSCodec stream whose planes overrun it, a bitmap
    // smaller than its destination, an empty destination.
    assert_eq!(
        code(&mut l, surface([0, 0, 64, 64], 3, 64, 64, vec![1, 2, 3])),
        FailCode::TargetProtocol
    );
    let mut long = nscodec(6);
    long[0] = 7;
    assert_eq!(
        code(&mut l, surface([0, 0, 3, 2], 1, 3, 2, long)),
        FailCode::TargetProtocol
    );
    assert_eq!(
        code(&mut l, surface([0, 0, 4, 2], 1, 3, 2, nscodec(6))),
        FailCode::TargetProtocol
    );
    assert_eq!(
        code(&mut l, surface([3, 0, 3, 2], 1, 3, 2, nscodec(6))),
        FailCode::TargetProtocol
    );
    // A codec id Salsa didn't advertise.
    let other = l
        .draw(vec![surface([0, 0, 3, 2], 9, 3, 2, nscodec(6))])
        .unwrap_err();
    assert_eq!(other.code, FailCode::TargetUnsupported);
    assert!(other.detail.contains("codec 9"), "{}", other.detail);
}

/// A host's frame markers are acknowledged once `salsa frame` and the recorder have the SWP frame
/// they close; a marker with nothing new to draw waits for the frames before it.
#[test]
fn legacy_frame_ends_are_acknowledged_when_their_frame_is_done() {
    let (mut l, _) = Legacy::start(64, 48).unwrap();
    let rfx = Drawn::Surface(SurfaceBits {
        dest: [0, 0, 64, 48],
        codec: 3,
        width: 64,
        height: 48,
        data: remotefx(&[]),
    });
    l.draw(vec![rfx.clone(), Drawn::FrameEnd(40)]).unwrap();
    l.draw(vec![rfx, Drawn::FrameEnd(41)]).unwrap();
    l.draw(vec![Drawn::FrameEnd(42)]).unwrap();
    assert_eq!(l.frame(), 2);
    assert!(l.take_acks(0, true).is_empty());
    assert_eq!(l.take_acks(1, true), [40]);
    // The recorder held: nothing yet.
    assert!(l.take_acks(2, false).is_empty());
    assert_eq!(l.take_acks(2, true), [41, 42]);
    assert_eq!(l.counts.acks, 3);
    assert!(l.take_acks(9, true).is_empty());
}
