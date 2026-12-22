//! Reading recordings: [`read_header`] (the header alone), [`scan`] (the plaintext fields only, for
//! lists) and [`verify`] (everything), and [`verify_reader`] and [`Segments`], which
//! verify from an [`io::Read`] one segment at a time.

use std::io::{self, BufReader, Read, Seek, SeekFrom};

use ring::aead::Aad;

use crate::{
    DataKey, FLAG_LAST, HEADER_PREFIX, Header, MAX_RECORD, MAX_SEGMENT, MIN_SEGMENT, RECORD_HEAD,
    Record, SEGMENT_FIXED, SegmentMeta, check_payload, kind, nonce, parse_header_json,
    parse_header_prefix, sha256,
};

/// Why a recording couldn't be read.
#[derive(Debug)]
pub enum ReadError {
    /// It fails verification: the message, naming where (`the header: …`, `segment N:
    /// …` or `data after the last segment (N bytes)`).
    Invalid(String),
    /// The data key couldn't be had: the caller's own message.
    Key(String),
    /// The file couldn't be read.
    Io(String),
    /// The recording has no export in the format asked for: a desktop's has no asciicast.
    NoExport(String),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(m) | Self::Key(m) | Self::Io(m) | Self::NoExport(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for ReadError {}

/// What [`verify`] found in a recording that isn't invalid.
#[derive(Clone, Debug, PartialEq)]
pub struct Verified {
    pub header: Header,
    /// The header JSON, as stored.
    pub header_json: Vec<u8>,
    /// Its final segment has `last`.
    pub complete: bool,
    pub segments: u64,
    pub records: u64,
    /// The bytes of a torn final segment, which reading stopped at.
    pub torn_tail_bytes: u64,
    /// The bytes of `output` records, and the data of `job_output` records.
    pub output_bytes: u64,
    pub input_bytes: u64,
    /// The bytes `redacted` records withheld.
    pub redacted_bytes: u64,
    /// The latest `t_last_us` of any segment.
    pub t_last_us: u64,
    /// Each whole segment's hash, in file order: what anchors hold.
    pub segment_hashes: Vec<[u8; 32]>,
    /// The header's and every whole segment's bytes: where a torn tail starts, or the file ends.
    pub bytes_verified: u64,
}

impl Verified {
    pub fn state(&self) -> &'static str {
        if self.complete {
            "complete"
        } else {
            "incomplete"
        }
    }
}

/// Reads the recording `id` from its file's bytes, verifying everything, and hands
/// each record to `each` in stored order: [`verify_reader`] over the bytes.
pub fn verify(
    data: &[u8],
    id: &str,
    key: impl FnOnce(&Header) -> Result<DataKey, ReadError>,
    each: impl FnMut(Record<'_>),
) -> Result<Verified, ReadError> {
    verify_reader(data, id, key, each)
}

/// Reads the recording `id` from `reader`, verifying everything as it goes, and hands
/// each record to `each` in stored order. It reads the header, then one
/// segment at a time, and keeps at most one segment's bytes, opened in place. `key` gives the
/// data key for the header, or the error to stop with: [`ReadError::Key`] when it can't be had,
/// [`ReadError::Invalid`] when the header itself is at fault (a wrapped key that doesn't open under
/// the right recording key). Nothing is handed on for a segment that fails, but records of earlier
/// segments were: callers that must show nothing of an invalid recording keep what they get until
/// this returns `Ok`.
pub fn verify_reader<R: Read>(
    reader: R,
    id: &str,
    key: impl FnOnce(&Header) -> Result<DataKey, ReadError>,
    mut each: impl FnMut(Record<'_>),
) -> Result<Verified, ReadError> {
    let mut segments = Segments::open(reader, id, key)?;
    while let Some(seg) = segments.next_segment()? {
        seg.records.iter().copied().for_each(&mut each);
    }
    segments.finish()
}

/// One verified segment, borrowed from the [`Segments`] that read it.
pub struct Segment<'a> {
    pub index: u64,
    /// Where its bytes (its `len` first) start in the file.
    pub offset: u64,
    /// The SHA-256 of its bytes, `len` first: what the next segment's `prev` and anchors hold.
    pub hash: [u8; 32],
    /// Its plaintext: its records, encoded as stored.
    pub plaintext: &'a [u8],
    pub records: Vec<Record<'a>>,
}

/// A recording's segments, read from an [`io::Read`] one at a time and verified as
/// [`verify`] does. It keeps one segment's bytes at most.
pub struct Segments<R> {
    reader: R,
    aead: ring::aead::LessSafeKey,
    out: Verified,
    prev: [u8; 32],
    buf: Vec<u8>,
    done: bool,
}

impl<R: Read> Segments<R> {
    /// Reads and checks the header of the recording `id`; `key` as for [`verify`].
    pub fn open(
        mut reader: R,
        id: &str,
        key: impl FnOnce(&Header) -> Result<DataKey, ReadError>,
    ) -> Result<Self, ReadError> {
        let invalid = |m: String| ReadError::Invalid(format!("the header: {m}"));
        let mut prefix = [0u8; HEADER_PREFIX];
        let got = read_full(&mut reader, &mut prefix)?;
        let json_len = parse_header_prefix(&prefix[..got]).map_err(invalid)? as usize;
        let mut header_bytes = vec![0u8; HEADER_PREFIX + json_len];
        header_bytes[..HEADER_PREFIX].copy_from_slice(&prefix);
        let got = read_full(&mut reader, &mut header_bytes[HEADER_PREFIX..])?;
        if got < json_len {
            return Err(invalid(format!(
                "the file ends inside the header ({} bytes)",
                HEADER_PREFIX + got
            )));
        }
        let header = parse_header_json(&header_bytes[HEADER_PREFIX..], id).map_err(invalid)?;
        let aead = key(&header)?.aead();
        let prev = sha256(&header_bytes);
        Ok(Self {
            reader,
            aead,
            out: Verified {
                header_json: header_bytes[HEADER_PREFIX..].to_vec(),
                header,
                complete: false,
                segments: 0,
                records: 0,
                torn_tail_bytes: 0,
                output_bytes: 0,
                input_bytes: 0,
                redacted_bytes: 0,
                t_last_us: 0,
                segment_hashes: Vec::new(),
                bytes_verified: header_bytes.len() as u64,
            },
            prev,
            buf: Vec::new(),
            done: false,
        })
    }

    /// The header, as read.
    pub fn header(&self) -> &Header {
        &self.out.header
    }

    /// The next whole segment, verified, or `None` at the end of the file or a torn tail.
    pub fn next_segment(&mut self) -> Result<Option<Segment<'_>>, ReadError> {
        if self.done {
            return Ok(None);
        }
        let mut len_bytes = [0u8; 4];
        let got = read_full(&mut self.reader, &mut len_bytes)?;
        if got == 0 {
            self.done = true;
            return Ok(None);
        }
        if self.out.complete {
            let rest = io::copy(&mut self.reader, &mut io::sink())
                .map_err(|e| ReadError::Io(e.to_string()))?;
            return Err(ReadError::Invalid(format!(
                "data after the last segment ({} bytes)",
                got as u64 + rest
            )));
        }
        let n = self.out.segments;
        let offset = self.out.bytes_verified;
        let bad = |m: String| ReadError::Invalid(format!("segment {n}: {m}"));
        if got < 4 {
            self.out.torn_tail_bytes = got as u64;
            self.done = true;
            return Ok(None);
        }
        let len = u32::from_be_bytes(len_bytes);
        // A writer never writes a len out of range, so one is tampering even in a short file.
        if !(MIN_SEGMENT..=MAX_SEGMENT).contains(&len) {
            return Err(bad(format!(
                "len {len} is outside {MIN_SEGMENT}–{MAX_SEGMENT}"
            )));
        }
        let len = len as usize;
        self.buf.clear();
        self.buf.extend_from_slice(&len_bytes);
        self.buf.resize(4 + len, 0);
        let got = read_full(&mut self.reader, &mut self.buf[4..])?;
        if got < len {
            self.out.torn_tail_bytes = 4 + got as u64;
            self.done = true;
            return Ok(None);
        }
        let hash = sha256(&self.buf);
        let (fixed, sealed) = self.buf[4..].split_at_mut(SEGMENT_FIXED);
        let f = Fixed::parse(fixed);
        if f.index != n {
            return Err(bad(format!("index {}, not {n}", f.index)));
        }
        if f.prev != self.prev {
            return Err(bad(if n == 0 {
                "prev isn't the header's hash".into()
            } else {
                format!("prev isn't segment {}'s hash", n - 1)
            }));
        }
        if f.flags & !FLAG_LAST != 0 {
            return Err(bad(format!("unknown flags {:#04x}", f.flags)));
        }
        if f.records == 0 {
            return Err(bad("it holds no records".into()));
        }
        let plain: &[u8] = self
            .aead
            .open_in_place(nonce(f.index), Aad::from(&*fixed), sealed)
            .map_err(|_| bad("the seal doesn't open".into()))?;
        let records = read_records(plain, &f).map_err(bad)?;
        let out = &mut self.out;
        for r in &records {
            match r.kind {
                kind::OUTPUT | kind::JOB_OUTPUT => {
                    out.output_bytes += crate::output_bytes(r.kind, r.payload.len())
                }
                kind::INPUT => out.input_bytes += r.payload.len() as u64,
                kind::REDACTED => {
                    out.redacted_bytes +=
                        u64::from(u32::from_be_bytes(r.payload.try_into().expect("4 bytes")))
                }
                _ => {}
            }
        }
        out.records += records.len() as u64;
        out.t_last_us = out.t_last_us.max(f.t_last_us);
        out.complete = f.flags & FLAG_LAST != 0;
        out.segments += 1;
        out.bytes_verified += (4 + len) as u64;
        out.segment_hashes.push(hash);
        self.prev = hash;
        Ok(Some(Segment {
            index: f.index,
            offset,
            hash,
            plaintext: plain,
            records,
        }))
    }

    /// What reading found, once every segment has been read: the rest of the file is read to
    /// check that it ends where it should.
    pub fn finish(self) -> Result<Verified, ReadError> {
        Ok(self.finish_resumable()?.verified)
    }

    /// As [`Self::finish`], with what [`Self::resume`] needs to go on verifying the file when it
    /// has grown: a live recording's, read again.
    pub fn finish_resumable(mut self) -> Result<Resume, ReadError> {
        while self.next_segment()?.is_some() {}
        Ok(Resume {
            verified: self.out,
            prev: self.prev,
        })
    }

    /// Goes on verifying a recording from where an earlier read stopped (`resume`): `reader` must
    /// be at `resume.verified.bytes_verified`, where its next segment starts. The segments read
    /// before aren't read again; what follows is checked as [`Self::next_segment`] checks it, its
    /// first segment's `prev` against the last one verified, and a torn tail that was is read
    /// again whole.
    pub fn resume(reader: R, key: &DataKey, resume: Resume) -> Self {
        let mut out = resume.verified;
        out.torn_tail_bytes = 0;
        Self {
            reader,
            aead: key.aead(),
            out,
            prev: resume.prev,
            buf: Vec::new(),
            done: false,
        }
    }
}

/// What a read of a recording found, and the hash its next segment must name: see
/// [`Segments::resume`].
#[derive(Clone, Debug)]
pub struct Resume {
    pub verified: Verified,
    prev: [u8; 32],
}

/// Reads one segment of a recording verified before, at its place: segment `index`, `offset`
/// bytes into the file, whose hash must still be `hash` (an anchored, verified segment's). Its
/// records, opened in `buf`. A segment that isn't there whole, or whose hash differs, is
/// [`ReadError::Invalid`]: the file changed since it was verified.
pub fn read_segment_at<'b, R: Read + Seek>(
    reader: &mut R,
    offset: u64,
    index: u64,
    hash: &[u8; 32],
    key: &DataKey,
    buf: &'b mut Vec<u8>,
) -> Result<Segment<'b>, ReadError> {
    let changed = || ReadError::Invalid(format!("segment {index} isn't the one verified"));
    reader
        .seek(SeekFrom::Start(offset))
        .map_err(|e| ReadError::Io(e.to_string()))?;
    let mut len_bytes = [0u8; 4];
    if read_full(reader, &mut len_bytes)? < 4 {
        return Err(changed());
    }
    let len = u32::from_be_bytes(len_bytes);
    if !(MIN_SEGMENT..=MAX_SEGMENT).contains(&len) {
        return Err(changed());
    }
    buf.clear();
    buf.extend_from_slice(&len_bytes);
    buf.resize(4 + len as usize, 0);
    if read_full(reader, &mut buf[4..])? < len as usize {
        return Err(changed());
    }
    if sha256(buf) != *hash {
        return Err(changed());
    }
    let bad = |m: String| ReadError::Invalid(format!("segment {index}: {m}"));
    let (fixed, sealed) = buf[4..].split_at_mut(SEGMENT_FIXED);
    let f = Fixed::parse(fixed);
    if f.index != index {
        return Err(changed());
    }
    let plain: &[u8] = key
        .aead()
        .open_in_place(nonce(f.index), Aad::from(&*fixed), sealed)
        .map_err(|_| bad("the seal doesn't open".into()))?;
    let records = read_records(plain, &f).map_err(bad)?;
    Ok(Segment {
        index,
        offset,
        hash: *hash,
        plaintext: plain,
        records,
    })
}

/// Reads until `buf` is full or the reader ends: the bytes read.
fn read_full(reader: &mut impl Read, buf: &mut [u8]) -> Result<usize, ReadError> {
    let mut got = 0;
    while got < buf.len() {
        match reader.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(ReadError::Io(e.to_string())),
        }
    }
    Ok(got)
}

/// A segment's plaintext fields.
pub(crate) struct Fixed {
    pub(crate) index: u64,
    pub(crate) prev: [u8; 32],
    t_first_us: u64,
    t_last_us: u64,
    records: u32,
    pub(crate) flags: u8,
}

impl Fixed {
    pub(crate) fn parse(b: &[u8]) -> Self {
        let u64_at = |i: usize| u64::from_be_bytes(b[i..i + 8].try_into().expect("8 bytes"));
        Self {
            index: u64_at(0),
            prev: b[8..40].try_into().expect("32 bytes"),
            t_first_us: u64_at(40),
            t_last_us: u64_at(48),
            records: u32::from_be_bytes(b[56..60].try_into().expect("4 bytes")),
            flags: b[60],
        }
    }

    /// The fields a [`Sealer`](crate::Sealer) is given.
    pub(crate) fn meta(&self) -> SegmentMeta {
        SegmentMeta {
            t_first_us: self.t_first_us,
            t_last_us: self.t_last_us,
            records: self.records,
            last: self.flags & FLAG_LAST != 0,
        }
    }
}

fn read_records<'a>(mut plain: &'a [u8], f: &Fixed) -> Result<Vec<Record<'a>>, String> {
    let mut out = Vec::new();
    while !plain.is_empty() {
        if plain.len() < RECORD_HEAD {
            return Err(format!("the records end with {} stray bytes", plain.len()));
        }
        let t_us = u64::from_be_bytes(plain[..8].try_into().expect("8 bytes"));
        let kind = plain[8];
        let len = u32::from_be_bytes(plain[9..13].try_into().expect("4 bytes"));
        let i = out.len();
        if len > MAX_RECORD {
            return Err(format!("record {i} has {len} bytes, over {MAX_RECORD}"));
        }
        let payload = plain
            .get(RECORD_HEAD..RECORD_HEAD + len as usize)
            .ok_or_else(|| format!("record {i} runs past the segment's end"))?;
        if !(f.t_first_us..=f.t_last_us).contains(&t_us) {
            return Err(format!(
                "record {i}'s time {t_us} is outside {}–{}",
                f.t_first_us, f.t_last_us
            ));
        }
        check_payload(kind, payload).map_err(|e| format!("record {i}: {e}"))?;
        out.push(Record {
            t_us,
            kind,
            payload,
        });
        plain = &plain[RECORD_HEAD + len as usize..];
    }
    if out.len() != f.records as usize {
        return Err(format!(
            "{} records, but records says {}",
            out.len(),
            f.records
        ));
    }
    Ok(out)
}

/// What [`scan`] reads of a recording, without its key: the header, and the whole segments'
/// plaintext fields.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub header: Header,
    /// The final whole segment has `last`.
    pub complete: bool,
    /// Whole segments, up to the first that can't be one.
    pub segments: u64,
    /// The final whole segment's `t_last_us`, or 0.
    pub t_last_us: u64,
    /// The file's size.
    pub bytes: u64,
}

impl Summary {
    pub fn state(&self) -> &'static str {
        if self.complete {
            "complete"
        } else {
            "incomplete"
        }
    }
}

/// Reads a recording's header from its file, and nothing after it: whose it is, before the
/// recording is read. `Err` says why the header can't be read.
pub fn read_header<R: Read + Seek>(file: &mut R, id: &str) -> io::Result<Result<Header, String>> {
    Ok(header_of(file, id)?.map(|(header, _, _)| header))
}

/// The header, its bytes (the prefix, then the JSON) and the file's size.
pub(crate) type HeaderRead = (Header, Vec<u8>, u64);

/// Reads the header from the start of the file, and leaves the file where it ends.
pub(crate) fn header_of<R: Read + Seek>(
    file: &mut R,
    id: &str,
) -> io::Result<Result<HeaderRead, String>> {
    let size = file.seek(SeekFrom::End(0))?;
    file.seek(SeekFrom::Start(0))?;
    let mut prefix = [0u8; HEADER_PREFIX];
    if let Err(e) = file.read_exact(&mut prefix) {
        return match e.kind() {
            io::ErrorKind::UnexpectedEof => Ok(Err(format!(
                "the file is {size} bytes, shorter than a header"
            ))),
            _ => Err(e),
        };
    }
    let json_len = match parse_header_prefix(&prefix) {
        Ok(n) => n as u64,
        Err(e) => return Ok(Err(e)),
    };
    let end = HEADER_PREFIX as u64 + json_len;
    if size < end {
        return Ok(Err(format!(
            "the file ends inside the header ({size} bytes)"
        )));
    }
    let mut bytes = prefix.to_vec();
    bytes.resize(end as usize, 0);
    file.read_exact(&mut bytes[HEADER_PREFIX..])?;
    Ok(parse_header_json(&bytes[HEADER_PREFIX..], id).map(|header| (header, bytes, size)))
}

/// Reads a recording's header and its segments' plaintext fields, opening no seal and checking
/// nothing past the header: lists use it. `Err` says why the header can't be read.
pub fn scan<R: Read + Seek>(file: &mut R, id: &str) -> io::Result<Result<Summary, String>> {
    let (header, mut pos, size) = match header_of(file, id)? {
        Ok((header, bytes, size)) => (header, bytes.len() as u64, size),
        Err(e) => return Ok(Err(e)),
    };
    let mut summary = Summary {
        header,
        complete: false,
        segments: 0,
        t_last_us: 0,
        bytes: size,
    };
    // `header_of` leaves the file where the header ends; segment heads are read through a buffer,
    // skipping each segment's rest.
    let mut file = BufReader::new(file);
    let mut head = [0u8; 4 + SEGMENT_FIXED];
    while size - pos >= head.len() as u64 {
        file.read_exact(&mut head)?;
        let len = u32::from_be_bytes(head[..4].try_into().expect("4 bytes"));
        if !(MIN_SEGMENT..=MAX_SEGMENT).contains(&len) || size - pos - 4 < u64::from(len) {
            break;
        }
        let f = Fixed::parse(&head[4..]);
        summary.complete = f.flags & FLAG_LAST != 0;
        summary.t_last_us = f.t_last_us;
        summary.segments += 1;
        pos += 4 + u64::from(len);
        file.seek_relative(i64::from(len) - SEGMENT_FIXED as i64)?;
    }
    Ok(Ok(summary))
}
