//! NAL units in an Annex B access unit (H.264 B.1), and emulation prevention (7.4.1).

use crate::Error;

/// NAL unit types (H.264 Table 7-1) that this crate names.
pub mod kind {
    /// A coded slice of a non-IDR picture.
    pub const SLICE: u8 = 1;
    /// A coded slice of an IDR picture.
    pub const IDR: u8 = 5;
    pub const SEI: u8 = 6;
    pub const SPS: u8 = 7;
    pub const PPS: u8 = 8;
    pub const AUD: u8 = 9;
    pub const END_OF_SEQUENCE: u8 = 10;
    pub const END_OF_STREAM: u8 = 11;
    pub const FILLER: u8 = 12;
}

/// The NAL unit types a view's access unit may hold (rule 6): slices, SEI, SPS, PPS, access unit
/// delimiters, ends of sequence and stream, and filler.
pub const ALLOWED: [u8; 9] = [
    kind::SLICE,
    kind::IDR,
    kind::SEI,
    kind::SPS,
    kind::PPS,
    kind::AUD,
    kind::END_OF_SEQUENCE,
    kind::END_OF_STREAM,
    kind::FILLER,
];

/// One NAL unit of an access unit: its bytes (header included, emulation prevention in place,
/// trailing zero bytes left out), and where they lie in the access unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Nal<'a> {
    pub bytes: &'a [u8],
    pub start: usize,
}

impl Nal<'_> {
    /// `nal_unit_type`.
    pub fn kind(&self) -> u8 {
        self.bytes[0] & 0x1F
    }

    /// Where its bytes end in the access unit.
    pub fn end(&self) -> usize {
        self.start + self.bytes.len()
    }
}

/// Splits an Annex B byte stream into its NAL units, at 3- and 4-byte start codes. It must start
/// with a start code (after any zero bytes), and every NAL unit must have a header whose
/// `forbidden_zero_bit` is 0.
pub fn split(stream: &[u8]) -> Result<Vec<Nal<'_>>, Error> {
    let starts = start_codes(stream);
    let Some(&(first, _)) = starts.first() else {
        return Err(Error::new("an access unit with no start code"));
    };
    if stream[..first].iter().any(|&b| b != 0) {
        return Err(Error::new(
            "an access unit that doesn't begin with a start code",
        ));
    }
    let mut nals = Vec::with_capacity(starts.len());
    for (i, &(_, after)) in starts.iter().enumerate() {
        let next = starts.get(i + 1).map_or(stream.len(), |&(at, _)| at);
        let mut end = next;
        while end > after && stream[end - 1] == 0 {
            end -= 1;
        }
        let bytes = &stream[after..end];
        match bytes.first() {
            None => return Err(Error::new("an empty NAL unit")),
            Some(header) if header & 0x80 != 0 => {
                return Err(Error::new("a NAL unit whose forbidden_zero_bit is 1"));
            }
            Some(_) => nals.push(Nal {
                bytes,
                start: after,
            }),
        }
    }
    Ok(nals)
}

/// The WebCodecs codec string of an Annex B access unit that holds an SPS: `avc1.` and the hex of
/// its `profile_idc`, constraint flags and `level_idc`, the three bytes after the SPS NAL's header.
pub fn codec_string(access_unit: &[u8]) -> Option<String> {
    // Each NAL follows a start code, 00 00 01 (or 00 00 00 01): its header, then its payload.
    access_unit.windows(7).find_map(|w| match *w {
        [0, 0, 1, header, profile, flags, level] if header & 0x1f == 7 => {
            Some(format!("avc1.{profile:02x}{flags:02x}{level:02x}"))
        }
        _ => None,
    })
}

/// Whether an Annex B access unit is droppable: it splits, holds at least
/// one VCL NAL unit (types 1 and 5), none of them an IDR slice, and every one has `nal_ref_idc` 0,
/// so that no later picture refers to it. SPS, PPS, SEI and the other non-VCL units are ignored.
/// A key frame, a reference slice, or an access unit that doesn't split, isn't.
pub fn droppable(access_unit: &[u8]) -> bool {
    let Ok(nals) = split(access_unit) else {
        return false;
    };
    let mut vcl = nals
        .iter()
        .filter(|n| matches!(n.kind(), kind::SLICE | kind::IDR))
        .peekable();
    vcl.peek().is_some() && vcl.all(|n| n.kind() == kind::SLICE && n.bytes[0] & 0x60 == 0)
}

/// Each `00 00 01`: where it starts, and where its NAL unit starts.
fn start_codes(stream: &[u8]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut i = 0;
    while i + 3 <= stream.len() {
        if stream[i] == 0 && stream[i + 1] == 0 && stream[i + 2] == 1 {
            found.push((i, i + 3));
            i += 3;
        } else {
            i += 1;
        }
    }
    found
}

/// A NAL unit's payload (after its header byte) without emulation prevention: each `00 00 03`'s
/// `03` removed.
pub fn unescape(ebsp: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(ebsp.len());
    let mut zeros = 0;
    for &b in ebsp {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

/// An RBSP with emulation prevention: a `03` before any byte 0–3 that follows two zero bytes, and
/// after a final zero byte.
pub fn escape(rbsp: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rbsp.len() + rbsp.len() / 64 + 1);
    let mut zeros = 0;
    for &b in rbsp {
        if zeros >= 2 && b <= 3 {
            out.push(3);
            zeros = 0;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    if out.last() == Some(&0) {
        out.push(3);
    }
    out
}
