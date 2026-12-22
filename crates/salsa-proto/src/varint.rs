//! QUIC variable-length integers (RFC 9000 §16).
//!
//! The two high bits of the first byte give the length (1, 2, 4 or 8 bytes); the remaining bits,
//! big-endian, give the value. Encoders always emit the shortest form; decoders accept any valid
//! form.

use crate::DecodeError;

/// The largest value a varint can hold, 2⁶²−1.
pub const MAX: u64 = (1 << 62) - 1;

/// The number of bytes the shortest encoding of `value` takes.
///
/// # Panics
///
/// If `value` exceeds [`MAX`].
pub fn encoded_len(value: u64) -> usize {
    match value {
        0..=0x3f => 1,
        0x40..=0x3fff => 2,
        0x4000..=0x3fff_ffff => 4,
        0x4000_0000..=MAX => 8,
        _ => panic!("varint value {value} exceeds 2^62-1"),
    }
}

/// Appends the shortest encoding of `value` to `out`.
///
/// # Panics
///
/// If `value` exceeds [`MAX`].
///
/// ```
/// let mut out = Vec::new();
/// salsa_proto::varint::encode(15_293, &mut out);
/// assert_eq!(out, [0x7b, 0xbd]);
/// ```
pub fn encode(value: u64, out: &mut Vec<u8>) {
    match encoded_len(value) {
        1 => out.push(value as u8),
        2 => out.extend_from_slice(&(value as u16 | 0x4000).to_be_bytes()),
        4 => out.extend_from_slice(&(value as u32 | 0x8000_0000).to_be_bytes()),
        _ => out.extend_from_slice(&(value | 0xc000_0000_0000_0000).to_be_bytes()),
    }
}

/// Decodes one varint from the start of `buf`, returning the value and the bytes it used.
///
/// ```
/// assert_eq!(salsa_proto::varint::decode(&[0x40, 0x25, 0xff]), Ok((37, 2)));
/// ```
pub fn decode(buf: &[u8]) -> Result<(u64, usize), DecodeError> {
    let first = *buf.first().ok_or(DecodeError::Truncated)?;
    let len = 1usize << (first >> 6);
    let bytes = buf.get(..len).ok_or(DecodeError::Truncated)?;
    let value = bytes[1..]
        .iter()
        .fold(u64::from(first & 0x3f), |acc, &b| (acc << 8) | u64::from(b));
    Ok((value, len))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(v: u64) -> Vec<u8> {
        let mut out = Vec::new();
        encode(v, &mut out);
        out
    }

    #[test]
    fn rfc9000_examples() {
        // RFC 9000 Appendix A.1.
        assert_eq!(
            decode(&[0xc2, 0x19, 0x7c, 0x5e, 0xff, 0x14, 0xe8, 0x8c]),
            Ok((151_288_809_941_952_652, 8))
        );
        assert_eq!(decode(&[0x9d, 0x7f, 0x3e, 0x7d]), Ok((494_878_333, 4)));
        assert_eq!(decode(&[0x7b, 0xbd]), Ok((15_293, 2)));
        assert_eq!(decode(&[0x25]), Ok((37, 1)));
        assert_eq!(decode(&[0x40, 0x25]), Ok((37, 2)));
    }

    #[test]
    fn boundaries_use_the_shortest_form() {
        for (v, len) in [
            (0, 1),
            (63, 1),
            (64, 2),
            (16_383, 2),
            (16_384, 4),
            ((1 << 30) - 1, 4),
            (1 << 30, 8),
            (MAX, 8),
        ] {
            let bytes = enc(v);
            assert_eq!(bytes.len(), len, "{v}");
            assert_eq!(encoded_len(v), len, "{v}");
            assert_eq!(decode(&bytes), Ok((v, len)), "{v}");
        }
    }

    #[test]
    fn truncated_input() {
        assert_eq!(decode(&[]), Err(DecodeError::Truncated));
        assert_eq!(decode(&[0x40]), Err(DecodeError::Truncated));
        assert_eq!(decode(&[0x80, 0, 0]), Err(DecodeError::Truncated));
        assert_eq!(
            decode(&[0xc0, 0, 0, 0, 0, 0, 0]),
            Err(DecodeError::Truncated)
        );
    }

    #[test]
    #[should_panic(expected = "exceeds 2^62-1")]
    fn encoding_too_large_a_value_panics() {
        enc(MAX + 1);
    }
}
