//! A single write to the drive longer than a message is put together for ([`super::drive`]):
//! `File.WriteAllBytes` sends a whole file as one. It is taken in parts as its chunks come, and
//! answered once, when its last part is in. At most one part of it is held here.

use ironrdp_core::ReadCursor;
use ironrdp_rdpdr::pdu::efs::{DeviceIoRequest, MajorFunction};

/// The bytes of a part.
pub const PART: usize = 1024 * 1024;
/// The channel PDU header of each chunk: the message's length, then its flags.
const CHUNK_HEADER: usize = 8;
const FLAG_LAST: u32 = 0x2;
/// DR_WRITE_REQ after the request's own header: Length, Offset and 20 bytes of padding.
const WRITE_HEADER: usize = 32;

/// Whether a write goes on after a part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    More,
    /// It was the last.
    Whole,
    /// The message ended before the bytes it declared.
    Broken,
}

/// Some of a long write.
#[derive(Debug)]
pub struct Part {
    pub irp: DeviceIoRequest,
    /// The write's offset, as the host gave it.
    pub offset: u64,
    /// Where in the write the part begins.
    pub at: u64,
    pub data: Vec<u8>,
    pub end: End,
}

/// A long write that is arriving.
#[derive(Debug)]
pub struct Large {
    irp: DeviceIoRequest,
    offset: u64,
    /// The bytes of it already given as parts.
    at: u64,
    /// The bytes still to come.
    left: usize,
    part: Vec<u8>,
}

impl Large {
    /// The write that `chunk`, its message's first, begins: none when it is another request, or
    /// not for `device`.
    pub fn begin(chunk: &[u8], request: [u8; 4], device: u32) -> Option<(Self, Vec<Part>)> {
        let message = chunk.get(CHUNK_HEADER..)?.strip_prefix(&request)?;
        let mut src = ReadCursor::new(message);
        let irp = DeviceIoRequest::decode(&mut src).ok()?;
        if irp.device_id != device || irp.major_function != MajorFunction::Write {
            return None;
        }
        let (header, data) = src.remaining().split_at_checked(WRITE_HEADER)?;
        let mut large = Self {
            irp,
            offset: u64::from_le_bytes(header[4..12].try_into().ok()?),
            at: 0,
            left: u32::from_le_bytes(header[..4].try_into().ok()?) as usize,
            part: Vec::new(),
        };
        let parts = large.take(data, is_last(chunk));
        Some((large, parts))
    }

    /// The parts that another chunk of its message makes whole.
    pub fn go_on(&mut self, chunk: &[u8]) -> Vec<Part> {
        self.take(
            chunk.get(CHUNK_HEADER..).unwrap_or_default(),
            is_last(chunk),
        )
    }

    fn take(&mut self, data: &[u8], last: bool) -> Vec<Part> {
        let mut parts = Vec::new();
        // What follows the declared bytes is nobody's.
        let mut data = &data[..data.len().min(self.left)];
        loop {
            let n = data.len().min(PART - self.part.len());
            self.part.extend_from_slice(&data[..n]);
            data = &data[n..];
            self.left -= n;
            let end = match (self.left, last && data.is_empty()) {
                (0, _) => End::Whole,
                (_, true) => End::Broken,
                _ if self.part.len() == PART => End::More,
                _ => return parts,
            };
            let data = std::mem::take(&mut self.part);
            let at = self.at;
            self.at += data.len() as u64;
            parts.push(Part {
                irp: self.irp.clone(),
                offset: self.offset,
                at,
                data,
                end,
            });
            if end != End::More {
                return parts;
            }
        }
    }
}

fn is_last(chunk: &[u8]) -> bool {
    chunk
        .get(4..CHUNK_HEADER)
        .and_then(|flags| flags.try_into().ok())
        .is_some_and(|flags| u32::from_le_bytes(flags) & FLAG_LAST != 0)
}
