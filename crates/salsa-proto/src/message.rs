//! The message layout every channel shares: `msg_type: varint`, then fields, each
//! `tag: varint | len: varint | value`.
//!
//! Encoders write fields in ascending tag order. Decoders accept any order, ignore unknown tags,
//! and reject duplicate known tags. Decoding is one pass in wire order, and the first problem
//! found is the error: a truncated field, then for each known field a duplicate, then its value;
//! required fields are checked at the end.

use zeroize::Zeroizing;

use crate::{DecodeError, varint};

/// Builds one message payload.
#[derive(Debug)]
pub struct MessageWriter {
    out: Vec<u8>,
    last_tag: Option<u64>,
}

impl MessageWriter {
    pub fn new(msg_type: u64) -> Self {
        let mut out = Vec::new();
        varint::encode(msg_type, &mut out);
        Self {
            out,
            last_tag: None,
        }
    }

    /// Appends a raw field.
    ///
    /// # Panics
    ///
    /// If `tag` isn't greater than the previous field's tag.
    pub fn field(&mut self, tag: u64, value: &[u8]) -> &mut Self {
        assert!(
            self.last_tag.is_none_or(|last| tag > last),
            "fields must be written in ascending tag order (tag {tag} after {:?})",
            self.last_tag
        );
        self.last_tag = Some(tag);
        varint::encode(tag, &mut self.out);
        varint::encode(value.len() as u64, &mut self.out);
        self.out.extend_from_slice(value);
        self
    }

    /// A *uint* field: one varint.
    pub fn uint(&mut self, tag: u64, value: u64) -> &mut Self {
        let mut v = Vec::with_capacity(8);
        varint::encode(value, &mut v);
        self.field(tag, &v)
    }

    /// A *sint* field: a signed integer, zigzag-encoded into one varint.
    pub fn sint(&mut self, tag: u64, value: i64) -> &mut Self {
        self.uint(tag, ((value << 1) ^ (value >> 63)) as u64)
    }

    /// A *uints* field: concatenated varints.
    pub fn uints(&mut self, tag: u64, values: &[u64]) -> &mut Self {
        let mut v = Vec::new();
        for &value in values {
            varint::encode(value, &mut v);
        }
        self.field(tag, &v)
    }

    /// A *string* field: UTF-8.
    pub fn string(&mut self, tag: u64, value: &str) -> &mut Self {
        self.field(tag, value.as_bytes())
    }

    /// A *strings* field: each string's varint byte length, then its UTF-8.
    pub fn strings(&mut self, tag: u64, values: &[String]) -> &mut Self {
        let mut v = Vec::new();
        for value in values {
            varint::encode(value.len() as u64, &mut v);
            v.extend_from_slice(value.as_bytes());
        }
        self.field(tag, &v)
    }

    /// A *bytes* field.
    pub fn bytes(&mut self, tag: u64, value: &[u8]) -> &mut Self {
        self.field(tag, value)
    }

    /// A *bool* field: one byte, 0 or 1.
    pub fn bool(&mut self, tag: u64, value: bool) -> &mut Self {
        self.field(tag, &[u8::from(value)])
    }

    pub fn finish(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.out)
    }
}

/// Splits a payload into its message type and an iterator over its raw fields.
pub fn read_message(payload: &[u8]) -> Result<(u64, Fields<'_>), DecodeError> {
    let (msg_type, used) = varint::decode(payload)?;
    Ok((
        msg_type,
        Fields {
            buf: &payload[used..],
        },
    ))
}

/// The raw `(tag, value)` fields of a message, in wire order.
#[derive(Debug, Clone)]
pub struct Fields<'a> {
    buf: &'a [u8],
}

impl<'a> Iterator for Fields<'a> {
    type Item = Result<(u64, &'a [u8]), DecodeError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.buf.is_empty() {
            return None;
        }
        let result = (|| {
            let (tag, a) = varint::decode(self.buf)?;
            let (len, b) = varint::decode(&self.buf[a..])?;
            let start = a + b;
            let value = usize::try_from(len)
                .ok()
                .and_then(|len| self.buf.get(start..start.checked_add(len)?))
                .ok_or(DecodeError::Truncated)?;
            self.buf = &self.buf[start + value.len()..];
            Ok((tag, value))
        })();
        if result.is_err() {
            self.buf = &[];
        }
        Some(result)
    }
}

/// Stores a known field's value, rejecting a duplicate before decoding the value.
pub fn put<T>(
    slot: &mut Option<T>,
    raw: &[u8],
    decode: impl FnOnce(&[u8]) -> Result<T, DecodeError>,
) -> Result<(), DecodeError> {
    if slot.is_some() {
        return Err(DecodeError::DuplicateField);
    }
    *slot = Some(decode(raw)?);
    Ok(())
}

/// The value of a required field.
pub fn required<T>(slot: Option<T>) -> Result<T, DecodeError> {
    slot.ok_or(DecodeError::MissingField)
}

/// Decodes a *uint*: one varint that fills the value exactly, in any valid form.
pub fn uint(raw: &[u8]) -> Result<u64, DecodeError> {
    match varint::decode(raw) {
        Ok((value, used)) if used == raw.len() => Ok(value),
        _ => Err(DecodeError::InvalidValue),
    }
}

/// Decodes a *sint*: a *uint* holding a zigzag-encoded signed integer (n ≥ 0 as 2n, n < 0 as
/// −2n − 1).
pub fn sint(raw: &[u8]) -> Result<i64, DecodeError> {
    let n = uint(raw)?;
    Ok((n >> 1) as i64 ^ -((n & 1) as i64))
}

/// Decodes a *uint* from `min` to `max`.
pub fn uint_in(raw: &[u8], min: u16, max: u16) -> Result<u16, DecodeError> {
    match uint(raw)? {
        n if (u64::from(min)..=u64::from(max)).contains(&n) => Ok(n as u16),
        _ => Err(DecodeError::InvalidValue),
    }
}

/// Decodes a *uint* of at least 1.
pub fn positive(raw: &[u8]) -> Result<u64, DecodeError> {
    match uint(raw)? {
        0 => Err(DecodeError::InvalidValue),
        n => Ok(n),
    }
}

/// Decodes a *uints*: zero or more concatenated varints that fill the value exactly.
pub fn uints(mut raw: &[u8]) -> Result<Vec<u64>, DecodeError> {
    let mut values = Vec::new();
    while !raw.is_empty() {
        let (value, used) = varint::decode(raw).map_err(|_| DecodeError::InvalidValue)?;
        values.push(value);
        raw = &raw[used..];
    }
    Ok(values)
}

/// Decodes a *string*.
pub fn string(raw: &[u8]) -> Result<String, DecodeError> {
    // Checked before copying, so bytes that aren't UTF-8 leave no copy behind.
    std::str::from_utf8(raw)
        .map(str::to_owned)
        .map_err(|_| DecodeError::InvalidUtf8)
}

/// Decodes a *strings*: zero or more strings, each a varint byte length and that many bytes of
/// UTF-8, filling the value exactly. Elements are checked in order: a length (or its varint) that
/// runs past the end is `invalid_value`, and bytes that aren't UTF-8 are `invalid_utf8`.
///
/// The strings are zeroized on drop, and so are those decoded before a fault: they may be a
/// prompt's answers.
pub fn strings(mut raw: &[u8]) -> Result<Zeroizing<Vec<String>>, DecodeError> {
    let mut values = Zeroizing::new(Vec::new());
    while !raw.is_empty() {
        let (len, used) = varint::decode(raw).map_err(|_| DecodeError::InvalidValue)?;
        let value = usize::try_from(len)
            .ok()
            .and_then(|len| raw.get(used..used.checked_add(len)?))
            .ok_or(DecodeError::InvalidValue)?;
        values.push(string(value)?);
        raw = &raw[used + value.len()..];
    }
    Ok(values)
}

/// Decodes a *bytes*.
pub fn bytes(raw: &[u8]) -> Result<Vec<u8>, DecodeError> {
    Ok(raw.to_vec())
}

/// Decodes a *bool*: one byte, 0 or 1.
pub fn bool(raw: &[u8]) -> Result<bool, DecodeError> {
    match raw {
        [0] => Ok(false),
        [1] => Ok(true),
        _ => Err(DecodeError::InvalidValue),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writer_and_reader_agree() {
        let payload = MessageWriter::new(9)
            .uint(1, 300)
            .uints(2, &[1, 64])
            .string(3, "hé")
            .bytes(4, &[0, 255])
            .bool(5, true)
            .strings(6, &["".into(), "hé".into()])
            .finish();
        let (msg_type, fields) = read_message(&payload).unwrap();
        assert_eq!(msg_type, 9);
        let fields: Vec<_> = fields.collect::<Result<_, _>>().unwrap();
        assert_eq!(fields.len(), 6);
        assert_eq!(uint(fields[0].1), Ok(300));
        assert_eq!(uints(fields[1].1), Ok(vec![1, 64]));
        assert_eq!(string(fields[2].1).as_deref(), Ok("hé"));
        assert_eq!(bytes(fields[3].1), Ok(vec![0, 255]));
        assert_eq!(bool(fields[4].1), Ok(true));
        assert_eq!(
            strings(fields[5].1),
            Ok(vec![String::new(), "hé".into()].into())
        );
    }

    #[test]
    #[should_panic(expected = "ascending tag order")]
    fn writer_rejects_descending_tags() {
        MessageWriter::new(1).uint(2, 0).uint(1, 0);
    }

    #[test]
    fn value_rules() {
        assert_eq!(uint(&[]), Err(DecodeError::InvalidValue));
        assert_eq!(uint(&[0x40, 0x05]), Ok(5), "non-minimal forms are accepted");
        assert_eq!(uint(&[0x05, 0x00]), Err(DecodeError::InvalidValue));
        assert_eq!(uint(&[0x40]), Err(DecodeError::InvalidValue));
        assert_eq!(uints(&[]), Ok(vec![]));
        assert_eq!(uints(&[0x01, 0x40]), Err(DecodeError::InvalidValue));
        assert_eq!(string(&[0xff]), Err(DecodeError::InvalidUtf8));
        assert_eq!(bool(&[2]), Err(DecodeError::InvalidValue));
        assert_eq!(bool(&[]), Err(DecodeError::InvalidValue));
        assert_eq!(strings(&[]), Ok(vec![].into()));
        assert_eq!(
            strings(&[0, 1, b'a']),
            Ok(vec![String::new(), "a".into()].into())
        );
        // A length past the end, a varint past the end, and the first problem wins.
        assert_eq!(strings(&[2, b'a']), Err(DecodeError::InvalidValue));
        assert_eq!(strings(&[0x40]), Err(DecodeError::InvalidValue));
        assert_eq!(strings(&[1, 0xff]), Err(DecodeError::InvalidUtf8));
        assert_eq!(strings(&[1, 0xff, 5]), Err(DecodeError::InvalidUtf8));
        assert_eq!(strings(&[1, b'a', 5]), Err(DecodeError::InvalidValue));
    }

    #[test]
    fn truncated_fields() {
        for payload in [&[][..], &[0x40], &[1, 1], &[1, 1, 2, 0], &[1, 1, 0x40]] {
            let result = read_message(payload).and_then(|(_, f)| f.collect::<Result<Vec<_>, _>>());
            assert_eq!(result, Err(DecodeError::Truncated), "{payload:?}");
        }
    }

    #[test]
    fn huge_len_is_truncated_not_a_panic() {
        let mut payload = vec![1, 1];
        varint::encode(varint::MAX, &mut payload);
        let (_, mut fields) = read_message(&payload).unwrap();
        assert_eq!(fields.next(), Some(Err(DecodeError::Truncated)));
        assert_eq!(fields.next(), None);
    }

    #[test]
    fn duplicates_are_rejected_before_the_value_is_read() {
        let mut slot = Some(1);
        assert_eq!(
            put(&mut slot, &[0xff], uint),
            Err(DecodeError::DuplicateField)
        );
        let mut slot = None;
        assert_eq!(put(&mut slot, &[0x07], uint), Ok(()));
        assert_eq!(required(slot), Ok(7));
        assert_eq!(required::<u64>(None), Err(DecodeError::MissingField));
    }
}
