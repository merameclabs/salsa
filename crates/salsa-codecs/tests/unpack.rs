//! The packed display stream's decoder against the encoder the edge packs with: every message
//! of a stream flushed at each one comes back as it went in, whatever it held and however it
//! was packed, and a stream that isn't one is refused without a panic.

use std::io::Write as _;

use salsa_codecs::unpack::{MAX_WINDOW, Unpack};

/// A `Packed`'s most: channel 16's reassembly limit, which the display worker passes.
const MAX_MESSAGE: usize = 1024 * 1024;

/// The edge's side (`salsa-edge`'s `pack.rs`): one zstd frame, flushed at each message.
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
