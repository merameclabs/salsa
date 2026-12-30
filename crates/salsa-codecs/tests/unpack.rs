//! The packed display stream's decoder against the encoder the edge packs with: every message
//! of a stream flushed at each one comes back as it went in, whatever it held and however it
//! was packed, and a stream that isn't one is refused without a panic.

use std::io::Write as _;

use salsa_codecs::unpack::{MAX_WINDOW, Unpack};

/// A `Packed`'s most: channel 16's reassembly limit, which the display worker passes.
const MAX_MESSAGE: usize = 1024 * 1024;

/// The edge's side (`salsa-session`'s `pack.rs`): one zstd frame, flushed at each message.
struct Packer(zstd::stream::write::Encoder<'static, Vec<u8>>);

impl Packer {
    fn new(level: i32, window_log: u32) -> Self {
        let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), level).unwrap();
        encoder.window_log(window_log).unwrap();
        encoder.include_checksum(false).unwrap();
        Self(encoder)
    }

    /// The edge's own: level 3, a 256 KiB window.
    fn edge() -> Self {
        Self::new(3, 18)
    }

    fn pack(&mut self, message: &[u8]) -> Vec<u8> {
        self.0.write_all(message).unwrap();
        self.0.flush().unwrap();
        std::mem::take(self.0.get_mut())
    }
}

/// The same numbers every run.
struct Random(u32);

impl Random {
    fn next(&mut self) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as usize
    }
}

/// A message of `kind`, about `size` bytes: what makes zstd use each of its block kinds, its
/// literal kinds and its tables.
fn message(kind: &str, size: usize, random: &mut Random, before: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0u8; size];
    match kind {
        // Raw blocks.
        "noise" => out.fill_with(|| random.next() as u8),
        // RLE blocks.
        "flat" => out.fill((size & 1) as u8 * 7),
        // Huffman literals, few matches.
        "skewed" => out.fill_with(|| match random.next() % 100 {
            0..60 => 0,
            60..80 => 1,
            80..90 => (random.next() & 7) as u8,
            _ => random.next() as u8,
        }),
        // Long matches, some that run into themselves, and long literal runs.
        "runs" => {
            let mut at = 0;
            while at < size {
                let run = (1 + random.next() % 300).min(size - at);
                let byte = random.next() as u8;
                out[at..at + run].fill(byte);
                at += run;
                if random.next().is_multiple_of(3) && at > 2000 {
                    let from = random.next() % (at - 1000);
                    let run = (random.next() % 900).min(size - at);
                    out.copy_within(from..from + run, at);
                    at += run;
                }
            }
        }
        // Words: short matches at many offsets, the repeated offsets among them.
        "words" => {
            const WORDS: [&[u8]; 8] = [
                b"salsa",
                b"frame ",
                b"the ",
                b"window",
                b" of ",
                b"planar\n",
                b"0123456789",
                b"aaaaaaaaaaaaaaaa",
            ];
            let mut at = 0;
            while at < size {
                let word = WORDS[random.next() % WORDS.len()];
                let n = word.len().min(size - at);
                out[at..at + n].copy_from_slice(&word[..n]);
                at += n;
                if random.next().is_multiple_of(50) && at < size {
                    out[at] = random.next() as u8;
                    at += 1;
                }
            }
        }
        // A desktop's tiles: mostly what an earlier message held, some of it changed.
        _ => {
            out.fill_with(|| {
                if random.next().is_multiple_of(6) {
                    random.next() as u8
                } else {
                    0
                }
            });
            if let Some(earlier) = before.len().checked_sub(1 + random.next() % 8) {
                let n = before[earlier].len().min(size) / 2;
                out[..n].copy_from_slice(&before[earlier][..n]);
            }
        }
    }
    out
}

const KINDS: [&str; 6] = ["noise", "flat", "skewed", "runs", "words", "tiles"];

fn stream(kind: &str, sizes: std::ops::Range<usize>, count: usize, seed: u32) -> Vec<Vec<u8>> {
    let mut random = Random(seed);
    let mut messages = Vec::new();
    for _ in 0..count {
        let size = sizes.start + random.next() % (sizes.end - sizes.start);
        let next = message(kind, size, &mut random, &messages);
        messages.push(next);
    }
    messages
}

#[test]
fn every_message_of_a_stream_comes_back_however_it_was_packed() {
    // The edge's settings first, then what another server could choose: a level with other
    // strategies and tables, the smallest window and the largest.
    for (level, window_log) in [(3, 18), (1, 18), (-5, 18), (9, 20), (19, 18), (3, 10)] {
        for (seed, kind) in KINDS.iter().enumerate() {
            // Small messages (a tile's), ones of a few blocks, and one byte.
            for sizes in [1..40, 200..30_000, 100_000..500_000] {
                let count = if sizes.start >= 100_000 { 5 } else { 60 };
                let messages = stream(kind, sizes.clone(), count, 1 + seed as u32);
                let mut packer = Packer::new(level, window_log);
                let mut unpack = Unpack::new();
                for (i, message) in messages.iter().enumerate() {
                    let packed = packer.pack(message);
                    let unpacked = unpack.unpack(&packed, MAX_MESSAGE);
                    assert!(
                        unpacked.as_ref() == Ok(message),
                        "{kind} of {sizes:?} at level {level}, window 2^{window_log}: message {i} \
                         of {} bytes came back as {:?}",
                        message.len(),
                        unpacked.map(|m| m.len()),
                    );
                }
            }
        }
    }
}

#[test]
fn a_stream_far_longer_than_its_window_keeps_unpacking() {
    // 1,500 tiles, 6 MB: the window moves to the front of the decoder's memory two dozen times.
    let mut packer = Packer::edge();
    let mut unpack = Unpack::new();
    for message in stream("tiles", 3000..5000, 1500, 9) {
        assert_eq!(
            unpack.unpack(&packer.pack(&message), MAX_MESSAGE),
            Ok(message)
        );
    }
}

#[test]
fn a_spoiled_stream_is_refused_or_gives_other_bytes_and_never_panics() {
    let mut random = Random(77);
    let mut refused = 0;
    for kind in KINDS {
        let messages = stream(kind, 200..20_000, 30, 3);
        let mut packer = Packer::edge();
        let packed: Vec<Vec<u8>> = messages.iter().map(|m| packer.pack(m)).collect();
        for round in 0..400 {
            let spoiled = random.next() % packed.len();
            let mut unpack = Unpack::new();
            for (i, data) in packed.iter().enumerate() {
                let mut data = data.clone();
                if i == spoiled {
                    // Cut short, a bit turned, or a bit turned and a byte replaced.
                    if round % 3 == 0 {
                        data.truncate(random.next() % data.len());
                    } else {
                        let at = random.next() % data.len();
                        data[at] ^= 1 << (random.next() % 8);
                    }
                    if round % 3 == 2 {
                        let at = random.next() % data.len();
                        data[at] = random.next() as u8;
                    }
                }
                match unpack.unpack(&data, MAX_MESSAGE) {
                    Ok(message) => assert!((1..=MAX_MESSAGE).contains(&message.len())),
                    Err(_) => {
                        assert!(
                            i >= spoiled,
                            "{kind}: message {i} refused before the change"
                        );
                        refused += 1;
                        break;
                    }
                }
            }
        }
    }
    // Most changes break the stream's structure; one inside a raw block's bytes doesn't.
    assert!(refused > 1200, "{refused} of 2400 spoiled streams refused");
}

#[test]
fn a_message_over_its_size_a_cut_block_and_a_frame_of_another_kind_are_refused() {
    let refused = |unpack: &mut Unpack, data: &[u8], max: usize| {
        unpack.unpack(data, max).expect_err("refused").to_string()
    };

    // Zeros pack to a few bytes: the limit is on what comes out, at each block.
    let mut packer = Packer::edge();
    let mut unpack = Unpack::new();
    let first = packer.pack(&[1; 100]);
    assert_eq!(unpack.unpack(&first, 100), Ok(vec![1; 100]));
    let zeros = packer.pack(&vec![0; 4 * MAX_MESSAGE]);
    assert!(zeros.len() < 1000, "{} bytes", zeros.len());
    assert_eq!(
        refused(&mut unpack, &zeros, MAX_MESSAGE),
        "a Packed message over its size"
    );
    let mut unpack = Unpack::new();
    assert_eq!(
        refused(&mut unpack, &first, 99),
        "a Packed message over its size"
    );

    // A Packed that stops inside a block, or holds no block at all.
    let mut packer = Packer::edge();
    let whole = packer.pack(&stream("words", 5000..5001, 1, 5)[0]);
    for cut in [0, 3, 6, 8, whole.len() - 1] {
        let mut unpack = Unpack::new();
        assert!(unpack.unpack(&whole[..cut], MAX_MESSAGE).is_err(), "{cut}");
    }

    // A window over the most (2 MiB), a single-segment frame (a whole frame with its size), a dictionary's
    // frame, and what isn't zstd.
    let largest = MAX_WINDOW.ilog2();
    let wide = Packer::new(3, largest + 1).pack(&[2; 100]);
    assert_eq!(
        refused(&mut Unpack::new(), &wide, MAX_MESSAGE),
        "a zstd window over its size"
    );
    assert!(
        Unpack::new()
            .unpack(&Packer::new(3, largest).pack(&[2; 100]), MAX_MESSAGE)
            .is_ok()
    );
    let single = zstd::bulk::compress(b"abc", 3).unwrap();
    assert_eq!(
        refused(&mut Unpack::new(), &single, MAX_MESSAGE),
        "a zstd frame of another kind"
    );
    let mut dictionary = first.clone();
    dictionary[4] |= 1;
    assert_eq!(
        refused(&mut Unpack::new(), &dictionary, MAX_MESSAGE),
        "a zstd frame of another kind"
    );
    assert_eq!(
        refused(&mut Unpack::new(), &[1, 2, 3, 4, 5, 6, 7, 8], MAX_MESSAGE),
        "a stream that doesn't start with a zstd frame"
    );

    // A finished frame is the stream's end: nothing comes after it.
    let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), 3).unwrap();
    encoder.window_log(18).unwrap();
    encoder.write_all(&[3; 50]).unwrap();
    let ended = encoder.finish().unwrap();
    let mut unpack = Unpack::new();
    assert_eq!(unpack.unpack(&ended, MAX_MESSAGE), Ok(vec![3; 50]));
    assert_eq!(
        refused(&mut unpack, &first, MAX_MESSAGE),
        "a zstd stream that goes on past its end"
    );
}

/// The adapter's side of a zstd-raw tile (`salsa-adapter`'s `translate.rs`): one frame of the
/// tile's pixels, with its content's size.
fn tile_frame(pixels: &[u8], level: i32) -> Vec<u8> {
    let mut zstd = zstd::bulk::Compressor::new(level).unwrap();
    zstd.include_contentsize(true).unwrap();
    zstd.compress(pixels).unwrap()
}

/// A whole frame gives back its content, of every kind and size from a pixel's to a tile's
/// and past a block's, as the bulk compressor makes it (a single segment) and with a window
/// descriptor and a checksum, as the streaming one does.
#[test]
fn a_whole_frame_comes_back_as_it_went_in() {
    let mut random = Random(0x5eed);
    for kind in KINDS {
        for size in [4, 255, 256, 257, 4096, 65_535, 65_536, 262_144, 300_000] {
            let content = message(kind, size, &mut random, &[]);
            for level in [1, 3] {
                let frame = tile_frame(&content, level);
                assert!(
                    Unpack::frame(&frame, size).is_ok_and(|out| out == content),
                    "{kind}, {size} bytes, level {level}"
                );
            }
            // With a window descriptor and a checksum.
            let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), 3).unwrap();
            encoder.set_pledged_src_size(Some(size as u64)).unwrap();
            encoder.include_contentsize(true).unwrap();
            encoder.include_checksum(true).unwrap();
            encoder.write_all(&content).unwrap();
            let frame = encoder.finish().unwrap();
            assert!(
                Unpack::frame(&frame, size).is_ok_and(|out| out == content),
                "{kind}, {size} bytes, streamed"
            );
        }
    }
}

/// A frame of another size than was asked for, one that doesn't say its size, one cut short or
/// with bytes after it, and any spoiled byte: refused, or other bytes of the same length, and
/// never a panic or more than the size asked for.
#[test]
fn a_frame_that_is_not_exactly_its_content_is_refused() {
    let mut random = Random(7);
    const SIZE: usize = 6000;
    let content = message("tiles", SIZE, &mut random, &[]);
    let frame = tile_frame(&content, 1);
    assert!(Unpack::frame(&frame, SIZE).is_ok());
    assert!(Unpack::frame(&frame, SIZE - 1).is_err());
    assert!(Unpack::frame(&frame, SIZE + 1).is_err());
    assert!(Unpack::frame(&frame[..frame.len() - 1], SIZE).is_err());
    assert!(Unpack::frame(&[frame.clone(), vec![0]].concat(), SIZE).is_err());
    assert!(Unpack::frame(&[], 0).is_err());
    // A stream's frame states no size.
    let unsized_frame = Packer::edge().pack(&content);
    assert!(Unpack::frame(&unsized_frame, SIZE).is_err());
    for at in 0..frame.len() {
        for bit in [1u8, 0x80] {
            let mut spoiled = frame.clone();
            spoiled[at] ^= bit;
            if let Ok(out) = Unpack::frame(&spoiled, SIZE) {
                assert_eq!(out.len(), SIZE, "byte {at}");
            }
        }
    }
}

/// A `Screen`'s tiles land where they say, each its rect's pixels, and what no tile covers
/// stays zero; a tile outside the surface, one that isn't its rect's pixels, tiles that aren't
/// fives and data that isn't exactly the tiles' are refused.
#[test]
fn a_screen_is_its_tiles_each_in_its_place() {
    use salsa_codecs::unpack::screen;
    let (width, height) = (6usize, 4usize);
    let pixels = |w: usize, h: usize, v: u8| -> Vec<u8> {
        (0..w * h * 4).map(|i| v.wrapping_add(i as u8)).collect()
    };
    // Left 4 × 4, and the right 2 × 2 of the top.
    let (left, right) = (pixels(4, 4, 10), pixels(2, 2, 200));
    let (a, b) = (tile_frame(&left, 1), tile_frame(&right, 1));
    let tiles = [0, 0, 4, 4, a.len() as u32, 4, 0, 2, 2, b.len() as u32];
    let data = [a.clone(), b.clone()].concat();
    let out = screen(width, height, &tiles, &data).expect("whole");
    assert_eq!(out.len(), width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let got = &out[(y * width + x) * 4..][..4];
            let want: &[u8] = if x < 4 {
                &left[(y * 4 + x) * 4..][..4]
            } else if y < 2 {
                &right[(y * 2 + x - 4) * 4..][..4]
            } else {
                &[0; 4]
            };
            assert_eq!(got, want, "({x}, {y})");
        }
    }
    let with = |change: &dyn Fn(&mut Vec<u32>, &mut Vec<u8>)| {
        let (mut tiles, mut data) = (tiles.to_vec(), data.clone());
        change(&mut tiles, &mut data);
        screen(width, height, &tiles, &data)
    };
    assert!(with(&|t, _| t[5] = 5).is_err(), "outside the surface");
    assert!(
        with(&|t, _| t[7] = 3).is_err(),
        "another rect than its pixels'"
    );
    assert!(with(&|t, _| t[2] = 0).is_err(), "no width");
    assert!(with(&|t, _| t.truncate(9)).is_err(), "not fives");
    assert!(with(&|_, d| d.push(0)).is_err(), "bytes left over");
    assert!(
        with(&|_, d| d.truncate(d.len() - 1)).is_err(),
        "bytes short"
    );
    assert!(screen(0, 4, &tiles, &data).is_err());
    assert!(screen(8193, 4, &tiles, &data).is_err());
}
