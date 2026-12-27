//! The display stream's zstd, unpacked a message at a time (`crates/salsa-proto/README.md` §6b,
//! `Packed`): one zstd frame for the attachment, flushed at each message, so each `Packed`
//! carries whole blocks and gives one whole message.
//!
//! The display worker ran a JavaScript decoder here. Its first messages ran as cold code, and it
//! moved its whole window at every message: a full-screen update that came as 260 tiles cost
//! more to unpack than to decode. This one keeps the stream's last window in front of what it
//! writes and moves it once per window written.
//!
//! What it reads is RFC 8878's format, for the frames the edge makes: a window descriptor, no
//! dictionary. The edge is trusted, but what it packed came from a target: every length is
//! checked, a block gives at most [`BLOCK_MAX`] bytes, a message at most what the caller allows,
//! and an error leaves the stream of no use.

use crate::codec::CodecError;

/// A zstd frame's first four bytes, little-endian.
const MAGIC: usize = 0xFD2F_B528;

/// The most a block holds, and the most it gives.
const BLOCK_MAX: usize = 1 << 17;

/// The largest window a stream may state: 2 MiB (the edge's is 256 KiB, and 2 MiB for a client
/// that unpacks many messages from one `Packed`).
pub const MAX_WINDOW: usize = 1 << 21;

/// The longest Huffman code, in bits.
const HUFF_LOG_MAX: u32 = 11;

/// The largest offset code: its offsets are far past [`MAX_WINDOW`] already.
const OFFSET_CODE_MAX: u32 = 24;

type Res<T> = Result<T, CodecError>;

fn bad(what: &'static str) -> CodecError {
    CodecError(what.to_owned())
}

/// The predefined distributions (RFC 8878, 3.1.1.3.2.2): literal lengths, offsets, match lengths.
const LL_DEFAULT: [i16; 36] = [
    4, 3, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 3, 2, 1, 1, 1, 1, 1,
    -1, -1, -1, -1,
];
const OF_DEFAULT: [i16; 29] = [
    1, 1, 1, 1, 1, 1, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1,
];
const ML_DEFAULT: [i16; 53] = [
    1, 4, 3, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1, -1, -1,
];

/// A literal length code's base and extra bits.
const LL_CODES: [(u32, u32); 36] = [
    (0, 0),
    (1, 0),
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 0),
    (7, 0),
    (8, 0),
    (9, 0),
    (10, 0),
    (11, 0),
    (12, 0),
    (13, 0),
    (14, 0),
    (15, 0),
    (16, 1),
    (18, 1),
    (20, 1),
    (22, 1),
    (24, 2),
    (28, 2),
    (32, 3),
    (40, 3),
    (48, 4),
    (64, 6),
    (128, 7),
    (256, 8),
    (512, 9),
    (1024, 10),
    (2048, 11),
    (4096, 12),
    (8192, 13),
    (16384, 14),
    (32768, 15),
    (65536, 16),
];

/// A match length code's base and extra bits, from code 32: below it the length is the code
/// and 3.
const ML_CODES: [(u32, u32); 21] = [
    (35, 1),
    (37, 1),
    (39, 1),
    (41, 1),
    (43, 2),
    (47, 2),
    (51, 3),
    (59, 3),
    (67, 4),
    (83, 4),
    (99, 5),
    (131, 7),
    (259, 8),
    (515, 9),
    (1027, 10),
    (2051, 11),
    (4099, 12),
    (8195, 13),
    (16387, 14),
    (32771, 15),
    (65539, 16),
];

/// Bytes read forwards.
struct In<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> In<'a> {
    fn take(&mut self, n: usize) -> Res<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|end| *end <= self.data.len());
        let end = end.ok_or_else(|| bad("a zstd stream cut short"))?;
        let bytes = &self.data[self.pos..end];
        self.pos = end;
        Ok(bytes)
    }

    fn byte(&mut self) -> Res<usize> {
        Ok(usize::from(self.take(1)?[0]))
    }

    /// `n` bytes, 1–4, as a little-endian number.
    fn le(&mut self, n: usize) -> Res<usize> {
        let bytes = self.take(n)?;
        Ok(bytes
            .iter()
            .rev()
            .fold(0, |v, b| (v << 8) | usize::from(*b)))
    }

    fn rest(&mut self) -> &'a [u8] {
        let bytes = &self.data[self.pos..];
        self.pos = self.data.len();
        bytes
    }
}

/// `data`'s bits from `bit` up, 57 of them at least, low bit first; zeros past its end.
fn bits_at(data: &[u8], bit: usize) -> u64 {
    let byte = bit >> 3;
    let word = match data.get(byte..byte + 8) {
        Some(bytes) => {
            let mut word = [0; 8];
            word.copy_from_slice(bytes);
            u64::from_le_bytes(word)
        }
        None => data
            .get(byte..)
            .unwrap_or_default()
            .iter()
            .rev()
            .fold(0, |v, b| (v << 8) | u64::from(*b)),
    };
    word >> (bit & 7)
}

/// A stream read from its end (RFC 8878, 4.1): its last byte's highest set bit marks the end,
/// and each read takes the bits under the last. `bit` is how many are left; a read past the
/// start gives zeros there and leaves it negative.
struct Back<'a> {
    data: &'a [u8],
    bit: isize,
}

impl<'a> Back<'a> {
    fn new(data: &'a [u8]) -> Res<Self> {
        let last = data.last().copied().unwrap_or(0);
        if last == 0 || data.len() > BLOCK_MAX {
            return Err(bad("a zstd bitstream without its end mark"));
        }
        // Within `isize`: the stream is a block's at most.
        let bit = (data.len() * 8) as isize - 1 - last.leading_zeros() as isize;
        Ok(Self { data, bit })
    }

    /// The next `n` bits, at most 32, without taking them.
    fn peek(&self, n: u32) -> u32 {
        let at = self.bit - n as isize;
        let bits = if at >= 0 {
            bits_at(self.data, at as usize)
        } else if at > -64 {
            bits_at(self.data, 0) << -at
        } else {
            0
        };
        (bits & ((1 << n) - 1)) as u32
    }

    fn read(&mut self, n: u32) -> u32 {
        let bits = self.peek(n);
        self.bit -= n as isize;
        bits
    }
}

/// An FSE decoding table: for each state its symbol, the bits its next state reads and that
/// state's base, as `symbol | bits << 8 | base << 16`.
struct Fse {
    log: u32,
    table: Vec<u32>,
}

impl Fse {
    /// The table of a distribution: `counts[s]` is symbol `s`'s share of `1 << log` states, or -1
    /// for a symbol with one state, placed last.
    fn build(counts: &[i16], log: u32) -> Res<Self> {
        let size = 1usize << log;
        let mut symbols = vec![0u8; size];
        let mut next = [0u32; 256];
        let mut high = size;
        for (s, &count) in counts.iter().enumerate() {
            if count == -1 {
                high -= 1;
                symbols[high] = s as u8;
                next[s] = 1;
            }
        }
        let step = (size >> 1) + (size >> 3) + 3;
        let mut pos = 0;
        for (s, &count) in counts.iter().enumerate() {
            if count <= 0 {
                continue;
            }
            next[s] = count as u32;
            for _ in 0..count {
                symbols[pos] = s as u8;
                loop {
                    pos = (pos + step) & (size - 1);
                    if pos < high {
                        break;
                    }
                }
            }
        }
        if pos != 0 {
            return Err(bad("a zstd table that doesn't fill its states"));
        }
        let table = symbols
            .iter()
            .map(|&s| {
                let state = next[usize::from(s)];
                next[usize::from(s)] += 1;
                let bits = log - (31 - state.leading_zeros());
                let base = (state << bits) - size as u32;
                u32::from(s) | (bits << 8) | (base << 16)
            })
            .collect();
        Ok(Self { log, table })
    }

    /// The table that gives `symbol` and reads nothing.
    fn one(symbol: usize) -> Self {
        Self {
            log: 0,
            table: vec![symbol as u32],
        }
    }

    /// A table description (RFC 8878, 4.1.1) at the start of `data`, of at most `symbols`
    /// symbols: the table, and the bytes its description takes.
    fn read(data: &[u8], log_max: u32, symbols: usize) -> Res<(Self, usize)> {
        let mut bit = 4;
        let log = (bits_at(data, 0) & 15) as u32 + 5;
        if log > log_max {
            return Err(bad("a zstd table larger than its kind allows"));
        }
        let mut counts = [0i16; 256];
        let mut n = 0;
        let mut left = 1i32 << log;
        while left > 0 && n < symbols {
            let bits = 32 - (left + 1).leading_zeros();
            let mut value = (bits_at(data, bit) & ((1 << bits) - 1)) as i32;
            bit += bits as usize;
            let lower = (1 << (bits - 1)) - 1;
            let threshold = (1 << bits) - 1 - (left + 1);
            if value & lower < threshold {
                bit -= 1;
                value &= lower;
            } else if value > lower {
                value -= threshold;
            }
            let count = value - 1;
            left -= count.abs();
            counts[n] = count as i16;
            n += 1;
            if count == 0 {
                loop {
                    let zeros = (bits_at(data, bit) & 3) as usize;
                    bit += 2;
                    n += zeros;
                    if zeros != 3 {
                        break;
                    }
                }
            }
        }
        let used = bit.div_ceil(8);
        if left != 0 || n > symbols || used > data.len() {
            return Err(bad("a zstd table whose description is wrong"));
        }
        Ok((Self::build(&counts[..n], log)?, used))
    }

    fn symbol(&self, state: u32) -> u32 {
        self.table[state as usize] & 0xFF
    }

    fn next(&self, state: u32, from: &mut Back<'_>) -> u32 {
        let entry = self.table[state as usize];
        (entry >> 16) + from.read((entry >> 8) & 0xFF)
    }
}

/// A sequence table for a block, by its mode: predefined, one symbol, described, or the last
/// block's again.
fn sequence_table(
    table: &mut Option<Fse>,
    mode: usize,
    from: &mut In<'_>,
    default: &[i16],
    default_log: u32,
    log_max: u32,
) -> Res<()> {
    // One more than the largest code of its kind.
    let symbols = if default.len() == OF_DEFAULT.len() {
        OFFSET_CODE_MAX as usize + 1
    } else {
        default.len()
    };
    match mode {
        0 => *table = Some(Fse::build(default, default_log)?),
        1 => {
            let symbol = from.byte()?;
            if symbol >= symbols {
                return Err(bad("a zstd sequence code out of range"));
            }
            *table = Some(Fse::one(symbol));
        }
        2 => {
            let (read, used) = Fse::read(&from.data[from.pos..], log_max, symbols)?;
            from.pos += used;
            *table = Some(read);
        }
        _ => {}
    }
    Ok(())
}

/// A Huffman decoding table: for each `log` bits its symbol and its code's length, as
/// `symbol | length << 8`.
struct Huffman {
    log: u32,
    table: Vec<u16>,
}

impl Huffman {
    /// A tree description (RFC 8878, 4.2.1) at the start of `data`: the table, and the bytes
    /// its description takes.
    fn read(data: &[u8]) -> Res<(Self, usize)> {
        let mut from = In { data, pos: 0 };
        let header = from.byte()?;
        let mut weights = [0u8; 256];
        let mut n = 0;
        if header < 128 {
            // FSE-coded, by two states in turn, to the stream's end.
            let coded = from.take(header)?;
            let (fse, used) = Fse::read(coded, 6, 12)?;
            let mut stream = Back::new(&coded[used..])?;
            let mut states = [stream.read(fse.log), stream.read(fse.log)];
            let mut turn = 0;
            loop {
                if n >= 254 {
                    return Err(bad("a zstd Huffman tree of too many weights"));
                }
                weights[n] = fse.symbol(states[turn]) as u8;
                n += 1;
                states[turn] = fse.next(states[turn], &mut stream);
                turn ^= 1;
                if stream.bit < 0 {
                    weights[n] = fse.symbol(states[turn]) as u8;
                    n += 1;
                    break;
                }
            }
        } else {
            n = header - 127;
            let direct = from.take(n.div_ceil(2))?;
            for (i, weight) in weights[..n].iter_mut().enumerate() {
                *weight = (direct[i / 2] >> (4 - 4 * (i & 1))) & 15;
            }
        }
        // The last weight is what fills the table.
        let mut sum = 0u32;
        for &weight in &weights[..n] {
            if u32::from(weight) > HUFF_LOG_MAX {
                return Err(bad("a zstd Huffman weight out of range"));
            }
            if weight > 0 {
                sum += 1 << (weight - 1);
            }
        }
        let log = 32 - sum.leading_zeros();
        if sum == 0 || log > HUFF_LOG_MAX {
            return Err(bad("a zstd Huffman tree out of range"));
        }
        let rest = (1u32 << log) - sum;
        if !rest.is_power_of_two() {
            return Err(bad("a zstd Huffman tree that doesn't fill its table"));
        }
        weights[n] = rest.trailing_zeros() as u8 + 1;
        n += 1;
        // The longest codes first, and each length's symbols in order.
        let mut table = vec![0u16; 1 << log];
        let mut pos = 0;
        for weight in 1..=log {
            let run = 1usize << (weight - 1);
            let entry = ((log + 1 - weight) << 8) as u16;
            for (symbol, _) in weights[..n]
                .iter()
                .enumerate()
                .filter(|(_, w)| u32::from(**w) == weight)
            {
                table[pos..pos + run].fill(entry | symbol as u16);
                pos += run;
            }
        }
        Ok((Self { log, table }, from.pos))
    }

    /// One stream's symbols, which fill `out` and leave no bit over.
    fn stream(&self, data: &[u8], out: &mut [u8]) -> Res<()> {
        let mut stream = Back::new(data)?;
        for byte in out {
            let entry = self.table[stream.peek(self.log) as usize];
            *byte = entry as u8;
            stream.bit -= isize::from((entry >> 8) as u8);
        }
        if stream.bit != 0 {
            return Err(bad("a zstd Huffman stream of another length"));
        }
        Ok(())
    }
}

/// One attachment's stream.
#[derive(Default)]
pub struct Unpack {
    /// The stream's last bytes, the window's at least once it has given that many, and then the
    /// message being unpacked.
    out: Vec<u8>,
    /// The window the frame's header states; 0 before it.
    window: usize,
    /// The frame's last block has come, and its checksum is to follow it.
    ended: bool,
    checksum: bool,
    /// The last three offsets (RFC 8878, 3.1.1.5).
    offsets: [usize; 3],
    huffman: Option<Huffman>,
    literal_lengths: Option<Fse>,
    match_offsets: Option<Fse>,
    match_lengths: Option<Fse>,
    /// A block's literals, when they aren't its own bytes.
    literals: Vec<u8>,
}

impl Unpack {
    pub fn new() -> Self {
        Self::default()
    }

    /// The message a `Packed`'s `data` carries: the stream's next blocks, whole, which give at
    /// least one byte and at most `max`.
    pub fn unpack(&mut self, data: &[u8], max: usize) -> Res<Vec<u8>> {
        // The window moves to the front once as much again has come after it.
        if self.window > 0 && self.out.len() >= 2 * self.window {
            let from = self.out.len() - self.window;
            self.out.copy_within(from.., 0);
            self.out.truncate(self.window);
        }
        let start = self.out.len();
        let mut from = In { data, pos: 0 };
        if self.window == 0 {
            self.header(&mut from)?;
        }
        while from.pos < data.len() {
            if self.ended {
                return Err(bad("a zstd stream that goes on past its end"));
            }
            self.next_block(&mut from)?;
            if self.out.len() - start > max {
                return Err(bad("a Packed message over its size"));
            }
        }
        if self.out.len() == start {
            return Err(bad("a Packed message that isn't a whole message"));
        }
        Ok(self.out[start..].to_vec())
    }

    /// The frame's next block, of any kind, and after its last one the checksum, if it has one.
    fn next_block(&mut self, from: &mut In<'_>) -> Res<()> {
        let header = from.le(3)?;
        let size = header >> 3;
        if size > BLOCK_MAX {
            return Err(bad("a zstd block over its size"));
        }
        match (header >> 1) & 3 {
            0 => self.out.extend_from_slice(from.take(size)?),
            1 => {
                let byte = from.byte()? as u8;
                self.out.resize(self.out.len() + size, byte);
            }
            2 => self.block(from.take(size)?)?,
            _ => return Err(bad("a zstd block of no kind")),
        }
        if header & 1 == 1 {
            self.ended = true;
            if self.checksum {
                from.take(4)?;
            }
        }
        Ok(())
    }

    /// A whole frame's content, where `data` is exactly one frame that states its content's
    /// size, `size`, and gives exactly that: a zstd-raw tile's pixels (README §6b), which the
    /// adapter makes with no window descriptor (a single segment) or with one no larger than
    /// the content (or [`MAX_WINDOW`]). Nothing larger than `size` is ever held.
    pub fn frame(data: &[u8], size: usize) -> Res<Vec<u8>> {
        // One word for every way a frame isn't its tile's: the page draws none of it.
        let other = || bad("a tile that isn't a zstd frame of its pixels");
        let mut frame = Self::new();
        let mut from = In { data, pos: 0 };
        let magic = from.le(4)?;
        let descriptor = from.byte()?;
        let single = descriptor & 0x20 != 0;
        let window = if single { 0 } else { from.byte()? };
        // The content's size, in 1, 2, 4 or 8 bytes (a single segment's alone in 1).
        let stated = match (descriptor >> 6, single) {
            (0, false) => return Err(other()),
            (0, true) => from.byte()?,
            (1, _) => from.le(2)? + 256,
            (2, _) => from.le(4)?,
            _ => from.le(4)? | from.le(4)?.saturating_mul(usize::MAX),
        };
        // A window descriptor's window, at most 1.875 MiB by its exponent; the reserved bit,
        // a dictionary.
        let base = 1usize << (10 + (window >> 3).min(11));
        let window = if single {
            size
        } else {
            base + base / 8 * (window & 7)
        };
        if magic != MAGIC
            || descriptor & 0x0B != 0
            || stated != size
            || window > size.max(MAX_WINDOW)
        {
            return Err(other());
        }
        // A match reaches back no further than the content so far, whatever the window.
        frame.window = window.max(1);
        frame.checksum = descriptor & 4 != 0;
        frame.offsets = [1, 4, 8];
        frame.out.reserve_exact(size);
        while !frame.ended && frame.out.len() <= size {
            frame.next_block(&mut from)?;
        }
        if !frame.ended || from.pos != data.len() || frame.out.len() != size {
            return Err(other());
        }
        Ok(frame.out)
    }

    /// The frame's header: a window descriptor, no dictionary.
    fn header(&mut self, from: &mut In<'_>) -> Res<()> {
        if from.le(4)? != MAGIC {
            return Err(bad("a stream that doesn't start with a zstd frame"));
        }
        let descriptor = from.byte()?;
        // Single segment, the reserved bit, a dictionary.
        if descriptor & 0x2B != 0 {
            return Err(bad("a zstd frame of another kind"));
        }
        let window = from.byte()?;
        if window >> 3 > 11 {
            return Err(bad("a zstd window over its size"));
        }
        let base = 1usize << (10 + (window >> 3));
        self.window = base + base / 8 * (window & 7);
        if self.window > MAX_WINDOW {
            return Err(bad("a zstd window over its size"));
        }
        // The content's size, which a stream doesn't state.
        from.take([0, 2, 4, 8][descriptor >> 6])?;
        self.checksum = descriptor & 4 != 0;
        self.offsets = [1, 4, 8];
        Ok(())
    }

    /// A compressed block (RFC 8878, 3.1.1.3): its literals, then the sequences that place
    /// them among matches.
    fn block(&mut self, block: &[u8]) -> Res<()> {
        let begun = self.out.len();
        let mut from = In {
            data: block,
            pos: 0,
        };
        let first = from.byte()?;
        let format = (first >> 2) & 3;
        let literals: &[u8] = if first & 3 < 2 {
            // Raw, or one byte again and again.
            let size = match format {
                1 => (first >> 4) | (from.byte()? << 4),
                3 => (first >> 4) | (from.le(2)? << 4),
                _ => first >> 3,
            };
            if size > BLOCK_MAX {
                return Err(bad("zstd literals over a block's size"));
            }
            if first & 3 == 0 {
                from.take(size)?
            } else {
                let byte = from.byte()? as u8;
                self.literals.clear();
                self.literals.resize(size, byte);
                &self.literals
            }
        } else {
            // Huffman-coded, by a tree of their own or the last one.
            let (more, bits) = [(2, 10), (2, 10), (3, 14), (4, 18)][format];
            let sizes = (first >> 4) as u64 | ((from.le(more.min(3))? as u64) << 4);
            let sizes = if more == 4 {
                sizes | ((from.byte()? as u64) << 28)
            } else {
                sizes
            };
            let size = (sizes & ((1 << bits) - 1)) as usize;
            let coded = (sizes >> bits) as usize & ((1 << bits) - 1);
            if size > BLOCK_MAX {
                return Err(bad("zstd literals over a block's size"));
            }
            let mut coded = from.take(coded)?;
            if first & 3 == 2 {
                let (tree, used) = Huffman::read(coded)?;
                self.huffman = Some(tree);
                coded = &coded[used..];
            }
            let tree = self.huffman.as_ref();
            let tree = tree.ok_or_else(|| bad("zstd literals without a tree"))?;
            self.literals.clear();
            self.literals.resize(size, 0);
            if format == 0 {
                tree.stream(coded, &mut self.literals)?;
            } else {
                // Four streams: the first three's sizes, then each a quarter of the literals.
                let mut streams = In {
                    data: coded,
                    pos: 0,
                };
                let lengths = [streams.le(2)?, streams.le(2)?, streams.le(2)?];
                let quarter = size.div_ceil(4);
                if size < 3 * quarter {
                    return Err(bad("zstd literals too few for four streams"));
                }
                let mut out = self.literals.as_mut_slice();
                for length in lengths {
                    let (now, later) = out.split_at_mut(quarter);
                    tree.stream(streams.take(length)?, now)?;
                    out = later;
                }
                tree.stream(streams.rest(), out)?;
            }
            &self.literals
        };

        let count = match from.byte()? {
            first @ 0..128 => first,
            first @ 128..255 => ((first - 128) << 8) | from.byte()?,
            _ => from.le(2)? + 0x7F00,
        };
        if count == 0 {
            if from.pos != block.len() {
                return Err(bad("a zstd block with bytes left over"));
            }
            self.out.extend_from_slice(literals);
            return Ok(());
        }
        let modes = from.byte()?;
        if modes & 3 != 0 {
            return Err(bad("a zstd block's reserved bits"));
        }
        sequence_table(
            &mut self.literal_lengths,
            modes >> 6,
            &mut from,
            &LL_DEFAULT,
            6,
            9,
        )?;
        sequence_table(
            &mut self.match_offsets,
            (modes >> 4) & 3,
            &mut from,
            &OF_DEFAULT,
            5,
            8,
        )?;
        sequence_table(
            &mut self.match_lengths,
            (modes >> 2) & 3,
            &mut from,
            &ML_DEFAULT,
            6,
            9,
        )?;
        let (Some(ll), Some(of), Some(ml)) = (
            &self.literal_lengths,
            &self.match_offsets,
            &self.match_lengths,
        ) else {
            return Err(bad("a zstd block that repeats a table it never had"));
        };
        let mut stream = Back::new(from.rest())?;
        let mut ll_state = stream.read(ll.log);
        let mut of_state = stream.read(of.log);
        let mut ml_state = stream.read(ml.log);
        let mut used = 0;
        for left in (0..count).rev() {
            let of_code = of.symbol(of_state);
            let ml_code = ml.symbol(ml_state) as usize;
            let (ll_base, ll_bits) = LL_CODES[ll.symbol(ll_state) as usize];
            if of_code > OFFSET_CODE_MAX {
                return Err(bad("a zstd offset out of range"));
            }
            let offset = (1usize << of_code) + stream.read(of_code) as usize;
            let match_length = match ml_code.checked_sub(32) {
                None => ml_code + 3,
                Some(long) => {
                    let (base, bits) = ML_CODES[long];
                    (base + stream.read(bits)) as usize
                }
            };
            let literal_length = (ll_base + stream.read(ll_bits)) as usize;
            if left > 0 {
                ll_state = ll.next(ll_state, &mut stream);
                ml_state = ml.next(ml_state, &mut stream);
                of_state = of.next(of_state, &mut stream);
            }
            if stream.bit < 0 {
                return Err(bad("zstd sequences cut short"));
            }

            // The offset: a new one, or one of the last three (which shift by one when no
            // literal comes before the match).
            let offsets = &mut self.offsets;
            let offset = if offset > 3 {
                *offsets = [offset - 3, offsets[0], offsets[1]];
                offset - 3
            } else {
                match offset - 1 + usize::from(literal_length == 0) {
                    0 => offsets[0],
                    1 => {
                        offsets.swap(0, 1);
                        offsets[0]
                    }
                    which => {
                        let offset = if which == 2 {
                            offsets[2]
                        } else {
                            offsets[0] - 1
                        };
                        *offsets = [offset, offsets[0], offsets[1]];
                        offset
                    }
                }
            };

            let end = used + literal_length;
            let Some(run) = literals.get(used..end) else {
                return Err(bad("zstd sequences with more literals than the block's"));
            };
            self.out.extend_from_slice(run);
            used = end;
            if offset == 0 || offset > self.out.len().min(self.window) {
                return Err(bad("a zstd match from before the window"));
            }
            if self.out.len() - begun + match_length > BLOCK_MAX {
                return Err(bad("a zstd block that gives more than a block"));
            }
            // A match may run into itself: what it has written is its source too.
            let source = self.out.len() - offset;
            let mut left = match_length;
            while left > 0 {
                let n = left.min(self.out.len() - source);
                self.out.extend_from_within(source..source + n);
                left -= n;
            }
        }
        if stream.bit != 0 {
            return Err(bad("zstd sequences with bits left over"));
        }
        self.out.extend_from_slice(&literals[used..]);
        if self.out.len() - begun > BLOCK_MAX {
            return Err(bad("a zstd block that gives more than a block"));
        }
        Ok(())
    }
}

/// A `Screen`'s picture (README §6c): the `width` × `height` surface, rows top to bottom, each
/// pixel R, G, B, A, from its tiles. `tiles` is each one's x, y, width, height and how many of
/// `data`'s bytes are its zstd frame, in `data`'s order. Every tile is inside the surface and
/// gives exactly its rect's pixels, and `data` is exactly the tiles' frames, or it is an error:
/// nothing is drawn of a picture that isn't whole. What no tile covers stays zero.
pub fn screen(width: usize, height: usize, tiles: &[u32], data: &[u8]) -> Res<Vec<u8>> {
    let other = || bad("a screen that isn't its tiles");
    let (fives, rest) = tiles.as_chunks::<5>();
    if !rest.is_empty() || width == 0 || height == 0 || width > SIDE_MAX || height > SIDE_MAX {
        return Err(other());
    }
    let mut out = vec![0u8; width * height * 4];
    let mut from = In { data, pos: 0 };
    for tile in fives {
        let [x, y, w, h, bytes] = tile.map(|v| v as usize);
        if w == 0 || h == 0 || x + w > width || y + h > height {
            return Err(other());
        }
        let pixels = Unpack::frame(from.take(bytes)?, w * h * 4)?;
        for (row, line) in pixels.chunks_exact(w * 4).enumerate() {
            let at = ((y + row) * width + x) * 4;
            out[at..at + w * 4].copy_from_slice(line);
        }
    }
    if from.pos != data.len() {
        return Err(other());
    }
    Ok(out)
}

/// The largest side of a surface (README §6b).
const SIDE_MAX: usize = 8192;
