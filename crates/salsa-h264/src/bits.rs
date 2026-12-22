//! Bit-level reading and writing of an RBSP (H.264 7.2): fixed-width fields and exp-Golomb codes.
//!
//! The reader never reads past its input, and an exp-Golomb code has at most 31 leading zeros
//! (a value that fits 32 bits), so a hostile input can't make it loop or overflow.

use crate::Error;

/// Reads bits, most significant first.
pub struct BitReader<'a> {
    data: &'a [u8],
    /// The next bit's index.
    at: usize,
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    /// The bits not yet read.
    pub fn left(&self) -> usize {
        self.data.len() * 8 - self.at
    }

    pub fn bit(&mut self) -> Result<bool, Error> {
        let byte = self
            .data
            .get(self.at / 8)
            .ok_or_else(|| Error::new("an SPS that ends early"))?;
        let bit = byte >> (7 - self.at % 8) & 1;
        self.at += 1;
        Ok(bit == 1)
    }

    /// `n` bits, 0 to 32, as an unsigned number.
    pub fn bits(&mut self, n: u32) -> Result<u32, Error> {
        debug_assert!(n <= 32);
        let mut v = 0u64;
        for _ in 0..n {
            v = v << 1 | u64::from(self.bit()?);
        }
        Ok(v as u32)
    }

    pub fn flag(&mut self) -> Result<bool, Error> {
        self.bit()
    }

    pub fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.bits(8)? as u8)
    }

    /// `ue(v)`: an unsigned exp-Golomb code, at most 31 leading zeros.
    pub fn ue(&mut self) -> Result<u32, Error> {
        let mut zeros = 0;
        while !self.bit()? {
            zeros += 1;
            if zeros > 31 {
                return Err(Error::new(
                    "an exp-Golomb code of more than 31 leading zeros",
                ));
            }
        }
        let rest = u64::from(self.bits(zeros)?);
        let v = (1u64 << zeros) - 1 + rest;
        u32::try_from(v).map_err(|_| Error::new("an exp-Golomb code past 32 bits"))
    }

    /// `ue(v)` no greater than `max`.
    pub fn ue_max(&mut self, max: u32, what: &str) -> Result<u32, Error> {
        let v = self.ue()?;
        if v > max {
            return Err(Error::new(format!(
                "an SPS whose {what} is {v}, over {max}"
            )));
        }
        Ok(v)
    }

    /// `se(v)`: a signed exp-Golomb code.
    pub fn se(&mut self) -> Result<i32, Error> {
        let k = i64::from(self.ue()?);
        let v = if k % 2 == 1 { (k + 1) / 2 } else { -(k / 2) };
        i32::try_from(v).map_err(|_| Error::new("a signed exp-Golomb code past 32 bits"))
    }
}

/// Writes bits, most significant first.
#[derive(Default)]
pub struct BitWriter {
    out: Vec<u8>,
    /// Bits in the last byte, 0 to 7: 0 when it is full or there is none.
    used: u32,
}

impl BitWriter {
    pub fn bit(&mut self, b: bool) {
        if self.used == 0 {
            self.out.push(0);
        }
        if b {
            *self.out.last_mut().expect("pushed above") |= 0x80 >> self.used;
        }
        self.used = (self.used + 1) % 8;
    }

    pub fn bits(&mut self, v: u32, n: u32) {
        for i in (0..n).rev() {
            self.bit(v >> i & 1 == 1);
        }
    }

    pub fn flag(&mut self, b: bool) {
        self.bit(b);
    }

    pub fn u8(&mut self, v: u8) {
        self.bits(u32::from(v), 8);
    }

    pub fn ue(&mut self, v: u32) {
        let v1 = u64::from(v) + 1;
        let len = 64 - v1.leading_zeros();
        for _ in 1..len {
            self.bit(false);
        }
        for i in (0..len).rev() {
            self.bit(v1 >> i & 1 == 1);
        }
    }

    pub fn se(&mut self, v: i32) {
        let v = i64::from(v);
        let k = if v > 0 { 2 * v - 1 } else { -2 * v };
        // |v| ≤ 2^31, so k ≤ 2^32: it fits ue's 32 bits but for i32::MIN, which ue can't read.
        self.ue(k.min(i64::from(u32::MAX)) as u32);
    }

    /// `rbsp_trailing_bits()`: a 1, then 0s to the byte's end. The RBSP.
    pub fn finish(mut self) -> Vec<u8> {
        self.bit(true);
        self.used = 0;
        self.out
    }
}
