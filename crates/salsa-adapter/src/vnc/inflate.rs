//! A rect's zlib data, inflated in the sandbox: what ZRLE's one stream ([`super::zrle`]) and
//! Tight's four ([`super::tight`]) share.
//!
//! The rect's compressed length is read first and checked by the caller. [`Inflow`] then reads
//! no more than that from the socket, and hands out the inflated bytes as they are asked for:
//! at most 32 KiB is inflated ahead of what the rect's pixels take, and [`Inflow::end`] checks
//! that the rest of the rect's bytes inflate to nothing. The stream (a [`Decompress`]) is the
//! caller's, since it outlives the rect.

use flate2::{Decompress, FlushDecompress, Status};

use super::rfb::{ReadError, Reader};

/// How much compressed data is read from the socket at a time.
const INPUT: usize = 16 * 1024;
/// How much is inflated at a time.
const OUTPUT: usize = 32 * 1024;

fn violation(detail: impl Into<String>) -> ReadError {
    ReadError::Cut(detail.into())
}

/// One rect's compressed bytes on their way through a stream, with the buffers reused from rect
/// to rect. `what` names the encoding in its errors.
pub struct Inflow {
    what: &'static str,
    input: Vec<u8>,
    in_at: usize,
    in_end: usize,
    /// The rect's compressed bytes still on the socket.
    left: u64,
    output: Vec<u8>,
    out_at: usize,
    out_end: usize,
}

impl Inflow {
    pub fn new(what: &'static str) -> Self {
        Self {
            what,
            input: vec![0; INPUT],
            in_at: 0,
            in_end: 0,
            left: 0,
            output: vec![0; OUTPUT],
            out_at: 0,
            out_end: 0,
        }
    }

    /// Begins a rect of `len` compressed bytes, which its caller has checked.
    pub fn begin(&mut self, len: u64) {
        self.left = len;
        (self.in_at, self.in_end, self.out_at, self.out_end) = (0, 0, 0, 0);
    }

    /// Inflates more of the rect's data into `output`: an error at the end of the rect's bytes.
    /// The inflater may hold output from input it has already taken, so it is asked first.
    fn more(&mut self, z: &mut Decompress, reader: &mut Reader) -> Result<(), ReadError> {
        loop {
            if self.inflate_some(z)? > 0 {
                return Ok(());
            }
            if self.in_at == self.in_end {
                if self.left == 0 {
                    return Err(violation(format!(
                        "the {} data ended inside its pixels",
                        self.what
                    )));
                }
                self.refill(reader)?;
            }
        }
    }

    fn refill(&mut self, reader: &mut Reader) -> Result<(), ReadError> {
        let n = self.left.min(INPUT as u64) as usize;
        reader.exact(&mut self.input[..n])?;
        (self.in_at, self.in_end, self.left) = (0, n, self.left - n as u64);
        Ok(())
    }

    /// One call of the inflater on the input held: how many bytes it produced into `output`,
    /// from its start.
    fn inflate_some(&mut self, z: &mut Decompress) -> Result<usize, ReadError> {
        let (before_in, before_out) = (z.total_in(), z.total_out());
        let status = z
            .decompress(
                &self.input[self.in_at..self.in_end],
                &mut self.output,
                FlushDecompress::Sync,
            )
            .map_err(|e| violation(format!("the {} stream doesn't inflate: {e}", self.what)))?;
        let consumed = (z.total_in() - before_in) as usize;
        let produced = (z.total_out() - before_out) as usize;
        self.in_at += consumed;
        (self.out_at, self.out_end) = (0, produced);
        if status == Status::StreamEnd {
            return Err(violation(format!("the {} stream ended", self.what)));
        }
        if consumed == 0 && produced == 0 && self.in_at < self.in_end {
            return Err(violation(format!(
                "the {} stream doesn't inflate",
                self.what
            )));
        }
        Ok(produced)
    }

    /// Exactly `buf.len()` inflated bytes.
    pub fn exact(
        &mut self,
        z: &mut Decompress,
        reader: &mut Reader,
        buf: &mut [u8],
    ) -> Result<(), ReadError> {
        let mut filled = 0;
        while filled < buf.len() {
            if self.out_at == self.out_end {
                self.more(z, reader)?;
            }
            let n = (self.out_end - self.out_at).min(buf.len() - filled);
            buf[filled..filled + n].copy_from_slice(&self.output[self.out_at..self.out_at + n]);
            (filled, self.out_at) = (filled + n, self.out_at + n);
        }
        Ok(())
    }

    /// One inflated byte.
    pub fn byte(&mut self, z: &mut Decompress, reader: &mut Reader) -> Result<u8, ReadError> {
        if self.out_at == self.out_end {
            self.more(z, reader)?;
        }
        self.out_at += 1;
        Ok(self.output[self.out_at - 1])
    }

    /// Ends a rect: the rest of its bytes must inflate to nothing.
    pub fn end(&mut self, z: &mut Decompress, reader: &mut Reader) -> Result<(), ReadError> {
        loop {
            if self.out_at < self.out_end || self.inflate_some(z)? > 0 {
                return Err(violation(format!(
                    "the {} data runs past its pixels",
                    self.what
                )));
            }
            if self.in_at == self.in_end {
                if self.left == 0 {
                    return Ok(());
                }
                self.refill(reader)?;
            }
        }
    }
}
