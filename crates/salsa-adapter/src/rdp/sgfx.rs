//! Recorded graphics streams: the `.sgfx` file `salsa rdp probe --record`
//! writes, and `salsa-dev gfx replay` reads.
//!
//! The 12 bytes `salsa-gfx 1\n`, then one record for each message of the graphics channel, in the
//! order the relay got them: a 4-byte little-endian length, then the message as the server sent
//! it, before ZGFX. A record is 1 byte to 16 MiB.
//!
//! A recording holds what was on the screen. Only the probe's `--record` writes one: a session's
//! relay has no tap ([`super::gfx::Relay::tapped`]).

use std::io::Write;

/// The file's first line.
pub const MAGIC: &[u8; 12] = b"salsa-gfx 1\n";
/// The largest record: a message of the graphics channel, as DRDYNVC reassembles it.
pub const MAX_RECORD: usize = 16 * 1024 * 1024;

/// Writes a recording: the first line, then a record for each message.
pub struct Writer<W: Write> {
    out: W,
}

impl<W: Write> Writer<W> {
    /// Starts a recording on `out`, with its first line.
    pub fn new(mut out: W) -> std::io::Result<Self> {
        out.write_all(MAGIC)?;
        Ok(Self { out })
    }

    /// Appends one message.
    pub fn record(&mut self, message: &[u8]) -> std::io::Result<()> {
        if message.is_empty() || message.len() > MAX_RECORD {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("a graphics message of {} bytes", message.len()),
            ));
        }
        self.out.write_all(&(message.len() as u32).to_le_bytes())?;
        self.out.write_all(message)
    }

    /// Flushes what was written, and gives the writer back.
    pub fn finish(mut self) -> std::io::Result<W> {
        self.out.flush()?;
        Ok(self.out)
    }
}

/// A recording's messages, in order. A wrong first line, a length outside 1 byte to 16 MiB, and a
/// file that ends inside a record are refused.
pub fn read(file: &[u8]) -> Result<Vec<&[u8]>, String> {
    let Some(mut rest) = file.strip_prefix(MAGIC.as_slice()) else {
        return Err("not a salsa-gfx 1 recording: its first line isn't `salsa-gfx 1`".into());
    };
    let mut messages = Vec::new();
    while !rest.is_empty() {
        let at = file.len() - rest.len();
        let Some((length, after)) = rest.split_first_chunk::<4>() else {
            return Err(format!(
                "the file ends inside a record's length, at byte {at}"
            ));
        };
        let length = u32::from_le_bytes(*length) as usize;
        if length == 0 || length > MAX_RECORD {
            return Err(format!("a record of {length} bytes, at byte {at}"));
        }
        if after.len() < length {
            return Err(format!(
                "the file ends inside a record of {length} bytes, at byte {at}"
            ));
        }
        let (message, after) = after.split_at(length);
        messages.push(message);
        rest = after;
    }
    Ok(messages)
}
