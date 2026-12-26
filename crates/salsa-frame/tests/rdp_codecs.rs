//! The display model's part of RDP's codecs: ClearCodec on Windows' own payloads, Alpha,
//! fills and copies in layout epochs, the cache, and Progressive on a payload recorded from
//! FreeRDP's shadow server.

use ironrdp_graphics::clearcodec::ClearCodecEncoder;
use salsa_frame::model::{MAX_CACHE_BYTES, Model, RuleError};
use salsa_ipc::picture::Rect;
use salsa_proto::display::{
    CODEC_ALPHA, CODEC_CLEARCODEC, CODEC_PROGRESSIVE, Codec, DisplayMessage, EpochReason,
};
use sha2::{Digest, Sha256};

/// The SHA-256 of the Windows fixture's picture, as RGB: composed
/// from pixels on which IronRDP's and FreeRDP's decoders agreed.
const WINDOWS_PICTURE: &str = "03ab3e3927b9610e2b3586f4795479af616d1305fc6fdf3741d1704d5dbc3090";

fn testdata(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/../../testdata/rdp/gfx/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// One of IronRDP's `WireToSurface1` captures from Windows: its rect (x, y, width, height) and
/// its ClearCodec payload, which is the PDU from byte 25 on.
fn windows_payload(name: &str) -> ([u16; 4], Vec<u8>) {
    let pdu = testdata(&format!("haven/{name}.bin"));
    let le16 = |i: usize| u16::from_le_bytes([pdu[i], pdu[i + 1]]);
    assert_eq!((le16(0), le16(10)), (1, 8), "{name}: a ClearCodec PDU");
    let (left, top, right, bottom) = (le16(13), le16(15), le16(17), le16(19));
    ([left, top, right - left, bottom - top], pdu[25..].to_vec())
}

fn epoch(epoch: u64) -> DisplayMessage {
    DisplayMessage::Epoch {
        epoch,
        reason: if epoch == 1 {
            EpochReason::Start
        } else {
            EpochReason::Refresh
        },
    }
}

fn layout(width: u16, height: u16) -> DisplayMessage {
    DisplayMessage::Layout { width, height }
}

fn surface(surface: u16, width: u16, height: u16) -> DisplayMessage {
    DisplayMessage::CreateSurface {
        surface,
        width,
        height,
    }
}

fn place(surface: u16, x: u16, y: u16) -> DisplayMessage {
    DisplayMessage::MapSurfaceToOutput { surface, x, y }
}

fn begin(frame: u64) -> DisplayMessage {
    DisplayMessage::FrameBegin { frame }
}

fn end(frame: u64) -> DisplayMessage {
    DisplayMessage::FrameEnd { frame }
}

fn codec(
    surface: u16,
    codec: u64,
    [x, y, width, height]: [u16; 4],
    payload: &[u8],
) -> DisplayMessage {
    DisplayMessage::Codec(Codec {
        surface,
        codec,
        x,
        y,
        width,
        height,
        payload: payload.to_vec(),
    })
}

fn fill(surface: u16, color: [u8; 3], rects: &[[u16; 4]]) -> DisplayMessage {
    DisplayMessage::SolidFill {
        surface,
        color,
        rects: rects.concat(),
    }
}

fn copy(source: u16, rect: [u16; 4], destination: u16, points: &[[u16; 2]]) -> DisplayMessage {
    DisplayMessage::SurfaceToSurface {
        source,
        rect,
        destination,
        points: points.concat(),
    }
}

fn store(surface: u16, slot: u16, rect: [u16; 4]) -> DisplayMessage {
    DisplayMessage::SurfaceToCache {
        surface,
        slot,
        rect,
    }
}

fn paste(slot: u16, surface: u16, points: &[[u16; 2]]) -> DisplayMessage {
    DisplayMessage::CacheToSurface {
        slot,
        surface,
        points: points.concat(),
    }
}

fn evict(slot: u16) -> DisplayMessage {
    DisplayMessage::EvictCache { slot }
}

/// Applies every message, which must keep every rule.
fn apply_all(model: &mut Model, messages: &[DisplayMessage]) {
    for m in messages {
        model
            .apply(m)
            .unwrap_or_else(|e| panic!("{m:?} broke a rule: {e:?}"));
    }
}

/// The rule a message breaks, which leaves the model as it was.
fn breaks(model: &mut Model, m: &DisplayMessage) -> u8 {
    let before = model.picture().cloned();
    let cache = model.cache();
    let RuleError { rule, .. } = match model.apply(m) {
        Err(e) => e,
        Ok(_) => panic!("{m:?} broke no rule"),
    };
    assert_eq!(
        model.picture().cloned(),
        before,
        "{m:?} changed the picture"
    );
    assert_eq!(model.cache(), cache, "{m:?} changed the cache");
    rule
}

/// The picture's RGB at (x, y).
fn at(model: &Model, x: u16, y: u16) -> [u8; 3] {
    let p = model.picture().expect("a picture");
    let i = (usize::from(y) * usize::from(p.width) + usize::from(x)) * 4;
    assert_eq!(p.pixels[i + 3], 255, "opaque at ({x}, {y})");
    [p.pixels[i], p.pixels[i + 1], p.pixels[i + 2]]
}

/// Surface `id`'s RGB at (x, y).
fn on(model: &Model, id: u16, x: u16, y: u16) -> [u8; 3] {
    let surfaces = model.surfaces();
    let s = surfaces
        .iter()
        .find(|s| s.id == id)
        .unwrap_or_else(|| panic!("no surface {id}"));
    let i = (usize::from(y) * usize::from(s.width) + usize::from(x)) * 4;
    [s.pixels[i], s.pixels[i + 1], s.pixels[i + 2]]
}

fn rect(x: u16, y: u16, width: u16, height: u16) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// Ends frame `n`: the damage it offers, or none if nothing changed.
fn end_frame(model: &mut Model, n: u64) -> Option<Vec<Rect>> {
    let ready = model.apply(&end(n)).expect("a FrameEnd");
    let damage = model.take_damage();
    ready.map(|_| damage)
}

/// A layout epoch with its output, and its first frame ended.
fn started(width: u16, height: u16, surfaces: &[DisplayMessage]) -> Model {
    let mut m = Model::default();
    apply_all(&mut m, &[epoch(1), layout(width, height)]);
    apply_all(&mut m, surfaces);
    apply_all(&mut m, &[begin(1), end(1)]);
    m.take_damage();
    m
}

/// T8, on what Windows sends: the three ClearCodec payloads of the Windows fixture (Server 2025;
/// one with an NSCodec subcodec), at their rects on a 1280 × 800 surface, give the picture
/// IronRDP's and FreeRDP's decoders agree on, and the decodes are timed.
#[test]
fn frame_decodes_clearcodec_from_windows() {
    let mut m = Model::default();
    apply_all(
        &mut m,
        &[
            epoch(1),
            layout(1280, 800),
            surface(1, 1280, 800),
            place(1, 0, 0),
            begin(1),
        ],
    );
    let names = [
        "wts1_64x32_taskbar_strip",
        "wts1_64x64_clearcodec_tile",
        "wts1_576x128_nscodec_subregion",
    ];
    let mut rects = Vec::new();
    for name in names {
        let (r, payload) = windows_payload(name);
        apply_all(&mut m, &[codec(1, CODEC_CLEARCODEC, r, &payload)]);
        rects.push(r);
    }
    assert_eq!(
        rects,
        [[0, 768, 64, 32], [128, 192, 64, 64], [64, 64, 576, 128]]
    );
    assert!(m.apply(&end(1)).unwrap().is_some());
    let p = m.picture().unwrap();
    assert_eq!((p.width, p.height), (1280, 800));
    assert!(p.pixels.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
    let rgb = p.rgb();
    assert_eq!(salsa_ipc::hex(&Sha256::digest(&rgb)), WINDOWS_PICTURE);
    // Black but for the three rects; the window's title bar is light.
    assert_eq!(at(&m, 0, 0), [0, 0, 0]);
    assert_eq!(at(&m, 700, 100), [0, 0, 0]);
    assert_ne!(at(&m, 300, 70), [0, 0, 0]);
    assert_eq!(m.clearcodec_ms.json()["n"], 3);
    assert_eq!(m.decode_json()["clearcodec"]["n"], 3);
    assert!(m.decode_json().get("planar").is_none());
}

/// ClearCodec's caches are the epoch's (pitfalls): Windows' 8 × 4 payload needs V-bars
/// that earlier payloads of its session made, and fails alone; a glyph stored through one surface
/// is hit on another, and after a `Layout`; an `Epoch` forgets it.
#[test]
fn frame_clearcodec_keeps_its_caches() {
    let (r, payload) = windows_payload("wts1_8x4_micro_tile");
    assert_eq!(r, [374, 521, 8, 4]);
    let mut m = started(1280, 800, &[surface(1, 1280, 800), place(1, 0, 0)]);
    apply_all(&mut m, &[begin(2)]);
    assert_eq!(breaks(&mut m, &codec(1, CODEC_CLEARCODEC, r, &payload)), 6);

    // An 8 × 8 glyph: B, G, R and a fourth byte.
    let glyph: Vec<u8> = (0..64u8)
        .flat_map(|i| [i * 3, 255 - i, i ^ 0x55, 0xFF])
        .collect();
    let rgb_of = |i: usize| [glyph[i * 4 + 2], glyph[i * 4 + 1], glyph[i * 4]];
    let mut encoder = ClearCodecEncoder::new();
    let first = encoder.encode(&glyph, 8, 8);
    let hit = encoder.encode(&glyph, 8, 8);
    assert_eq!(hit.len(), 4, "a glyph hit: flags, sequence number, index");
    assert_ne!(first, hit);

    let mut m = started(
        64,
        32,
        &[
            surface(1, 32, 32),
            place(1, 0, 0),
            surface(2, 32, 32),
            place(2, 32, 0),
        ],
    );
    // Stored through surface 1, hit on surface 2.
    apply_all(
        &mut m,
        &[
            begin(2),
            codec(1, CODEC_CLEARCODEC, [0, 0, 8, 8], &first),
            codec(2, CODEC_CLEARCODEC, [4, 4, 8, 8], &hit),
        ],
    );
    assert_eq!(
        end_frame(&mut m, 2),
        Some(vec![rect(0, 0, 8, 8), rect(36, 4, 8, 8)])
    );
    for (i, (x, y)) in [(0, 0), (7, 0), (3, 5), (7, 7)].into_iter().enumerate() {
        let want = rgb_of(usize::from(y) * 8 + usize::from(x));
        assert_eq!(on(&m, 1, x, y), want, "glyph pixel {i} on surface 1");
        assert_eq!(
            on(&m, 2, 4 + x, 4 + y),
            want,
            "glyph pixel {i} on surface 2"
        );
        assert_eq!(at(&m, 36 + x, 4 + y), want, "glyph pixel {i} on the output");
    }
    // A Layout (RDP's ResetGraphics) keeps the caches: Windows goes on hitting them.
    apply_all(
        &mut m,
        &[
            layout(64, 32),
            begin(3),
            codec(1, CODEC_CLEARCODEC, [16, 16, 8, 8], &hit),
        ],
    );
    assert!(end_frame(&mut m, 3).is_some());
    assert_eq!(on(&m, 1, 16 + 3, 16 + 5), rgb_of(5 * 8 + 3));
    // A hit for another area isn't this glyph.
    apply_all(&mut m, &[begin(4)]);
    assert_eq!(
        breaks(&mut m, &codec(1, CODEC_CLEARCODEC, [0, 0, 8, 9], &hit)),
        6
    );
    apply_all(&mut m, &[end(4)]);
    // An Epoch resets everything: the same hit now misses.
    apply_all(
        &mut m,
        &[
            epoch(2),
            layout(64, 32),
            surface(1, 32, 32),
            place(1, 0, 0),
            begin(5),
        ],
    );
    assert_eq!(
        breaks(&mut m, &codec(1, CODEC_CLEARCODEC, [0, 0, 8, 8], &hit)),
        6
    );
    // And a stream that is no ClearCodec stream at all.
    assert_eq!(
        breaks(
            &mut m,
            &codec(1, CODEC_CLEARCODEC, [0, 0, 8, 8], &[0xFF; 3])
        ),
        6
    );
}

/// Alpha carries opacity only, and the output is opaque: a valid stream, raw or run-length
/// encoded, is checked and changes no pixel; a stream for another size breaks rule 6.
#[test]
fn frame_alpha_changes_no_pixel() {
    let mut m = started(8, 8, &[surface(1, 8, 8), place(1, 0, 0)]);
    apply_all(
        &mut m,
        &[begin(2), fill(1, [10, 20, 30], &[[0, 0, 8, 8]]), end(2)],
    );
    m.take_damage();
    let before = m.picture().cloned();
    // "LA", compressed or not, then the opacities: 4 × 2 raw; 4 × 2 as runs of 3 and 5.
    let raw = [&[0x4C, 0x41, 0, 0][..], &[0x80; 8]].concat();
    let rle = [0x4C, 0x41, 1, 0, 0x00, 3, 0xFF, 5];
    apply_all(
        &mut m,
        &[
            begin(3),
            codec(1, CODEC_ALPHA, [2, 3, 4, 2], &raw),
            codec(1, CODEC_ALPHA, [2, 3, 4, 2], &rle),
        ],
    );
    assert_eq!(end_frame(&mut m, 3), None, "no damage");
    assert_eq!(m.picture().cloned(), before);
    assert_eq!(at(&m, 2, 3), [10, 20, 30]);

    apply_all(&mut m, &[begin(4)]);
    let bad: [(&str, [u16; 4], &[u8]); 5] = [
        ("runs for 8 pixels on 9", [0, 0, 3, 3], &rle),
        ("runs for 8 pixels on 6", [0, 0, 3, 2], &rle),
        ("raw opacities cut short", [0, 0, 3, 3], &raw),
        (
            "no signature",
            [0, 0, 4, 2],
            &[0x41, 0x4C, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8],
        ),
        ("a header cut short", [0, 0, 4, 2], &[0x4C, 0x41, 0]),
    ];
    for (what, r, payload) in bad {
        assert_eq!(
            breaks(&mut m, &codec(1, CODEC_ALPHA, r, payload)),
            6,
            "{what}"
        );
    }
    // Rule 5 comes first: a rect outside its surface.
    assert_eq!(
        breaks(&mut m, &codec(1, CODEC_ALPHA, [6, 3, 4, 2], &raw)),
        5
    );
}

/// Fills and copies in a layout epoch: on a placed surface they damage what they changed, moved
/// by the surface's place; on an unplaced one they draw, and damage nothing. A rect outside its
/// surface breaks rule 5, and a fill belongs to a frame of a layout epoch.
#[test]
fn frame_fills_and_copies_in_layout_epochs() {
    let (red, green, blue) = ([200, 0, 0], [0, 200, 0], [0, 0, 200]);
    let mut m = started(
        40,
        30,
        &[surface(1, 20, 20), place(1, 10, 5), surface(2, 10, 10)],
    );
    // Two rects of one fill, on the placed surface.
    apply_all(
        &mut m,
        &[begin(2), fill(1, red, &[[0, 0, 4, 4], [10, 10, 5, 6]])],
    );
    assert_eq!(
        end_frame(&mut m, 2),
        Some(vec![rect(10, 5, 4, 4), rect(20, 15, 5, 6)])
    );
    assert_eq!(at(&m, 10, 5), red);
    assert_eq!(at(&m, 13, 8), red);
    assert_eq!(at(&m, 14, 8), [0, 0, 0]);
    assert_eq!(at(&m, 24, 20), red);
    assert_eq!(at(&m, 25, 21), [0, 0, 0]);
    // The same fill again changes nothing: no picture.
    apply_all(&mut m, &[begin(3), fill(1, red, &[[0, 0, 4, 4]])]);
    assert_eq!(end_frame(&mut m, 3), None);
    // A fill that overlaps what is red already damages only what changed.
    apply_all(&mut m, &[begin(4), fill(1, red, &[[0, 0, 6, 4]])]);
    assert_eq!(end_frame(&mut m, 4), Some(vec![rect(14, 5, 2, 4)]));
    // On the unplaced surface: drawn, and nothing to show.
    apply_all(
        &mut m,
        &[
            begin(5),
            fill(2, green, &[[0, 0, 10, 10]]),
            fill(2, blue, &[[2, 2, 3, 3]]),
        ],
    );
    assert_eq!(end_frame(&mut m, 5), None);
    assert_eq!(on(&m, 2, 0, 0), green);
    assert_eq!(on(&m, 2, 4, 4), blue);
    assert_eq!(on(&m, 2, 5, 5), green);
    // A copy from the unplaced surface to two points of the placed one.
    apply_all(
        &mut m,
        &[begin(6), copy(2, [1, 1, 5, 5], 1, &[[6, 0], [15, 15]])],
    );
    assert_eq!(
        end_frame(&mut m, 6),
        Some(vec![rect(16, 5, 5, 5), rect(25, 20, 5, 5)])
    );
    assert_eq!(at(&m, 16, 5), green);
    assert_eq!(at(&m, 17, 6), blue);
    assert_eq!(at(&m, 20, 9), green);
    assert_eq!(at(&m, 29, 24), green);
    assert_eq!(at(&m, 26, 21), blue);
    // A copy within the placed surface, overlapping itself: through a temporary buffer.
    apply_all(&mut m, &[begin(7), copy(1, [6, 0, 5, 5], 1, &[[8, 2]])]);
    assert_eq!(end_frame(&mut m, 7), Some(vec![rect(18, 7, 5, 5)]));
    assert_eq!(at(&m, 18, 7), green);
    assert_eq!(at(&m, 19, 8), blue);
    assert_eq!(at(&m, 22, 11), green);
    // A copy onto the unplaced surface draws there, and damages nothing.
    apply_all(&mut m, &[begin(8), copy(1, [0, 0, 4, 4], 2, &[[6, 6]])]);
    assert_eq!(end_frame(&mut m, 8), None);
    assert_eq!(on(&m, 2, 6, 6), red);
    assert_eq!(on(&m, 2, 9, 9), red);

    // Rule 5: rects outside their surface, and surfaces that don't exist.
    apply_all(&mut m, &[begin(9)]);
    for bad in [
        fill(1, red, &[[0, 0, 4, 4], [17, 0, 4, 4]]),
        fill(1, red, &[[0, 19, 1, 2]]),
        fill(2, red, &[[0, 0, 11, 1]]),
        fill(3, red, &[[0, 0, 1, 1]]),
        copy(1, [18, 0, 3, 3], 2, &[[0, 0]]),
        copy(1, [0, 0, 3, 3], 2, &[[0, 0], [8, 0]]),
        copy(3, [0, 0, 1, 1], 1, &[[0, 0]]),
    ] {
        assert_eq!(breaks(&mut m, &bad), 5, "{bad:?}");
    }
    // The first rect of a refused fill wasn't painted.
    assert_eq!(on(&m, 1, 19, 0), [0, 0, 0]);
    apply_all(&mut m, &[end(9)]);
    // Rule 3: a fill comes only inside a frame.
    assert_eq!(breaks(&mut m, &fill(1, red, &[[0, 0, 1, 1]])), 3);
    // Rule 2: a single-surface epoch has no fill.
    let mut single = Model::default();
    apply_all(&mut single, &[epoch(1), surface(1, 8, 8), begin(1)]);
    assert_eq!(breaks(&mut single, &fill(1, red, &[[0, 0, 1, 1]])), 2);
}

/// The cache (rule 7): a store, pastes at several points, a slot replaced, an eviction; what a
/// `Layout`, the surface's deletion and an `Epoch` do to it; a paste from an empty slot; and the
/// 100 MiB budget, counting a replaced bitmap as gone.
#[test]
fn frame_cache_stores_pastes_and_evicts() {
    let (red, green) = ([200, 0, 0], [0, 200, 0]);
    let mut m = started(
        40,
        30,
        &[surface(1, 20, 20), place(1, 10, 5), surface(2, 10, 10)],
    );
    assert_eq!(m.cache(), (0, 0));
    apply_all(
        &mut m,
        &[
            begin(2),
            fill(1, red, &[[0, 0, 4, 2]]),
            fill(1, green, &[[1, 0, 1, 1]]),
            // Inside a frame.
            store(1, 7, [0, 0, 4, 2]),
            paste(7, 1, &[[10, 10], [16, 18]]),
            paste(7, 2, &[[0, 0]]),
        ],
    );
    assert_eq!(m.cache(), (1, 4 * 2 * 4));
    assert_eq!(
        end_frame(&mut m, 2),
        Some(vec![
            rect(10, 5, 4, 2),
            rect(11, 5, 1, 1),
            rect(20, 15, 4, 2),
            rect(26, 23, 4, 2)
        ])
    );
    for (x, y) in [(20, 15), (26, 23)] {
        assert_eq!(at(&m, x, y), red);
        assert_eq!(at(&m, x + 1, y), green);
        assert_eq!(at(&m, x + 3, y + 1), red);
        assert_eq!(at(&m, x + 4, y + 1), [0, 0, 0]);
    }
    assert_eq!(on(&m, 2, 1, 0), green);
    // The bitmap is the surface as it was at the store: drawing over its rect changes no slot.
    // The store may also come outside a frame; slot 9 takes another rect.
    apply_all(
        &mut m,
        &[
            begin(3),
            fill(1, green, &[[0, 0, 4, 2]]),
            end(3),
            store(1, 9, [0, 0, 3, 1]),
            begin(4),
            paste(7, 1, &[[0, 10]]),
            paste(9, 1, &[[0, 14]]),
        ],
    );
    assert_eq!(m.cache(), (2, 32 + 12));
    assert_eq!(on(&m, 1, 0, 10), red);
    assert_eq!(on(&m, 1, 1, 10), green);
    assert_eq!(on(&m, 1, 2, 14), green);
    assert_eq!(on(&m, 1, 3, 14), [0, 0, 0]);
    // A paste that changes nothing damages nothing.
    m.apply(&end(4)).unwrap();
    m.take_damage();
    apply_all(&mut m, &[begin(5), paste(7, 1, &[[0, 10]])]);
    assert_eq!(end_frame(&mut m, 5), None);
    // A store into a filled slot replaces its bitmap, and its bytes.
    apply_all(&mut m, &[store(1, 7, [0, 0, 2, 2]), begin(6)]);
    assert_eq!(m.cache(), (2, 16 + 12));
    apply_all(&mut m, &[paste(7, 2, &[[8, 8]])]);
    assert_eq!(on(&m, 2, 9, 9), green);
    // Rule 5: a paste that leaves the surface, at any of its points; a surface that doesn't
    // exist; an empty slot, pasted from or evicted.
    for bad in [
        paste(7, 2, &[[0, 0], [9, 8]]),
        paste(7, 3, &[[0, 0]]),
        paste(8, 1, &[[0, 0]]),
        evict(8),
        store(1, 8, [18, 18, 3, 1]),
        store(3, 8, [0, 0, 1, 1]),
    ] {
        assert_eq!(breaks(&mut m, &bad), 5, "{bad:?}");
    }
    apply_all(&mut m, &[end(6)]);
    // Rule 3: a paste comes only inside a frame; an eviction may come outside one.
    assert_eq!(breaks(&mut m, &paste(7, 1, &[[0, 0]])), 3);
    apply_all(&mut m, &[evict(9)]);
    assert_eq!(m.cache(), (1, 16));
    assert_eq!(breaks(&mut m, &evict(9)), 5);

    // The cache survives a Layout and its surface's deletion.
    apply_all(
        &mut m,
        &[
            layout(40, 30),
            DisplayMessage::DeleteSurface { surface: 1 },
            begin(7),
            paste(7, 2, &[[4, 0]]),
        ],
    );
    assert_eq!(m.cache(), (1, 16));
    assert_eq!(on(&m, 2, 5, 1), green);
    apply_all(&mut m, &[end(7)]);
    // An Epoch empties it.
    apply_all(
        &mut m,
        &[epoch(2), layout(40, 30), surface(2, 10, 10), begin(8)],
    );
    assert_eq!(m.cache(), (0, 0));
    assert_eq!(breaks(&mut m, &paste(7, 2, &[[0, 0]])), 5);

    // Rule 2: a single-surface epoch has no cache.
    let mut single = Model::default();
    apply_all(&mut single, &[epoch(1), surface(1, 8, 8), begin(1)]);
    for bad in [store(1, 1, [0, 0, 1, 1]), paste(1, 1, &[[0, 0]]), evict(1)] {
        assert_eq!(breaks(&mut single, &bad), 2, "{bad:?}");
    }

    // The budget: two 4096 × 3200 bitmaps are 104,857,600 bytes exactly.
    let mut m = started(64, 64, &[surface(1, 4096, 3200)]);
    apply_all(
        &mut m,
        &[
            store(1, 1, [0, 0, 4096, 3200]),
            store(1, 2, [0, 0, 4096, 3200]),
        ],
    );
    assert_eq!(m.cache(), (2, MAX_CACHE_BYTES));
    assert_eq!(breaks(&mut m, &store(1, 3, [0, 0, 1, 1])), 7);
    // The slot's old bitmap is gone before the new one is counted.
    apply_all(&mut m, &[store(1, 2, [0, 0, 4096, 3200])]);
    assert_eq!(m.cache(), (2, MAX_CACHE_BYTES));
    apply_all(&mut m, &[store(1, 2, [0, 0, 4096, 3199])]);
    assert_eq!(m.cache(), (2, MAX_CACHE_BYTES - 4096 * 4));
    apply_all(&mut m, &[store(1, 3, [0, 0, 4096, 1])]);
    assert_eq!(breaks(&mut m, &store(1, 4, [0, 0, 1, 1])), 7);
    apply_all(&mut m, &[evict(1), store(1, 4, [0, 0, 1, 1])]);
    assert_eq!(m.cache(), (3, 4096 * 3200 * 4 + 4));
}

/// Progressive, on the first payload FreeRDP's shadow server sent a 320 × 200 session
/// (`shadow-progressive-first.bin`: 20 tiles of the blank screen it starts with, before its first
/// capture): it decodes on its surface; a rect that isn't the whole surface, and a payload cut
/// short, break rule 6; and its decoder's state belongs to its surface. A `Layout` keeps it, and
/// deleting the surface and making it again starts from none.
#[test]
fn frame_progressive_state_belongs_to_its_surface() {
    let first = testdata("shadow-progressive-first.bin");
    // The stream's SYNC (12 bytes) and CONTEXT (10) blocks establish the surface's context. A
    // server sends them once (Windows never repeats them): a payload without them decodes only
    // with the state an earlier payload left on its surface.
    assert_eq!(first[..2], [0xC0, 0xCC], "a SYNC block first");
    assert_eq!(first[12..14], [0xC3, 0xCC], "then a CONTEXT block");
    let later = &first[22..];
    let whole = [0, 0, 320, 200];
    let surfaces = [surface(1, 320, 200), place(1, 0, 0), surface(2, 320, 200)];
    let mut m = started(320, 200, &surfaces);

    // It decodes, and draws the screen the server showed: blank, as near black as a lossy codec
    // makes it, and opaque.
    apply_all(
        &mut m,
        &[begin(2), codec(1, CODEC_PROGRESSIVE, whole, &first), end(2)],
    );
    m.take_damage();
    let drawn = m.picture().unwrap().pixels.clone();
    assert!(
        drawn
            .as_chunks::<4>()
            .0
            .iter()
            .all(|px| px[..3].iter().all(|&c| c <= 8) && px[3] == 255),
        "a blank screen"
    );
    assert_eq!(m.progressive_ms.json()["n"], 1);
    assert_eq!(m.decode_json()["progressive"]["n"], 1);
    // The same screen again changes no pixel: no picture is offered.
    apply_all(
        &mut m,
        &[begin(3), codec(1, CODEC_PROGRESSIVE, whole, &first)],
    );
    assert_eq!(end_frame(&mut m, 3), None);
    assert_eq!(m.progressive_ms.json()["n"], 2);

    // Rule 6: a rect that isn't the whole surface; a payload cut short, or no stream at all.
    apply_all(&mut m, &[begin(4)]);
    for r in [[0, 0, 320, 199], [1, 0, 319, 200], [0, 0, 64, 64]] {
        assert_eq!(breaks(&mut m, &codec(1, CODEC_PROGRESSIVE, r, &first)), 6);
    }
    // (A tail shorter than a block's 6-byte header isn't a block: IronRDP's decoder ignores it.)
    for cut in [&first[..first.len() - 7], &first[..40], &first[..10]] {
        assert_eq!(
            breaks(&mut m, &codec(1, CODEC_PROGRESSIVE, whole, cut)),
            6,
            "{} bytes",
            cut.len()
        );
    }
    // Rule 5 comes first: a surface that doesn't exist.
    assert_eq!(
        breaks(&mut m, &codec(3, CODEC_PROGRESSIVE, whole, &first)),
        5
    );

    // The state is the surface's: surface 1 has a context, and surface 2 never got one.
    apply_all(&mut m, &[codec(1, CODEC_PROGRESSIVE, whole, later)]);
    assert_eq!(
        breaks(&mut m, &codec(2, CODEC_PROGRESSIVE, whole, later)),
        6
    );
    assert_eq!(
        breaks(&mut m, &codec(2, CODEC_PROGRESSIVE, whole, &[1, 2, 3])),
        6
    );
    apply_all(&mut m, &[end(4)]);
    // A Layout (RDP's ResetGraphics) keeps it.
    apply_all(
        &mut m,
        &[
            layout(320, 200),
            begin(5),
            codec(1, CODEC_PROGRESSIVE, whole, later),
            end(5),
        ],
    );
    // Deleting the surface drops it: made again, the surface starts from no tile and no
    // context, and the first payload draws it afresh, to the same pixels.
    apply_all(
        &mut m,
        &[
            DisplayMessage::DeleteSurface { surface: 1 },
            surface(1, 320, 200),
            place(1, 0, 0),
            begin(6),
        ],
    );
    assert_eq!(
        breaks(&mut m, &codec(1, CODEC_PROGRESSIVE, whole, later)),
        6
    );
    apply_all(
        &mut m,
        &[
            codec(1, CODEC_PROGRESSIVE, whole, &first),
            codec(1, CODEC_PROGRESSIVE, whole, later),
            end(6),
        ],
    );
    assert!(m.picture().unwrap().pixels == drawn);
    // An Epoch resets everything.
    apply_all(&mut m, &[epoch(2), layout(320, 200)]);
    apply_all(&mut m, &surfaces[..2]);
    apply_all(&mut m, &[begin(7)]);
    assert_eq!(
        breaks(&mut m, &codec(1, CODEC_PROGRESSIVE, whole, later)),
        6
    );
    apply_all(
        &mut m,
        &[codec(1, CODEC_PROGRESSIVE, whole, &first), end(7)],
    );
}

/// Windows Server 2019 sent column 10's tiles (x 640–703, rows 0–9) as
/// difference-mode `TILE_FIRST`s whose REGION covers x 678–703 only, then, in the same RDPGFX
/// frame, a payload with other tiles whose REGION covers x 0–677 of those rows. A payload draws its
/// own tiles only, as FreeRDP does: the second draws nothing of column 10's rows 0–9, and the
/// first draws them only within its rect.
#[test]
fn server2019_progressive_payload_draws_only_its_own_tiles() {
    use ironrdp_graphics::progressive::ProgressiveDecoder;
    let payload = |n: u8| testdata(&format!("server2019-progressive/{n}.bin"));
    let mut decoder = ProgressiveDecoder::new();
    decoder.begin_frame();
    let first = decoder.decode_bitmap(1, 1, 1024, 768, &payload(1)).unwrap();
    decoder.end_frame();
    assert!(first.iter().any(|t| t.x_idx == 10 && t.y_idx == 4));

    decoder.begin_frame();
    let column = decoder.decode_bitmap(1, 1, 1024, 768, &payload(2)).unwrap();
    let ours: Vec<_> = column
        .iter()
        .filter(|t| t.x_idx == 10 && t.y_idx < 10)
        .collect();
    assert_eq!(ours.len(), 10, "column 10's rows 0-9");
    for t in &ours {
        assert!(!t.update_rectangles.is_empty());
        assert!(
            t.update_rectangles
                .iter()
                .all(|r| r.left >= 678 && r.right <= 704),
            "tile {},{} drawn at {:?}",
            t.x_idx,
            t.y_idx,
            t.update_rectangles
        );
    }
    let rest = decoder.decode_bitmap(1, 1, 1024, 768, &payload(3)).unwrap();
    decoder.end_frame();
    assert!(!rest.is_empty());
    let stale: Vec<_> = rest
        .iter()
        .filter(|t| t.x_idx == 10 && t.y_idx < 10)
        .map(|t| (t.x_idx, t.y_idx, t.update_rectangles.clone()))
        .collect();
    assert!(
        stale.is_empty(),
        "the second payload redrew the first's tiles: {stale:?}"
    );
}

/// T5f: a Progressive tile keeps its coefficients and signs (about 36 KB) only while its newest
/// pass isn't final; then only its sub-band reference (24 KB) stays, which a difference tile reads.
/// FreeRDP's shadow server sends whole-quality tiles: 20 of them leave no tile state and 20
/// references, sent again the same, and deleting the surface drops both. Windows Server 2019's
/// flyout (partial passes) keeps the state of each tile whose newest pass isn't final, and only
/// theirs.
#[test]
fn progressive_tiles_keep_no_state_past_their_final_pass() {
    use ironrdp_graphics::progressive::ProgressiveDecoder;
    let first = testdata("shadow-progressive-first.bin");
    let whole = [0, 0, 320, 200];
    let mut m = started(320, 200, &[surface(1, 320, 200), place(1, 0, 0)]);
    assert_eq!(m.progressive_state(), (0, 0));
    for frame in [2, 3] {
        apply_all(
            &mut m,
            &[
                begin(frame),
                codec(1, CODEC_PROGRESSIVE, whole, &first),
                end(frame),
            ],
        );
        assert_eq!(m.refining.passes_final, 20 * (frame - 1));
        assert_eq!(m.progressive_state(), (0, 20), "frame {frame}");
    }
    apply_all(&mut m, &[DisplayMessage::DeleteSurface { surface: 1 }]);
    assert_eq!(m.progressive_state(), (0, 0));

    let payload = |n: u8| testdata(&format!("server2019-progressive/{n}.bin"));
    let mut decoder = ProgressiveDecoder::new();
    let mut refining = std::collections::BTreeSet::new();
    let mut taken = std::collections::BTreeSet::new();
    for n in 1..=3 {
        decoder.begin_frame();
        let tiles = decoder.decode_bitmap(1, 1, 1024, 768, &payload(n)).unwrap();
        decoder.end_frame();
        for t in &tiles {
            taken.insert((t.x_idx, t.y_idx));
            if t.final_pass {
                refining.remove(&(t.x_idx, t.y_idx));
            } else {
                refining.insert((t.x_idx, t.y_idx));
            }
        }
        assert_eq!(decoder.tile_states(), refining.len(), "payload {n}");
        assert_eq!(decoder.tile_references(), taken.len(), "payload {n}");
    }
}

/// T5f, the edges of freeing a tile's state at its final pass, on streams made here (a 128 × 64
/// surface): a partial `TILE_FIRST` keeps its state; a whole-quality `TILE_SIMPLE` frees it, and
/// a difference tile with no change then draws that tile's pixels again from its reference; a
/// `TILE_UPGRADE` of a freed tile draws nothing and allocates nothing; a later REGION of a payload
/// draws a tile an earlier one decoded at its final pass, from its reference.
#[test]
fn progressive_difference_tiles_read_a_freed_tiles_reference() {
    use ironrdp_graphics::progressive::{ProgressiveDecoder, encode_first_pass, rgba_to_ycbcr};
    use ironrdp_pdu::codecs::rfx::RfxRectangle;
    use ironrdp_pdu::codecs::rfx::progressive::{
        ComponentCodecQuant, ProgressiveBlock, ProgressiveCodecQuant, ProgressiveContextPdu,
        ProgressiveFrameBeginPdu, ProgressiveFrameEndPdu, ProgressiveRegion, ProgressiveSyncPdu,
        ProgressiveTile, TILE_FLAG_DIFFERENCE, TileFirst, TileSimple, TileUpgrade,
        encode_progressive_stream,
    };
    let base = ComponentCodecQuant {
        ll3: 6,
        hl3: 6,
        lh3: 6,
        hh3: 6,
        hl2: 6,
        lh2: 6,
        hh2: 6,
        hl1: 6,
        lh1: 6,
        hh1: 6,
    };
    let coarse = ComponentCodecQuant {
        ll3: 2,
        hl3: 2,
        lh3: 2,
        hh3: 2,
        hl2: 2,
        lh2: 2,
        hh2: 2,
        hl1: 2,
        lh1: 2,
        hh1: 2,
    };
    // A tile's Y, Cb and Cr as RLGR1 at progressive quantization `prog`.
    let encode = |pixels: &[u8], prog: &ComponentCodecQuant| -> [Vec<u8>; 3] {
        let mut ycbcr = [[0i16; 4096]; 3];
        let [y, cb, cr] = &mut ycbcr;
        rgba_to_ycbcr(pixels, y, cb, cr);
        ycbcr.map(|mut c| {
            let mut out = vec![0u8; 16384];
            let n = encode_first_pass(&mut c, &mut out, &base, prog, false).unwrap();
            out.truncate(n);
            out
        })
    };
    // A payload of REGIONs, each over x..x + width of the surface, with its tiles.
    let regions = |regions: Vec<(u16, u16, Vec<ProgressiveTile<'_>>)>| -> Vec<u8> {
        let mut blocks = vec![
            ProgressiveBlock::Sync(ProgressiveSyncPdu),
            ProgressiveBlock::Context(ProgressiveContextPdu {
                context_id: 0,
                tile_size: 0x40,
                flags: 0,
            }),
            ProgressiveBlock::FrameBegin(ProgressiveFrameBeginPdu {
                frame_index: 0,
                region_count: regions.len() as u16,
            }),
        ];
        for (x, width, tiles) in regions {
            blocks.push(ProgressiveBlock::Region(ProgressiveRegion {
                tile_size: 0x40,
                rects: vec![RfxRectangle {
                    x,
                    y: 0,
                    width,
                    height: 64,
                }],
                quant_vals: vec![base],
                quant_prog_vals: vec![ProgressiveCodecQuant {
                    quality: 0,
                    y_quant: coarse,
                    cb_quant: coarse,
                    cr_quant: coarse,
                }],
                flags: 0,
                tiles,
            }));
        }
        blocks.push(ProgressiveBlock::FrameEnd(ProgressiveFrameEndPdu));
        encode_progressive_stream(&blocks).unwrap()
    };
    let stream = |tiles| regions(vec![(0, 128, tiles)]);
    fn simple(x_idx: u16, flags: u8, [y, cb, cr]: &[Vec<u8>; 3]) -> ProgressiveTile<'_> {
        ProgressiveTile::Simple(TileSimple {
            quant_idx_y: 0,
            quant_idx_cb: 0,
            quant_idx_cr: 0,
            x_idx,
            y_idx: 0,
            flags,
            y_data: y,
            cb_data: cb,
            cr_data: cr,
            tail_data: &[],
        })
    }
    // A gradient, and no change.
    let pixels: Vec<u8> = (0..4096u32)
        .flat_map(|i| [(i % 64 * 4) as u8, (i / 64 * 4) as u8, 128, 255])
        .collect();
    let picture = encode(&pixels, &ComponentCodecQuant::LOSSLESS);
    // A difference tile's coefficients are deltas: none.
    let unchanged = [(); 3].map(|()| {
        let mut out = vec![0u8; 16384];
        let n = encode_first_pass(
            &mut [0; 4096],
            &mut out,
            &base,
            &ComponentCodecQuant::LOSSLESS,
            false,
        )
        .unwrap();
        out.truncate(n);
        out
    });
    let partial = encode(&pixels, &coarse);

    let mut decoder = ProgressiveDecoder::new();
    let decode = |decoder: &mut ProgressiveDecoder, tiles| {
        decoder
            .decode_bitmap(1, 0, 128, 64, &stream(tiles))
            .unwrap()
    };
    // Tile 0 whole; tile 1 a first pass at a reduced quality.
    let [y, cb, cr] = &partial;
    let first = decode(
        &mut decoder,
        vec![
            simple(0, 0, &picture),
            ProgressiveTile::First(TileFirst {
                quant_idx_y: 0,
                quant_idx_cb: 0,
                quant_idx_cr: 0,
                x_idx: 1,
                y_idx: 0,
                flags: 0,
                quality: 0,
                y_data: y,
                cb_data: cb,
                cr_data: cr,
                tail_data: &[],
            }),
        ],
    );
    assert_eq!(first.len(), 2);
    assert!(first[0].final_pass && !first[1].final_pass);
    let drawn = first[0].pixels.clone();
    assert!(
        drawn.iter().zip(&pixels).all(|(a, b)| a.abs_diff(*b) <= 16),
        "the gradient (the crate's encoder converts colour with BT.601's coefficients, and the \
         decoder with RemoteFX's, as FreeRDP: 13 a channel apart at most)"
    );
    assert_eq!(decoder.tile_states(), 1, "tile 1 refines; tile 0 is freed");
    assert_eq!(decoder.tile_references(), 2);

    // Tile 0, a difference tile with no change: drawn from its reference, as it was.
    let again = decode(
        &mut decoder,
        vec![simple(0, TILE_FLAG_DIFFERENCE, &unchanged)],
    );
    assert_eq!(again.len(), 1);
    assert!(again[0].final_pass);
    assert!(again[0].pixels == drawn, "a difference tile of no change");

    // An upgrade of tile 0, whose state was freed, draws nothing and allocates nothing.
    let upgrade = |x_idx| {
        ProgressiveTile::Upgrade(TileUpgrade {
            quant_idx_y: 0,
            quant_idx_cb: 0,
            quant_idx_cr: 0,
            x_idx,
            y_idx: 0,
            quality: 0xFF,
            y_srl_data: &[],
            y_raw_data: &[],
            cb_srl_data: &[],
            cb_raw_data: &[],
            cr_srl_data: &[],
            cr_raw_data: &[],
        })
    };
    assert!(decode(&mut decoder, vec![upgrade(0)]).is_empty());
    assert_eq!(decoder.tile_states(), 1);

    // Tile 1 made whole: no state is left, only the two references.
    let whole = decode(&mut decoder, vec![simple(1, 0, &picture)]);
    assert!(whole[0].final_pass && whole[0].pixels == drawn);
    assert_eq!((decoder.tile_states(), decoder.tile_references()), (0, 2));

    // Two REGIONs in a payload: the first decodes tile 0 and shows its left half; the second, with
    // no tile, shows its right half, drawn again from the reference of a tile that kept no state.
    let two = regions(vec![
        (0, 32, vec![simple(0, 0, &picture)]),
        (32, 32, vec![]),
    ]);
    let halves = decoder.decode_bitmap(1, 0, 128, 64, &two).unwrap();
    let drew: Vec<_> = halves
        .iter()
        .map(|t| {
            let r = &t.update_rectangles[..];
            (t.x_idx, t.final_pass, r.len(), r[0].left, r[0].right)
        })
        .collect();
    assert_eq!(drew, [(0, true, 1, 0, 32), (0, true, 1, 32, 64)]);
    assert!(halves.iter().all(|t| t.pixels == drawn));
    assert_eq!(decoder.tile_states(), 0);

    decoder.delete_surface(1);
    assert_eq!((decoder.tile_states(), decoder.tile_references()), (0, 0));
}

/// A held open's stream starts at the frame its picture stands on (`standing`): a fill of the
/// whole screen stands, and so does FreeRDP's shadow server's whole screen of `TILE_SIMPLE`s on
/// a 320 × 200 surface; sent again without its CONTEXT block, as a host sends every frame after
/// its first, it stands with a lead that gives the band layout. A model that takes the epoch's structure, then that
/// frame with the lead at its start, has the picture of the one that took everything, and they
/// stay alike over what follows. A frame that leaves some of the screen, and any frame once the
/// epoch kept a cache slot, doesn't stand.
#[test]
fn a_frame_of_the_whole_screen_from_its_own_bytes_is_one_the_picture_stands_on() {
    let first = testdata("shadow-progressive-first.bin");
    // SYNC (12 bytes), CONTEXT (10), then the frame: the same without its CONTEXT.
    assert_eq!(first[12..14], [0xC3, 0xCC]);
    let bare = [&first[..12], &first[22..]].concat();
    let whole = [0, 0, 320, 200];
    let structure = [
        epoch(1),
        layout(320, 200),
        surface(1, 320, 200),
        place(1, 0, 0),
    ];
    let mut m = Model::default();
    apply_all(&mut m, &structure);
    assert_eq!(m.stands_on(), None);
    // xrdp's own screen: a fill of the whole of it, which reads nothing and stands too.
    apply_all(&mut m, &[begin(1), fill(1, [9, 9, 9], &[whole])]);
    assert_eq!(m.stands_on(), None, "not while its frame is open");
    apply_all(&mut m, &[end(1)]);
    assert_eq!(m.stands_on(), Some((1, Vec::new())));
    // The whole screen, with its CONTEXT: it stands, and needs no lead.
    apply_all(
        &mut m,
        &[begin(2), codec(1, CODEC_PROGRESSIVE, whole, &first)],
    );
    assert_eq!(m.stands_on(), None, "not while its frame is open");
    apply_all(&mut m, &[end(2)]);
    assert_eq!(m.stands_on(), Some((2, Vec::new())));
    // Again, without one: it stands with the band layout in its lead.
    let frame = [begin(3), codec(1, CODEC_PROGRESSIVE, whole, &bare), end(3)];
    apply_all(&mut m, &frame);
    let (on, lead) = m.stands_on().expect("frame 3 stands");
    assert_eq!(on, 3);
    let [DisplayMessage::Codec(context)] = lead.as_slice() else {
        panic!("{lead:?}");
    };
    assert_eq!(
        (
            context.surface,
            context.codec,
            context.width,
            context.height
        ),
        (1, CODEC_PROGRESSIVE, 320, 200)
    );
    assert_eq!(context.payload, first[..22], "a SYNC and the CONTEXT");

    // The model that takes the structure and the stream from frame 3, the lead at its start.
    let mut from = Model::default();
    apply_all(&mut from, &structure);
    apply_all(&mut from, &frame[..1]);
    apply_all(&mut from, &lead);
    apply_all(&mut from, &frame[1..]);
    assert_eq!(from.picture(), m.picture());
    assert_ne!(at(&m, 5, 5), [9, 9, 9], "the frame drew over xrdp's screen");
    // Without the lead, the frame has no band layout to decode with.
    let mut without = Model::default();
    apply_all(&mut without, &structure);
    apply_all(&mut without, &frame[..1]);
    assert_eq!(breaks(&mut without, &frame[1]), 6);
    // What follows draws alike on both: the same tiles again, and a fill.
    for model in [&mut m, &mut from] {
        apply_all(
            model,
            &[
                begin(4),
                codec(1, CODEC_PROGRESSIVE, whole, &bare),
                fill(1, [1, 2, 3], &[[10, 10, 20, 20]]),
                end(4),
            ],
        );
    }
    assert_eq!(from.picture(), m.picture());
    // Frame 4 drew a fill over its tiles, which reads nothing: the picture stands on it.
    assert_eq!(m.stands_on().map(|s| s.0), Some(4));

    // The whole screen again, its first tile coded as a difference from the pass before: the
    // frame builds on that pass, and doesn't stand. (A `TILE_SIMPLE`'s flags are 13 bytes in.)
    let tile = bare
        .windows(2)
        .position(|w| w == [0xC5, 0xCC])
        .expect("a tile");
    let mut builds = bare.clone();
    builds[tile + 13] |= 1;
    apply_all(
        &mut m,
        &[
            begin(5),
            codec(1, CODEC_PROGRESSIVE, whole, &builds),
            end(5),
        ],
    );
    assert_eq!(m.stands_on().map(|s| s.0), Some(4));

    // A frame of part of the screen (Windows Server 2019's flyout, on its own surface's size)
    // doesn't stand; nor does a whole one once the epoch kept a cache slot.
    let mut partial = Model::default();
    apply_all(
        &mut partial,
        &[
            epoch(1),
            layout(1024, 768),
            surface(1, 1024, 768),
            place(1, 0, 0),
            begin(1),
            codec(
                1,
                CODEC_PROGRESSIVE,
                [0, 0, 1024, 768],
                &testdata("server2019-progressive/1.bin"),
            ),
            end(1),
        ],
    );
    assert_eq!(partial.stands_on(), None);
    let mut cached = Model::default();
    apply_all(&mut cached, &structure);
    apply_all(
        &mut cached,
        &[
            begin(1),
            fill(1, [9, 9, 9], &[whole]),
            store(1, 1, [0, 0, 8, 8]),
            end(1),
            begin(2),
            codec(1, CODEC_PROGRESSIVE, whole, &first),
            end(2),
        ],
    );
    assert_eq!(cached.stands_on(), None);
    // A surface that isn't the whole output: nothing stands.
    let mut small = Model::default();
    apply_all(
        &mut small,
        &[
            epoch(1),
            layout(640, 400),
            surface(1, 320, 200),
            place(1, 0, 0),
            begin(1),
            codec(1, CODEC_PROGRESSIVE, whole, &first),
            end(1),
        ],
    );
    assert_eq!(small.stands_on(), None);
}

/// What the decoder says a Progressive stream read of the state from before it, and the stream
/// that gives a surface its band layout alone: a SYNC and a CONTEXT block as the codec's own
/// encoder writes them, which draws nothing. A decoder given it in place of the streams before a
/// frame that reads no tile's earlier pass decodes that frame, and a difference after it, as the
/// decoder that saw them all.
#[test]
fn a_progressive_stream_says_what_it_read_and_the_context_stream_stands_in_for_it() {
    use ironrdp_graphics::progressive::{ProgressiveDecoder, StreamReads, context_stream};
    use ironrdp_pdu::codecs::rfx::progressive::{
        FLAG_DWT_REDUCE_EXTRAPOLATE, ProgressiveBlock, ProgressiveContextPdu, ProgressiveSyncPdu,
        encode_progressive_stream,
    };
    for (reduce_extrapolate, flags) in [(false, 0), (true, FLAG_DWT_REDUCE_EXTRAPOLATE)] {
        let encoded = encode_progressive_stream(&[
            ProgressiveBlock::Sync(ProgressiveSyncPdu),
            ProgressiveBlock::Context(ProgressiveContextPdu {
                context_id: 0,
                tile_size: 0x0040,
                flags,
            }),
        ])
        .unwrap();
        assert_eq!(context_stream(reduce_extrapolate)[..], encoded[..]);
        let mut decoder = ProgressiveDecoder::new();
        assert_eq!(decoder.band_layout(1), None);
        let tiles = decoder
            .decode_bitmap(1, 0, 320, 200, &context_stream(reduce_extrapolate))
            .unwrap();
        assert!(tiles.is_empty(), "it draws nothing");
        assert_eq!(decoder.band_layout(1), Some(reduce_extrapolate));
    }

    let first = testdata("shadow-progressive-first.bin");
    let bare = [&first[..12], &first[22..]].concat();
    let tile = bare.windows(2).position(|w| w == [0xC5, 0xCC]).unwrap();
    let mut builds = bare.clone();
    builds[tile + 13] |= 1;
    let mut saw_all = ProgressiveDecoder::new();
    saw_all.decode_bitmap(1, 0, 320, 200, &first).unwrap();
    assert!(saw_all.last_reads().nothing());
    let layout = saw_all.band_layout(1).expect("the CONTEXT's");
    let mut saw_frame = ProgressiveDecoder::new();
    saw_frame
        .decode_bitmap(1, 0, 320, 200, &context_stream(layout))
        .unwrap();
    for (stream, reads) in [
        (
            &bare,
            StreamReads {
                context: true,
                tiles: false,
            },
        ),
        (
            &builds,
            StreamReads {
                context: true,
                tiles: true,
            },
        ),
    ] {
        let all = saw_all.decode_bitmap(1, 0, 320, 200, stream).unwrap();
        let alone = saw_frame.decode_bitmap(1, 0, 320, 200, stream).unwrap();
        assert_eq!(saw_all.last_reads(), reads);
        assert_eq!(saw_frame.last_reads(), reads);
        assert_eq!(all.len(), 20);
        assert_eq!(alone.len(), 20);
        for (a, b) in all.iter().zip(&alone) {
            assert_eq!((a.x_idx, a.y_idx), (b.x_idx, b.y_idx));
            assert_eq!(a.pixels, b.pixels, "tile ({}, {})", a.x_idx, a.y_idx);
            assert_eq!(a.update_rectangles, b.update_rectangles);
        }
    }
    // Without it, the frame has no band layout to decode with.
    assert!(
        ProgressiveDecoder::new()
            .decode_bitmap(1, 0, 320, 200, &bare)
            .is_err()
    );
}
