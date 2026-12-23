//! The playback tests: the `pointer` and `audio` kinds, and the streaming verifier.

use std::io::{self, Read};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use salsa_rec::{
    DESKTOP_KIND, DataKey, Header, HeaderKey, MAX_AUDIO_RECORD, MAX_POINTER_RECORD, ReadError,
    Sealer, SegmentMeta, Segments, Verified, encode_record, encode_wrapped, export_jsonl, kind,
    marker_text, sha256, verify, verify_reader,
};
use serde_json::{Value, json};

const ID: &str = "s-0123456789abcdef01234567";

fn key() -> DataKey {
    DataKey::from_bytes(&[7u8; 32]).unwrap()
}

fn header() -> Header {
    Header {
        recording: ID.into(),
        kind: DESKTOP_KIND.into(),
        target: "dev-rdp".into(),
        ssh_user: String::new(),
        principal: "dev".into(),
        user: None,
        started_at: "2026-11-15T12:00:00Z".into(),
        cols: 0,
        rows: 0,
        mode: "best_effort".into(),
        input: false,
        freeze_after_s: 30,
        key: HeaderKey {
            alg: "A256GCM".into(),
            kek: "rk-0123456789abcdef".into(),
            wrapped: encode_wrapped(&[1u8; 60]),
        },
    }
}

type Rec = (u64, u8, Vec<u8>);

fn build(segments: &[Vec<Rec>], complete: bool) -> Vec<u8> {
    let mut file = header().to_bytes();
    let mut sealer = Sealer::new(&key(), sha256(&file));
    for (i, recs) in segments.iter().enumerate() {
        let mut plain = Vec::new();
        for (t, k, p) in recs {
            encode_record(&mut plain, *t, *k, p);
        }
        let meta = SegmentMeta {
            t_first_us: recs.iter().map(|r| r.0).min().unwrap(),
            t_last_us: recs.iter().map(|r| r.0).max().unwrap(),
            records: recs.len() as u32,
            last: complete && i == segments.len() - 1,
        };
        sealer.seal(&plain, meta, &mut file);
    }
    file
}

fn event(t: u64, json: Value) -> Rec {
    (t, kind::EVENT, serde_json::to_vec(&json).unwrap())
}

fn invalid(r: Result<Verified, ReadError>) -> String {
    match r {
        Err(ReadError::Invalid(m)) => m,
        other => panic!("expected invalid, got {other:?}"),
    }
}

#[test]
fn pointer_and_audio_records_have_their_rules_and_names() {
    // A CursorPosition{100, 100} (type 1, field 1 = 100, field 2 = 100), and an OpusFrame{seq 7,
    // opus} at both kinds' limits.
    let pointer = vec![1, 1, 1, 100, 2, 1, 100];
    let opus = vec![0xFC; 20];
    let audio = [vec![1, 1, 1, 7, 2, 20], opus].concat();
    let records = vec![
        event(0, json!({"event": "opened"})),
        (10, kind::POINTER, pointer.clone()),
        (11, kind::AUDIO, audio.clone()),
        (12, kind::POINTER, vec![9; MAX_POINTER_RECORD]),
        (13, kind::AUDIO, vec![9; MAX_AUDIO_RECORD]),
        (14, kind::POINTER, vec![1]),
        (15, kind::AUDIO, vec![1]),
    ];
    let file = build(std::slice::from_ref(&records), true);
    let mut kinds = Vec::new();
    let v = verify(&file, ID, |_| Ok(key()), |r| kinds.push(r.kind)).unwrap();
    assert_eq!(v.records, 7);
    assert_eq!(kinds, [7, 34, 35, 34, 35, 34, 35]);
    assert_eq!((kind::POINTER, kind::AUDIO), (34, 35));

    // Empty, or a byte over the limit, is a payload error naming the segment and record.
    for (k, len, want) in [
        (
            kind::POINTER,
            0,
            "segment 1: record 0: an empty pointer record".to_owned(),
        ),
        (
            kind::AUDIO,
            0,
            "segment 1: record 0: an empty audio record".to_owned(),
        ),
        (
            kind::POINTER,
            MAX_POINTER_RECORD + 1,
            format!("segment 1: record 0: a pointer record of 17 bytes, over {MAX_POINTER_RECORD}"),
        ),
        (
            kind::AUDIO,
            MAX_AUDIO_RECORD + 1,
            format!(
                "segment 1: record 0: an audio record of {} bytes, over {MAX_AUDIO_RECORD}",
                MAX_AUDIO_RECORD + 1
            ),
        ),
    ] {
        let bad = build(
            &[
                vec![event(0, json!({"event": "opened"}))],
                vec![(1, k, vec![1; len])],
            ],
            true,
        );
        assert_eq!(invalid(verify(&bad, ID, |_| Ok(key()), |_| {})), want);
        assert_eq!(
            invalid(verify_reader(&bad[..], ID, |_| Ok(key()), |_| {})),
            want
        );
    }

    // The JSONL names them, with their bytes in base64.
    let (jsonl, _) = export_jsonl(&file, ID, |_| Ok(key())).unwrap();
    let lines: Vec<Value> = String::from_utf8(jsonl)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(
        lines[2],
        json!({"t_us": 10, "kind": "pointer", "data": STANDARD.encode(&pointer)})
    );
    assert_eq!(
        lines[3],
        json!({"t_us": 11, "kind": "audio", "data": STANDARD.encode(&audio)})
    );

    // marker_text is public: lost records and the freeze and lease events, nothing else.
    let lost = serde_json::to_vec(&json!({"records": 3, "bytes": 40})).unwrap();
    assert_eq!(
        marker_text(kind::LOST, &lost).as_deref(),
        Some("recording lost 3 records (40 bytes)")
    );
    let frozen = serde_json::to_vec(&json!({"event": "input_frozen", "lag_ms": 31_000})).unwrap();
    assert_eq!(
        marker_text(kind::EVENT, &frozen).as_deref(),
        Some("input paused: the recording was 31 s behind")
    );
    let resumed = serde_json::to_vec(&json!({"event": "input_resumed"})).unwrap();
    assert_eq!(
        marker_text(kind::EVENT, &resumed).as_deref(),
        Some("input resumed")
    );
    let lease = serde_json::to_vec(&json!({"event": "lease", "op": "take", "by": "alice",
        "state": "human"}))
    .unwrap();
    assert_eq!(
        marker_text(kind::EVENT, &lease).as_deref(),
        Some("lease: take by alice, now human")
    );
    let opened = serde_json::to_vec(&json!({"event": "opened"})).unwrap();
    assert_eq!(marker_text(kind::EVENT, &opened), None);
    assert_eq!(marker_text(kind::DISPLAY, &resumed), None);
}

/// Hands out a file a few bytes at a time, in varying sizes, with interruptions.
struct Trickle<'a> {
    data: &'a [u8],
    n: usize,
}

impl Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.n += 1;
        if self.n.is_multiple_of(5) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let len = (self.n % 7 + 1).min(buf.len()).min(self.data.len());
        buf[..len].copy_from_slice(&self.data[..len]);
        self.data = &self.data[len..];
        Ok(len)
    }
}

type Seen = Vec<(u64, u8, Vec<u8>)>;

fn both(
    data: &[u8],
) -> (
    Result<Verified, ReadError>,
    Seen,
    Result<Verified, ReadError>,
    Seen,
) {
    let (mut a, mut b) = (Vec::new(), Vec::new());
    let va = verify(
        data,
        ID,
        |_| Ok(key()),
        |r| a.push((r.t_us, r.kind, r.payload.to_vec())),
    );
    let vb = verify_reader(
        Trickle { data, n: 0 },
        ID,
        |_| Ok(key()),
        |r| b.push((r.t_us, r.kind, r.payload.to_vec())),
    );
    (va, a, vb, b)
}

/// Each segment's (offset, size), size counting `len`.
fn layout(data: &[u8]) -> Vec<(usize, usize)> {
    let hlen = u32::from_be_bytes(data[10..14].try_into().unwrap()) as usize;
    let mut pos = 14 + hlen;
    let mut out = Vec::new();
    while pos + 4 <= data.len() {
        let n = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        if pos + 4 + n > data.len() {
            break;
        }
        out.push((pos, 4 + n));
        pos += 4 + n;
    }
    out
}

#[test]
fn verify_reader_reads_as_verify_does_and_stops_at_a_torn_tail() {
    let segments = vec![
        vec![
            event(0, json!({"event": "opened"})),
            (5, kind::DISPLAY, vec![1, 1, 1, 1]),
        ],
        vec![(1_000, kind::POINTER, vec![1, 1, 1, 100, 2, 1, 100])],
        vec![(2_000, kind::AUDIO, vec![1, 1, 1, 7, 2, 2, 0xFC, 0xFF])],
        vec![
            (3_000, kind::DISPLAY, vec![6; 5000]),
            event(3_500, json!({"event": "end", "reason": "closed"})),
        ],
    ];
    let file = build(&segments, true);
    let segs = layout(&file);
    let header_len = header().to_bytes().len() as u64;

    // A good recording: equal results and records, every byte verified.
    let (va, a, vb, b) = both(&file);
    let (va, vb) = (va.unwrap(), vb.unwrap());
    assert_eq!(va, vb);
    assert_eq!(a, b);
    assert_eq!(a.len(), 6);
    assert!(va.complete);
    assert_eq!((va.segments, va.records, va.torn_tail_bytes), (4, 6, 0));
    assert_eq!(va.bytes_verified, file.len() as u64);
    assert_eq!(
        va.segment_hashes,
        segs.iter()
            .map(|&(o, n)| sha256(&file[o..o + n]))
            .collect::<Vec<_>>()
    );

    // Torn: cut anywhere inside the final segment, it stops there, at the last whole segment.
    let (start, size) = segs[3];
    for cut in [
        start + 1,
        start + 3,
        start + 4,
        start + 70,
        start + size - 1,
    ] {
        let (va, a, vb, b) = both(&file[..cut]);
        let (va, vb) = (va.unwrap(), vb.unwrap());
        assert_eq!(va, vb, "cut at {cut}");
        assert_eq!(a, b);
        assert_eq!(a.len(), 4);
        assert!(!vb.complete);
        assert_eq!(vb.segments, 3);
        assert_eq!(vb.torn_tail_bytes, (cut - start) as u64);
        assert_eq!(vb.bytes_verified, start as u64);
    }

    // Live: an incomplete recording ends where its last whole segment does.
    let live = build(&segments[..2], false);
    let (va, _, vb, _) = both(&live);
    let (va, vb) = (va.unwrap(), vb.unwrap());
    assert_eq!(va, vb);
    assert_eq!((vb.complete, vb.segments), (false, 2));
    assert_eq!(vb.bytes_verified, live.len() as u64);
    // A header alone.
    let (va, _, vb, _) = both(&header().to_bytes());
    let vb = vb.unwrap();
    assert_eq!(va.unwrap(), vb);
    assert_eq!((vb.segments, vb.bytes_verified), (0, header_len));

    // Tampered: the same message from both, wherever the change is.
    let mut seal = file.clone();
    seal[segs[0].0 + segs[0].1 - 1] ^= 1;
    let mut chain = file.clone();
    chain[segs[2].0 + 4 + 8] ^= 1;
    let mut after = file.clone();
    after.extend_from_slice(&[0; 9]);
    let mut header_cut = header().to_bytes();
    header_cut.pop();
    for (data, want) in [
        (seal, "segment 0: the seal doesn't open".to_owned()),
        (chain, "segment 2: prev isn't segment 1's hash".to_owned()),
        (after, "data after the last segment (9 bytes)".to_owned()),
        (
            header_cut,
            format!(
                "the header: the file ends inside the header ({} bytes)",
                header_len - 1
            ),
        ),
        (
            b"SALSAREC".to_vec(),
            "the header: the file is 8 bytes, shorter than a header".to_owned(),
        ),
    ] {
        let (va, _, vb, _) = both(&data);
        assert_eq!(invalid(va), want);
        assert_eq!(invalid(vb), want);
    }

    // Segments hands out each segment with its hash and its plaintext, as stored.
    let mut segments_read = Segments::open(&file[..], ID, |_| Ok(key())).unwrap();
    assert_eq!(segments_read.header().target, "dev-rdp");
    let mut n = 0;
    while let Some(seg) = segments_read.next_segment().unwrap() {
        assert_eq!(seg.index, n as u64);
        assert_eq!(seg.hash, sha256(&file[segs[n].0..segs[n].0 + segs[n].1]));
        let mut plain = Vec::new();
        for (t, k, p) in &segments[n] {
            encode_record(&mut plain, *t, *k, p);
        }
        assert_eq!(seg.plaintext, &plain[..]);
        assert_eq!(seg.records.len(), segments[n].len());
        n += 1;
    }
    assert_eq!(n, 4);
    assert_eq!(
        segments_read.finish().unwrap().bytes_verified,
        file.len() as u64
    );
}

/// The audit track's records (`docs/design/display-and-media.md` §7.5): a size, an access unit or
/// an end, each a `mp4::out` kind first; anything else is a payload error. The JSONL names them.
#[test]
fn audit_records_have_their_three_shapes() {
    let size = vec![1, 0, 64, 0, 32];
    let au = vec![2, 1, 0, 0, 1, 0x65];
    let records = vec![
        event(0, json!({"event": "opened"})),
        (10, kind::AUDIT, size.clone()),
        (11, kind::AUDIT, au.clone()),
        (12, kind::AUDIT, vec![4]),
    ];
    let file = build(std::slice::from_ref(&records), true);
    let v = verify(&file, ID, |_| Ok(key()), |_| {}).unwrap();
    assert_eq!((v.records, kind::AUDIT), (4, 36));
    // A size names its codec in a fifth byte: AV1's. (Without one the video is H.264.)
    let av1 = build(
        &[vec![
            event(0, json!({"event": "opened"})),
            (10, kind::AUDIT, vec![1, 0, 64, 0, 32, 1]),
            (11, kind::AUDIT, vec![2, 1, 0x12, 0, 0x0A]),
        ]],
        true,
    );
    assert_eq!(verify(&av1, ID, |_| Ok(key()), |_| {}).unwrap().records, 3);
    for bad in [
        vec![],
        vec![1, 0, 64, 0],
        // A codec no record names, and the byte that H.264 leaves out.
        vec![1, 0, 64, 0, 32, 2],
        vec![1, 0, 64, 0, 32, 0],
        vec![1, 0, 64, 0, 32, 1, 0],
        vec![2, 1],
        vec![2, 2, 0, 0, 1],
        vec![4, 0],
        vec![3, 0, 0],
    ] {
        let len = bad.len();
        let file = build(
            &[
                vec![event(0, json!({"event": "opened"}))],
                vec![(1, kind::AUDIT, bad)],
            ],
            true,
        );
        assert_eq!(
            invalid(verify(&file, ID, |_| Ok(key()), |_| {})),
            format!(
                "segment 1: record 0: an audit record of {len} bytes that isn't a size, an \
                 access unit or an end"
            )
        );
    }
    let (jsonl, _) = export_jsonl(&file, ID, |_| Ok(key())).unwrap();
    let line: Value =
        serde_json::from_str(String::from_utf8(jsonl).unwrap().lines().nth(2).unwrap()).unwrap();
    assert_eq!(
        line,
        json!({"t_us": 10, "kind": "audit", "data": STANDARD.encode(&size)})
    );
}

#[test]
fn a_grown_recording_is_verified_from_where_it_stopped_and_a_segment_read_at_its_place() {
    let seg = |t: u64| vec![(t, kind::DISPLAY, vec![6, 1, t as u8])];
    let whole = build(&[seg(1), seg(2), seg(3), seg(4)], true);
    let at = layout(&whole);
    // What was there when it was first read: two segments and a torn third.
    let first = &whole[..at[2].0 + 7];
    let mut s = Segments::open(first, ID, |_| Ok(key())).unwrap();
    while s.next_segment().unwrap().is_some() {}
    let resume = s.finish_resumable().unwrap();
    assert_eq!(resume.verified.segments, 2);
    assert_eq!(resume.verified.torn_tail_bytes, 7);
    assert_eq!(resume.verified.bytes_verified, at[2].0 as u64);
    // It grew and ended: only what follows is read, from the torn segment on.
    let rest = &whole[at[2].0..];
    let mut s = Segments::resume(rest, &key(), resume.clone());
    let mut seen = Vec::new();
    while let Some(seg) = s.next_segment().unwrap() {
        seen.push((seg.index, seg.records[0].t_us));
    }
    assert_eq!(seen, [(2, 3), (3, 4)]);
    let v = s.finish().unwrap();
    let all = verify(&whole, ID, |_| Ok(key()), |_| {}).unwrap();
    assert_eq!(v, all);
    // What follows must chain to what was verified: another recording's segments don't.
    let other = build(&[seg(1), seg(2), seg(9), seg(4)], true);
    let mut s = Segments::resume(&other[at[2].0..], &key(), resume.clone());
    assert!(s.next_segment().is_ok(), "segment 2 chains to segment 1");
    let changed = build(&[seg(1), seg(7), seg(3)], true);
    let mut s = Segments::resume(&changed[at[2].0..], &key(), resume);
    assert_eq!(
        s.next_segment().err().map(|e| e.to_string()),
        Some("segment 2: prev isn't segment 1's hash".into())
    );

    // A segment at its place, by its verified hash.
    let mut file = io::Cursor::new(whole.clone());
    let mut buf = Vec::new();
    let s2 = salsa_rec::read_segment_at(
        &mut file,
        at[2].0 as u64,
        2,
        &all.segment_hashes[2],
        &key(),
        &mut buf,
    )
    .unwrap();
    assert_eq!((s2.index, s2.records[0].t_us), (2, 3));
    // Another segment's hash, another place, or a file that changed: refused.
    for (offset, index, hash) in [
        (at[2].0, 2, all.segment_hashes[1]),
        (at[1].0, 2, all.segment_hashes[2]),
        (at[2].0 + 1, 2, all.segment_hashes[2]),
    ] {
        let e =
            salsa_rec::read_segment_at(&mut file, offset as u64, index, &hash, &key(), &mut buf)
                .err()
                .unwrap();
        assert_eq!(e.to_string(), "segment 2 isn't the one verified");
    }
    let mut short = io::Cursor::new(whole[..at[3].0 + 10].to_vec());
    assert!(
        salsa_rec::read_segment_at(
            &mut short,
            at[3].0 as u64,
            3,
            &all.segment_hashes[3],
            &key(),
            &mut buf
        )
        .is_err()
    );
}

#[test]
fn checkpoint_records_have_their_layout() {
    use salsa_rec::checkpoint::{KEY, Part};
    let good = Part {
        form: KEY,
        run: 1,
        seq: 0,
        part: 0,
        last: true,
        width: 64,
        height: 64,
        blobs: vec![b"zstd"],
        tiles: vec![(0, 0)],
    }
    .encode();
    let file = build(
        &[vec![
            event(0, json!({"event": "opened"})),
            (10, kind::CHECKPOINT, good.clone()),
        ]],
        true,
    );
    let v = verify(&file, ID, |_| Ok(key()), |_| {}).unwrap();
    assert_eq!((v.records, kind::CHECKPOINT), (2, 37));
    let (jsonl, _) = export_jsonl(&file, ID, |_| Ok(key())).unwrap();
    let line: Value =
        serde_json::from_str(String::from_utf8(jsonl).unwrap().lines().nth(2).unwrap()).unwrap();
    assert_eq!(line["kind"], "checkpoint");
    let mut bad = good.clone();
    bad[0] = 9;
    let file = build(&[vec![(1, kind::CHECKPOINT, bad)]], true);
    assert_eq!(
        invalid(verify(&file, ID, |_| Ok(key()), |_| {})),
        "segment 0: record 0: a checkpoint record of form 9"
    );
}
