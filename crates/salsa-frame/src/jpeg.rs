//! A baseline JPEG encoder for the stills: JFIF, YCbCr 4:2:0, 8-bit, one
//! sequential Huffman scan with ITU-T T.81's example tables (Annex K), quality scaled as the IJG
//! convention does (50 is Annex K's tables as they are).
//!
//! Pure Rust and no dependencies, inside `salsa frame`'s sandbox. It reads only the picture's
//! RGB, which `salsa frame` composed and checked; its output is bounded by the image's size.
//! Written here rather than taken from `jpeg-encoder`, whose forward DCT carries the IJG license,
//! which the workspace's license policy (`deny.toml`) doesn't allow.

/// Annex K.1's luminance quantization table, row by row.
const LUMA_Q: [u16; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, //
    12, 12, 14, 19, 26, 58, 60, 55, //
    14, 13, 16, 24, 40, 57, 69, 56, //
    14, 17, 22, 29, 51, 87, 80, 62, //
    18, 22, 37, 56, 68, 109, 103, 77, //
    24, 35, 55, 64, 81, 104, 113, 92, //
    49, 64, 78, 87, 103, 121, 120, 101, //
    72, 92, 95, 98, 112, 100, 103, 99,
];

/// Annex K.1's chrominance quantization table, row by row.
const CHROMA_Q: [u16; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, //
    18, 21, 26, 66, 99, 99, 99, 99, //
    24, 26, 56, 99, 99, 99, 99, 99, //
    47, 66, 99, 99, 99, 99, 99, 99, //
    99, 99, 99, 99, 99, 99, 99, 99, //
    99, 99, 99, 99, 99, 99, 99, 99, //
    99, 99, 99, 99, 99, 99, 99, 99, //
    99, 99, 99, 99, 99, 99, 99, 99,
];

/// The zigzag order: the row-major index of each zigzag position (Figure A.6).
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// Annex K.3's tables: code counts by length (1–16), then the values.
const DC_LUMA_BITS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const DC_CHROMA_BITS: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
const DC_VALUES: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const AC_LUMA_BITS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7d];
const AC_LUMA_VALUES: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
    0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0,
    0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28,
    0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
    0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
    0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
    0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7,
    0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5,
    0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2,
    0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];
const AC_CHROMA_BITS: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77];
const AC_CHROMA_VALUES: [u8; 162] = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
    0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0,
    0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26,
    0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
    0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
    0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
    0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5,
    0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3,
    0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda,
    0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];

/// A quantization table at `quality` (1–100): the base scaled by 5000 / q below 50, else by
/// 200 − 2q percent, each entry 1–255.
fn scaled(base: &[u16; 64], quality: u8) -> [u8; 64] {
    let q = u32::from(quality.clamp(1, 100));
    let scale = if q < 50 { 5000 / q } else { 200 - 2 * q };
    base.map(|b| ((u32::from(b) * scale + 50) / 100).clamp(1, 255) as u8)
}

/// A Huffman table's codes, by value: (code, length) (Annex C).
struct Huffman {
    codes: [(u16, u8); 256],
}

impl Huffman {
    fn new(bits: &[u8; 16], values: &[u8]) -> Self {
        let mut codes = [(0u16, 0u8); 256];
        let (mut code, mut k) = (0u16, 0usize);
        for (len, &n) in bits.iter().enumerate() {
            for _ in 0..n {
                codes[usize::from(values[k])] = (code, len as u8 + 1);
                code += 1;
                k += 1;
            }
            code <<= 1;
        }
        Self { codes }
    }
}

/// The entropy-coded segment's bits, with a 0 stuffed after each 0xFF byte.
struct Bits {
    out: Vec<u8>,
    acc: u32,
    n: u32,
}

impl Bits {
    fn put(&mut self, value: u16, len: u8) {
        if len == 0 {
            return;
        }
        self.acc = (self.acc << len) | (u32::from(value) & ((1 << len) - 1));
        self.n += u32::from(len);
        while self.n >= 8 {
            self.n -= 8;
            let byte = (self.acc >> self.n) as u8;
            self.out.push(byte);
            if byte == 0xFF {
                self.out.push(0);
            }
        }
        self.acc &= (1 << self.n) - 1;
    }

    fn code(&mut self, table: &Huffman, symbol: u8) {
        let (code, len) = table.codes[usize::from(symbol)];
        self.put(code, len);
    }

    /// Pads the last byte with 1 bits.
    fn finish(&mut self) {
        if self.n > 0 {
            let pad = 8 - self.n as u8;
            self.put((1 << pad) - 1, pad);
        }
    }
}

/// A coefficient's size category and its value bits (F.1.2.1).
fn category(v: i32) -> (u8, u16) {
    let size = 32 - v.unsigned_abs().leading_zeros();
    let bits = if v < 0 { v - 1 } else { v };
    (size as u8, bits as u16 & ((1u32 << size) - 1) as u16)
}

/// The DCT's basis: `c[u][x] = C(u) / 2 · cos((2x + 1) u π / 16)`, C(0) = 1/√2.
fn basis() -> [[f32; 8]; 8] {
    let mut c = [[0f32; 8]; 8];
    for (u, row) in c.iter_mut().enumerate() {
        let cu = if u == 0 {
            std::f32::consts::FRAC_1_SQRT_2
        } else {
            1.0
        };
        for (x, v) in row.iter_mut().enumerate() {
            *v = cu / 2.0 * ((2.0 * x as f32 + 1.0) * u as f32 * std::f32::consts::PI / 16.0).cos();
        }
    }
    c
}

/// One component's encoder state: its tables and its last DC.
struct Component<'a> {
    q: [f32; 64],
    dc: &'a Huffman,
    ac: &'a Huffman,
    last_dc: i32,
}

impl Component<'_> {
    /// DCT, quantization and entropy coding of one 8 × 8 block of level-shifted samples.
    fn block(&mut self, samples: &[f32; 64], c: &[[f32; 8]; 8], bits: &mut Bits) {
        // Rows, then columns.
        let mut rows = [0f32; 64];
        for y in 0..8 {
            for u in 0..8 {
                rows[y * 8 + u] = (0..8).map(|x| c[u][x] * samples[y * 8 + x]).sum();
            }
        }
        let mut q = [0i32; 64];
        for v in 0..8 {
            for u in 0..8 {
                let f: f32 = (0..8).map(|y| c[v][y] * rows[y * 8 + u]).sum();
                q[v * 8 + u] = (f / self.q[v * 8 + u]).round() as i32;
            }
        }
        let diff = q[0] - self.last_dc;
        self.last_dc = q[0];
        let (size, value) = category(diff);
        bits.code(self.dc, size);
        bits.put(value, size);
        let mut run = 0u8;
        for &at in &ZIGZAG[1..] {
            let v = q[at];
            if v == 0 {
                run += 1;
                continue;
            }
            while run >= 16 {
                bits.code(self.ac, 0xF0);
                run -= 16;
            }
            let (size, value) = category(v);
            bits.code(self.ac, (run << 4) | size);
            bits.put(value, size);
            run = 0;
        }
        if run > 0 {
            bits.code(self.ac, 0x00);
        }
    }
}

fn segment(out: &mut Vec<u8>, marker: u8, body: &[u8]) {
    out.extend_from_slice(&[0xFF, marker]);
    out.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(body);
}

/// Encodes `rgb` (`width` × `height`, 3 bytes a pixel, row by row) as a baseline JPEG at
/// `quality`. `None` for an empty image or one whose RGB is the wrong length.
pub fn encode(rgb: &[u8], width: u16, height: u16, quality: u8) -> Option<Vec<u8>> {
    let (w, h) = (usize::from(width), usize::from(height));
    if w == 0 || h == 0 || rgb.len() != w * h * 3 {
        return None;
    }
    let (luma_q, chroma_q) = (scaled(&LUMA_Q, quality), scaled(&CHROMA_Q, quality));
    let mut out = Vec::with_capacity(w * h / 4 + 1024);
    out.extend_from_slice(&[0xFF, 0xD8]);
    // JFIF 1.01, no density, no thumbnail.
    segment(&mut out, 0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    let mut dqt = Vec::with_capacity(130);
    for (id, table) in [(0u8, &luma_q), (1, &chroma_q)] {
        dqt.push(id);
        dqt.extend(ZIGZAG.iter().map(|&at| table[at]));
    }
    segment(&mut out, 0xDB, &dqt);
    let mut sof = vec![8];
    sof.extend_from_slice(&height.to_be_bytes());
    sof.extend_from_slice(&width.to_be_bytes());
    sof.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    segment(&mut out, 0xC0, &sof);
    let mut dht = Vec::new();
    for (class_id, bits, values) in [
        (0x00u8, &DC_LUMA_BITS, &DC_VALUES[..]),
        (0x10, &AC_LUMA_BITS, &AC_LUMA_VALUES[..]),
        (0x01, &DC_CHROMA_BITS, &DC_VALUES[..]),
        (0x11, &AC_CHROMA_BITS, &AC_CHROMA_VALUES[..]),
    ] {
        dht.push(class_id);
        dht.extend_from_slice(bits);
        dht.extend_from_slice(values);
    }
    segment(&mut out, 0xC4, &dht);
    segment(&mut out, 0xDA, &[3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]);

    let tables = [
        Huffman::new(&DC_LUMA_BITS, &DC_VALUES),
        Huffman::new(&AC_LUMA_BITS, &AC_LUMA_VALUES),
        Huffman::new(&DC_CHROMA_BITS, &DC_VALUES),
        Huffman::new(&AC_CHROMA_BITS, &AC_CHROMA_VALUES),
    ];
    let component = |q: &[u8; 64], dc, ac| Component {
        // The DCT above is orthonormal × 8 over 4: F = ¼ C C Σ Σ, so the tables apply as they are.
        q: q.map(f32::from),
        dc,
        ac,
        last_dc: 0,
    };
    let mut y = component(&luma_q, &tables[0], &tables[1]);
    let mut cb = component(&chroma_q, &tables[2], &tables[3]);
    let mut cr = component(&chroma_q, &tables[2], &tables[3]);
    let c = basis();
    let mut bits = Bits { out, acc: 0, n: 0 };
    // Each MCU: 16 × 16 pixels, edges repeated: four Y blocks, then Cb's and Cr's of 2 × 2 means.
    let pixel = |x: usize, y: usize| -> (f32, f32, f32) {
        let i = (y.min(h - 1) * w + x.min(w - 1)) * 3;
        let (r, g, b) = (
            f32::from(rgb[i]),
            f32::from(rgb[i + 1]),
            f32::from(rgb[i + 2]),
        );
        (
            0.299 * r + 0.587 * g + 0.114 * b,
            -0.168_736 * r - 0.331_264 * g + 0.5 * b + 128.0,
            0.5 * r - 0.418_688 * g - 0.081_312 * b + 128.0,
        )
    };
    let mut ys = [0f32; 256];
    let (mut cbs, mut crs) = ([0f32; 256], [0f32; 256]);
    let mut block = [0f32; 64];
    for my in (0..h).step_by(16) {
        for mx in (0..w).step_by(16) {
            for dy in 0..16 {
                for dx in 0..16 {
                    let (l, b, r) = pixel(mx + dx, my + dy);
                    ys[dy * 16 + dx] = l - 128.0;
                    cbs[dy * 16 + dx] = b - 128.0;
                    crs[dy * 16 + dx] = r - 128.0;
                }
            }
            for (bx, by) in [(0, 0), (8, 0), (0, 8), (8, 8)] {
                for r in 0..8 {
                    block[r * 8..r * 8 + 8]
                        .copy_from_slice(&ys[(by + r) * 16 + bx..(by + r) * 16 + bx + 8]);
                }
                y.block(&block, &c, &mut bits);
            }
            for (plane, comp) in [(&cbs, &mut cb), (&crs, &mut cr)] {
                for r in 0..8 {
                    for col in 0..8 {
                        let at = |dy: usize, dx: usize| plane[(2 * r + dy) * 16 + 2 * col + dx];
                        block[r * 8 + col] = (at(0, 0) + at(0, 1) + at(1, 0) + at(1, 1)) / 4.0;
                    }
                }
                comp.block(&block, &c, &mut bits);
            }
        }
    }
    bits.finish();
    let mut out = bits.out;
    out.extend_from_slice(&[0xFF, 0xD9]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn huffman_codes_and_categories_follow_annex_c_and_f() {
        // Table K.3: DC luminance category 0 is 00 (2 bits), 2 is 011, 11 is 111111110.
        let dc = Huffman::new(&DC_LUMA_BITS, &DC_VALUES);
        assert_eq!(dc.codes[0], (0b00, 2));
        assert_eq!(dc.codes[2], (0b011, 3));
        assert_eq!(dc.codes[11], (0b1_1111_1110, 9));
        // Table K.5: EOB is 1010, ZRL 11111111001.
        let ac = Huffman::new(&AC_LUMA_BITS, &AC_LUMA_VALUES);
        assert_eq!(ac.codes[0x00], (0b1010, 4));
        assert_eq!(ac.codes[0xF0], (0b111_1111_1001, 11));
        assert_eq!(
            AC_LUMA_BITS.iter().map(|&n| usize::from(n)).sum::<usize>(),
            162
        );
        assert_eq!(
            AC_CHROMA_BITS
                .iter()
                .map(|&n| usize::from(n))
                .sum::<usize>(),
            162
        );
        assert_eq!(category(0), (0, 0));
        assert_eq!(category(1), (1, 1));
        assert_eq!(category(-1), (1, 0));
        assert_eq!(category(-3), (2, 0));
        assert_eq!(category(5), (3, 5));
        assert_eq!(category(-1023), (10, 0));
        // Quality 50 is Annex K's tables; 75 halves them, at least 1.
        assert_eq!(scaled(&LUMA_Q, 50)[0], 16);
        assert_eq!(scaled(&LUMA_Q, 75)[0], 8);
        assert_eq!(scaled(&LUMA_Q, 100), [1; 64]);
        assert!(encode(&[], 0, 0, 75).is_none());
        // Odd sizes and every byte value: the edges repeat, and a 0xFF in the scan is stuffed.
        let mut x = 0x1234_5678u32;
        let noise: Vec<u8> = (0..37 * 23 * 3)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        let jpeg = encode(&noise, 37, 23, 75).unwrap();
        let scan = &jpeg[jpeg.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap() + 14..];
        let scan = &scan[..scan.len() - 2];
        assert!(
            scan.windows(2).all(|w| w[0] != 0xFF || w[1] == 0),
            "unstuffed 0xFF"
        );
        let mut decoder = jpeg_decoder::Decoder::new(&jpeg[..]);
        let decoded = decoder.decode().unwrap();
        let info = decoder.info().unwrap();
        assert_eq!(
            (info.width, info.height, decoded.len()),
            (37, 23, 37 * 23 * 3)
        );
        assert!(encode(&[0; 5], 1, 1, 75).is_none());
    }
}
