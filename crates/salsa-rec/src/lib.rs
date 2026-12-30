//! Salsa's recording format (`README.md` is its reference).
//!
//! - **A recording** is one file in the spool, `ID.rec`: a header ([`Header`]), then segments back
//!   to back. Each segment holds records ([`Record`]), sealed with AES-256-GCM under the
//!   recording's data key ([`DataKey`]), and names the SHA-256 of the bytes before it, so the
//!   segments form a chain from the header.
//! - **Writing:** [`Header::to_bytes`] makes the header, [`encode_record`] appends records to a
//!   plaintext, and a [`Sealer`] seals plaintexts into segments, numbering and chaining them.
//! - **Reading:** [`scan`] reads the header and the segments' plaintext fields, without the key,
//!   and [`list`] does so for every recording in the spool.
//!   [`verify`] opens every seal and checks everything; [`verify_reader`] and
//!   [`Segments`] do so from an `io::Read`, a segment at a time. The exports
//!   ([`export_jsonl`], [`export_cast`]) verify first.
//! - **Anchors** ([`anchor`]) bind recordings' segments to signed, chained Merkle roots.
//!
//! All integers are big-endian.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

mod agent;
pub mod anchor;
pub mod blanks;
pub mod checkpoint;
mod export;
mod list;
pub mod marks;
pub mod mp4;
mod read;
mod told;
mod trajectory;

pub use agent::{CallHead, ReplyEnd, data_payload, job_output_payload, valid_job_id};
pub use export::{export_cast, export_jsonl, marker_text};
pub use list::{ids, recording_path};
pub use read::{
    ReadError, Resume, Segment, Segments, Summary, Verified, read_header, read_segment_at, scan,
    verify, verify_reader,
};
pub use trajectory::{
    Trajectory, TrajectoryBuilder, export_trajectory, image_file, outcome, write_images,
};

/// The file's first 8 bytes.
pub const MAGIC: &[u8; 8] = b"SALSAREC";
/// The format's version.
pub const VERSION: u16 = 1;
/// The header JSON's shortest and longest lengths.
pub const MIN_HEADER_JSON: u32 = 2;
pub const MAX_HEADER_JSON: u32 = 16_384;
/// Bytes before the header JSON: the magic, the version and `header_len`.
pub const HEADER_PREFIX: usize = 14;
/// A segment's plaintext fields after `len`: `index`, `prev`, `t_first_us`, `t_last_us`,
/// `records` and `flags`. They are the seal's associated data.
pub const SEGMENT_FIXED: usize = 61;
/// The AES-GCM tag that ends each segment.
pub const TAG: usize = 16;
/// The smallest and largest `len` (the bytes after it).
pub const MIN_SEGMENT: u32 = (SEGMENT_FIXED + TAG) as u32;
pub const MAX_SEGMENT: u32 = 2 * 1024 * 1024;
/// The recorder seals a segment once its plaintext reaches this size.
pub const SEGMENT_BYTES: usize = 64 * 1024;
/// The largest record payload: a 1 MiB paste with its brackets.
pub const MAX_RECORD: u32 = 1_048_640;
/// The largest `output` record: a longer read is split.
pub const MAX_OUTPUT_RECORD: usize = 64 * 1024;
/// A record's fields before its payload: `t_us`, `kind` and `len`.
pub const RECORD_HEAD: usize = 13;
/// Flag bit 0: the recording's final segment.
pub const FLAG_LAST: u8 = 1;
/// The header's `key.alg`.
pub const KEY_ALG: &str = "A256GCM";
/// The length of a wrapped data key: a 12-byte nonce, the 32-byte key and a 16-byte tag.
pub const WRAPPED_KEY_BYTES: usize = 60;

/// The largest body or job output piece in one agent record.
pub const MAX_AGENT_DATA: usize = 64 * 1024;
/// An agent recording's header size: the size of its transcript cast.
pub const AGENT_COLS: u16 = 120;
pub const AGENT_ROWS: u16 = 40;
/// The most of a body an agent cast shows.
pub const CAST_BODY_MAX: usize = 4096;
/// The header's `kind` for an agent session's recording; a terminal's is `terminal`.
pub const AGENT_KIND: &str = "agent";
/// The header's `kind` for a desktop session's recording: `cols` and `rows` are 0, and
/// `ssh_user` is empty.
pub const DESKTOP_KIND: &str = "desktop";
/// A job id's length: `j-` and 24 hex digits.
pub const JOB_ID_LEN: usize = 26;

/// Record kinds. 16–31 are reserved for agent recordings (16–21 in use),
/// 32–47 for desktops (32–37 in use).
pub mod kind {
    pub const OUTPUT: u8 = 1;
    pub const INPUT: u8 = 2;
    pub const REDACTED: u8 = 3;
    pub const RESIZE: u8 = 4;
    pub const GAP: u8 = 5;
    pub const LOST: u8 = 6;
    pub const EVENT: u8 = 7;
    pub const CALL: u8 = 16;
    pub const REQUEST: u8 = 17;
    pub const REPLY_DATA: u8 = 18;
    pub const REPLY: u8 = 19;
    pub const JOB_OUTPUT: u8 = 20;
    /// A piece of an approval's screen, a PNG: its SHA-256 (32 bytes), the
    /// piece's offset (8 bytes, big-endian), then 1 to 65,536 bytes of it.
    pub const IMAGE: u8 = 21;
    /// A desktop's display-channel (16) SWP message, as the adapter sent it.
    pub const DISPLAY: u8 = 32;
    /// A desktop's cursor-channel (4) SWP message, as sent.
    pub const CURSOR: u8 = 33;
    /// A cursor-channel (4) `CursorPosition` message: where the pointer is after an input the
    /// adapter passed on moved it.
    pub const POINTER: u8 = 34;
    /// An audio-channel (7) `OpusFrame` message without `red`: one 20 ms Opus frame the adapter
    /// encoded; or (AAC passthrough) an `AacFrame`: one AAC-LC access unit the host
    /// sent, with its config.
    pub const AUDIO: u8 = 35;
    /// One sample of the audit track (`docs/design/display-and-media.md` §7.5), which `salsa
    /// frame` encoded from the session's picture while it ran: a [`crate::mp4::out`] kind, then
    /// its payload. `SIZE` (5 bytes) once, then `VIDEO` (a key byte, 0 or 1, then an access
    /// unit: at least 3 bytes); `END` (1 byte) when the track stopped before the session did.
    pub const AUDIT: u8 = 36;
    /// One part of a display checkpoint (`docs/design/display-and-media.md` §7.5): a snapshot of
    /// the session's picture that `salsa frame` sent while it ran, as zstd tiles deduplicated by
    /// tile hash ([`crate::checkpoint`]).
    pub const CHECKPOINT: u8 = 37;
}

/// The largest `evidence` or `approval` event the edge records and the adapter takes.
pub const MAX_EVIDENCE_EVENT: usize = 16_384;

/// The head of an `image` record: the image's SHA-256 and the piece's
/// offset. The image is a PNG, or a JPEG when the PNG was over the observation's `max_bytes`.
pub const IMAGE_HEAD: usize = 40;
/// The largest piece of an image an `image` record holds.
pub const MAX_IMAGE_PIECE: usize = 65_536;
/// An `image` record's bounds: a head and 1 to [`MAX_IMAGE_PIECE`] bytes.
pub const MIN_IMAGE_RECORD: usize = IMAGE_HEAD + 1;
pub const MAX_IMAGE_RECORD: usize = IMAGE_HEAD + MAX_IMAGE_PIECE;

/// The `image` records of an image whose SHA-256 is `sha256`: its pieces in order from offset 0.
pub fn image_payloads(sha256: &[u8; 32], image: &[u8]) -> Vec<Vec<u8>> {
    image
        .chunks(MAX_IMAGE_PIECE)
        .enumerate()
        .map(|(i, piece)| {
            let mut p = Vec::with_capacity(IMAGE_HEAD + piece.len());
            p.extend_from_slice(sha256);
            p.extend_from_slice(&((i * MAX_IMAGE_PIECE) as u64).to_be_bytes());
            p.extend_from_slice(piece);
            p
        })
        .collect()
}

/// An `image` record's SHA-256, offset and piece; `None` when it is shorter than its head.
pub fn split_image(payload: &[u8]) -> Option<([u8; 32], u64, &[u8])> {
    let (sha, rest) = payload.split_first_chunk::<32>()?;
    let (offset, piece) = rest.split_first_chunk::<8>()?;
    Some((*sha, u64::from_be_bytes(*offset), piece))
}

/// The longest `pointer` payload: a `CursorPosition` at x, y ≤ 8191 is 9 bytes.
pub const MAX_POINTER_RECORD: usize = 16;
/// The longest `audio` payload: an `OpusFrame` with an 8-byte `seq` and 1,275 bytes of Opus is
/// 1,289 bytes; an `AacFrame` with a 10-byte `seq`, 1,536 bytes of AAC and a 16-byte
/// config, 1,570 (AAC passthrough).
pub const MAX_AUDIO_RECORD: usize = 1600;

/// A recording's data key: 32 bytes, zeroized on drop, and never printed (no `Debug`).
pub struct DataKey(Zeroizing<[u8; 32]>);

impl DataKey {
    /// The key from exactly 32 bytes.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let key: [u8; 32] = bytes.try_into().ok()?;
        Some(Self(Zeroizing::new(key)))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    fn aead(&self) -> LessSafeKey {
        LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &self.0[..]).expect("a 32-byte AES-256 key"))
    }
}

/// The output bytes a record of `kind` holds: an `output` record's payload, and a `job_output`
/// record's data.
pub fn output_bytes(kind: u8, payload_len: usize) -> u64 {
    match kind {
        kind::OUTPUT => payload_len as u64,
        kind::JOB_OUTPUT => payload_len.saturating_sub(JOB_ID_LEN + 8) as u64,
        _ => 0,
    }
}

/// Whether `id` is a session's id, and so a recording's: `^s-[0-9a-f]{24}$`.
pub fn valid_id(id: &str) -> bool {
    id.len() == 26
        && id.starts_with("s-")
        && id[2..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The header JSON: exactly these keys, written in this order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Header {
    pub recording: String,
    pub kind: String,
    pub target: String,
    pub ssh_user: String,
    pub principal: String,
    /// An embed session's user: written for it alone; readers take
    /// headers with and without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    pub started_at: String,
    pub cols: u16,
    pub rows: u16,
    pub mode: String,
    pub input: bool,
    pub freeze_after_s: u32,
    pub key: HeaderKey,
}

/// The header's `key`: the data key, wrapped by the keys process's recording key `kek`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeaderKey {
    pub alg: String,
    pub kek: String,
    pub wrapped: String,
}

impl Header {
    /// The header's bytes, magic to JSON. Their SHA-256 is segment 0's `prev`.
    pub fn to_bytes(&self) -> Vec<u8> {
        let json = serde_json::to_vec(self).expect("a header serializes");
        let mut out = Vec::with_capacity(HEADER_PREFIX + json.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_be_bytes());
        out.extend_from_slice(&(json.len() as u32).to_be_bytes());
        out.extend_from_slice(&json);
        out
    }

    /// The wrapped data key's bytes, from `key.wrapped`.
    pub fn wrapped_key(&self) -> Option<Vec<u8>> {
        URL_SAFE_NO_PAD
            .decode(&self.key.wrapped)
            .ok()
            .filter(|w| w.len() == WRAPPED_KEY_BYTES)
    }

    /// `started_at` as Unix seconds.
    pub fn started_unix(&self) -> Option<i64> {
        parse_rfc3339(&self.started_at)
    }
}

/// A wrapped data key as the header stores it: base64url with no padding.
pub fn encode_wrapped(wrapped: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(wrapped)
}

/// SHA-256 of `bytes`.
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    digest(&SHA256, bytes)
        .as_ref()
        .try_into()
        .expect("SHA-256 is 32 bytes")
}

/// Parses the header JSON (the bytes after `header_len`) for the recording `id`, by the
/// header's rules.
pub fn parse_header_json(json: &[u8], id: &str) -> Result<Header, String> {
    let header: Header =
        serde_json::from_slice(json).map_err(|e| format!("the header JSON is wrong: {e}"))?;
    if header.recording != id {
        return Err(format!(
            "the header names the recording {:?}, not {id}",
            header.recording
        ));
    }
    if header.key.alg != KEY_ALG {
        return Err(format!(
            "the header's key.alg is {:?}, not {KEY_ALG}",
            header.key.alg
        ));
    }
    if header.wrapped_key().is_none() {
        return Err(
            "the header's key.wrapped isn't a wrapped key (80 base64url characters)".into(),
        );
    }
    if header.started_unix().is_none() {
        return Err(format!(
            "the header's started_at {:?} isn't RFC 3339 UTC to the second",
            header.started_at
        ));
    }
    Ok(header)
}

/// Checks the 14 bytes before the header JSON, and gives `header_len`.
pub fn parse_header_prefix(prefix: &[u8]) -> Result<u32, String> {
    if prefix.len() < HEADER_PREFIX {
        return Err(format!(
            "the file is {} bytes, shorter than a header",
            prefix.len()
        ));
    }
    if &prefix[..8] != MAGIC {
        return Err("the file doesn't start with SALSAREC".into());
    }
    let version = u16::from_be_bytes([prefix[8], prefix[9]]);
    if version != VERSION {
        return Err(format!("format version {version}, not {VERSION}"));
    }
    let len = u32::from_be_bytes(prefix[10..14].try_into().expect("4 bytes"));
    if !(MIN_HEADER_JSON..=MAX_HEADER_JSON).contains(&len) {
        return Err(format!(
            "header_len {len} is outside {MIN_HEADER_JSON}–{MAX_HEADER_JSON}"
        ));
    }
    Ok(len)
}

/// Reads the header from the start of a recording's bytes: the header, and where it ends.
pub fn parse_header(data: &[u8], id: &str) -> Result<(Header, usize), String> {
    let end = HEADER_PREFIX + parse_header_prefix(data)? as usize;
    let json = data
        .get(HEADER_PREFIX..end)
        .ok_or_else(|| format!("the file ends inside the header ({} bytes)", data.len()))?;
    Ok((parse_header_json(json, id)?, end))
}

/// One record, its payload borrowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record<'a> {
    pub t_us: u64,
    pub kind: u8,
    pub payload: &'a [u8],
}

/// Appends one record to a segment's plaintext. The caller keeps `payload` within
/// [`MAX_RECORD`] (and `output` within [`MAX_OUTPUT_RECORD`]).
pub fn encode_record(out: &mut Vec<u8>, t_us: u64, kind: u8, payload: &[u8]) {
    debug_assert!(payload.len() <= MAX_RECORD as usize);
    out.extend_from_slice(&t_us.to_be_bytes());
    out.push(kind);
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
}

/// The bytes [`encode_record`] adds for a payload of `len` bytes.
pub const fn record_size(len: usize) -> usize {
    RECORD_HEAD + len
}

/// Checks a known kind's payload against its kind's rules. Unknown kinds pass.
pub fn check_payload(kind: u8, payload: &[u8]) -> Result<(), String> {
    use serde_json::Value;
    let object = |what: &str| -> Result<serde_json::Map<String, Value>, String> {
        match serde_json::from_slice::<Value>(payload) {
            Ok(Value::Object(map)) => Ok(map),
            _ => Err(format!("a {what} record's payload isn't a JSON object")),
        }
    };
    let exactly = |what: &str, map: &serde_json::Map<String, Value>, keys: &[&str]| {
        if map.len() != keys.len() || keys.iter().any(|k| !map.contains_key(*k)) {
            return Err(format!(
                "a {what} record's payload must have exactly {keys:?}"
            ));
        }
        Ok(())
    };
    let uint = |what: &str, map: &serde_json::Map<String, Value>, key: &str| {
        if map.get(key).and_then(Value::as_u64).is_none() {
            return Err(format!("a {what} record's {key} isn't an unsigned integer"));
        }
        Ok(())
    };
    match kind {
        kind::OUTPUT if payload.len() > MAX_OUTPUT_RECORD => Err(format!(
            "an output record of {} bytes, over {MAX_OUTPUT_RECORD}",
            payload.len()
        )),
        kind::REDACTED | kind::RESIZE if payload.len() != 4 => Err(format!(
            "a {} record of {} bytes, not 4",
            kind_name(kind).unwrap_or_default(),
            payload.len()
        )),
        kind::GAP => {
            let map = object("gap")?;
            exactly("gap", &map, &["viewer", "first", "count"])?;
            if !map["viewer"].is_string() {
                return Err("a gap record's viewer isn't a string".into());
            }
            uint("gap", &map, "first")?;
            uint("gap", &map, "count")
        }
        kind::LOST => {
            let map = object("lost")?;
            exactly("lost", &map, &["records", "bytes"])?;
            uint("lost", &map, "records")?;
            uint("lost", &map, "bytes")
        }
        kind::EVENT => match object("event")?.get("event") {
            Some(Value::String(_)) => Ok(()),
            _ => Err("an event record has no event name".into()),
        },
        kind::CALL | kind::REQUEST | kind::REPLY_DATA | kind::REPLY | kind::JOB_OUTPUT => {
            agent::check_payload(kind, payload)
        }
        kind::IMAGE if !(MIN_IMAGE_RECORD..=MAX_IMAGE_RECORD).contains(&payload.len()) => {
            Err(format!(
                "an image record of {} bytes, not {MIN_IMAGE_RECORD} to {MAX_IMAGE_RECORD}",
                payload.len()
            ))
        }
        // One SWP message each: never empty, and within MAX_RECORD as every record.
        kind::DISPLAY | kind::CURSOR if payload.is_empty() => Err(format!(
            "an empty {} record",
            kind_name(kind).unwrap_or_default()
        )),
        kind::POINTER | kind::AUDIO => {
            let (a, name, max) = if kind == kind::POINTER {
                ("a", "pointer", MAX_POINTER_RECORD)
            } else {
                ("an", "audio", MAX_AUDIO_RECORD)
            };
            if payload.is_empty() {
                Err(format!("an empty {name} record"))
            } else if payload.len() > max {
                Err(format!(
                    "{a} {name} record of {} bytes, over {max}",
                    payload.len()
                ))
            } else {
                Ok(())
            }
        }
        kind::AUDIT => match payload {
            // A size's four bytes, and its codec's byte where the video isn't H.264.
            [crate::mp4::out::SIZE, _, _, _, _]
            | [crate::mp4::out::SIZE, _, _, _, _, crate::mp4::out::AV1]
            | [crate::mp4::out::VIDEO, 0 | 1, _, ..]
            | [crate::mp4::out::END] => Ok(()),
            _ => Err(format!(
                "an audit record of {} bytes that isn't a size, an access unit or an end",
                payload.len()
            )),
        },
        kind::CHECKPOINT => checkpoint::Part::parse(payload).map(|_| ()),
        _ => Ok(()),
    }
}

/// A known kind's name, as the JSONL export writes it.
pub fn kind_name(kind: u8) -> Option<&'static str> {
    Some(match kind {
        kind::OUTPUT => "output",
        kind::INPUT => "input",
        kind::REDACTED => "redacted",
        kind::RESIZE => "resize",
        kind::GAP => "gap",
        kind::LOST => "lost",
        kind::EVENT => "event",
        kind::CALL => "call",
        kind::REQUEST => "request",
        kind::REPLY_DATA => "reply_data",
        kind::REPLY => "reply",
        kind::JOB_OUTPUT => "job_output",
        kind::IMAGE => "image",
        kind::DISPLAY => "display",
        kind::CURSOR => "cursor",
        kind::POINTER => "pointer",
        kind::AUDIO => "audio",
        kind::AUDIT => "audit",
        kind::CHECKPOINT => "checkpoint",
        _ => return None,
    })
}

/// A segment's plaintext fields, apart from `index` and `prev`, which the [`Sealer`] keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegmentMeta {
    pub t_first_us: u64,
    pub t_last_us: u64,
    pub records: u32,
    pub last: bool,
}

impl SegmentMeta {
    /// Reads them from a segment's [`SEGMENT_FIXED`] plaintext bytes, as [`Sealer::seal`] wrote
    /// them.
    pub fn parse(fixed: &[u8]) -> Self {
        read::Fixed::parse(fixed).meta()
    }
}

/// Seals plaintexts into segments, in order: each gets the next `index`, and the hash of the one
/// before it (the header's, for segment 0) as `prev`. The nonce is the index, under a data key used
/// for one recording only, so a sealer is never rewound.
pub struct Sealer {
    key: LessSafeKey,
    index: u64,
    prev: [u8; 32],
}

impl Sealer {
    /// A sealer for a recording whose header bytes hash to `header_sha256`.
    pub fn new(key: &DataKey, header_sha256: [u8; 32]) -> Self {
        Self {
            key: key.aead(),
            index: 0,
            prev: header_sha256,
        }
    }

    /// Seals `plaintext` as the next segment, and appends the segment's bytes (`len` first) to
    /// `out`. The plaintext must fit: 77 + its length at most [`MAX_SEGMENT`].
    pub fn seal(&mut self, plaintext: &[u8], meta: SegmentMeta, out: &mut Vec<u8>) {
        let len = SEGMENT_FIXED + plaintext.len() + TAG;
        assert!(
            len <= MAX_SEGMENT as usize,
            "a segment of {len} bytes is over MAX_SEGMENT"
        );
        let start = out.len();
        out.reserve(4 + len);
        out.extend_from_slice(&(len as u32).to_be_bytes());
        out.extend_from_slice(&self.index.to_be_bytes());
        out.extend_from_slice(&self.prev);
        out.extend_from_slice(&meta.t_first_us.to_be_bytes());
        out.extend_from_slice(&meta.t_last_us.to_be_bytes());
        out.extend_from_slice(&meta.records.to_be_bytes());
        out.push(if meta.last { FLAG_LAST } else { 0 });
        out.extend_from_slice(plaintext);
        let (fixed, body) = out[start + 4..].split_at_mut(SEGMENT_FIXED);
        let tag = self
            .key
            .seal_in_place_separate_tag(nonce(self.index), Aad::from(&*fixed), body)
            .expect("AES-GCM seals a segment under 2 MiB");
        out.extend_from_slice(tag.as_ref());
        self.prev = sha256(&out[start..]);
        self.index += 1;
    }
}

fn nonce(index: u64) -> Nonce {
    let mut n = [0u8; 12];
    n[4..].copy_from_slice(&index.to_be_bytes());
    Nonce::assume_unique_for_key(n)
}

/// The Unix seconds of an RFC 3339 UTC time to the second (`2026-11-06T12:00:00Z`), the form the
/// header's `started_at` takes.
pub fn parse_rfc3339(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| -> Option<i64> {
        let part = b.get(range)?;
        part.iter()
            .all(u8::is_ascii_digit)
            .then(|| part.iter().fold(0, |n, d| n * 10 + i64::from(d - b'0')))
    };
    if b.len() != 20 || [b[4], b[7], b[10], b[13], b[16], b[19]] != *b"--T::Z" {
        return None;
    }
    let (year, month, day) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
    let (hour, minute, second) = (digits(11..13)?, digits(14..16)?, digits(17..19)?);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let month_days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=12).contains(&month)
        || day < 1
        || day > month_days[month as usize - 1]
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    // Howard Hinnant's days_from_civil.
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146_097 + doe - 719_468) * 86_400 + hour * 3600 + minute * 60 + second)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_parses_utc_seconds() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339("2026-11-03T22:15:00Z"), Some(1_793_744_100));
        assert_eq!(parse_rfc3339("2000-02-29T00:00:00Z"), Some(951_782_400));
        for bad in [
            "2026-02-29T00:00:00Z",
            "2026-11-03T22:15:00+00:00",
            "2026-11-03T22:15:60Z",
        ] {
            assert_eq!(parse_rfc3339(bad), None, "{bad}");
        }
    }

    #[test]
    fn ids_are_session_ids() {
        assert!(valid_id("s-0123456789abcdef01234567"));
        for bad in [
            "s-0123456789ABCDEF01234567",
            "s-0123",
            "x-0123456789abcdef01234567",
            "../x",
        ] {
            assert!(!valid_id(bad), "{bad}");
        }
    }
}
