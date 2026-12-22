//! The recording format's required tests.

use salsa_rec::{
    DataKey, FLAG_LAST, Header, HeaderKey, MAX_OUTPUT_RECORD, MAX_RECORD, ReadError, Record,
    Sealer, SegmentMeta, encode_record, encode_wrapped, export_cast, export_jsonl, kind, sha256,
    verify,
};
use serde_json::Value;

const ID: &str = "s-0123456789abcdef01234567";

fn key() -> DataKey {
    DataKey::from_bytes(&[7u8; 32]).unwrap()
}

fn header(id: &str) -> Header {
    Header {
        recording: id.into(),
        kind: "terminal".into(),
        target: "dev-ssh".into(),
        ssh_user: "dev".into(),
        principal: "dev".into(),
        user: None,
        started_at: "2026-11-06T12:00:00Z".into(),
        cols: 80,
        rows: 24,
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

fn event(t: u64, json: &str) -> Rec {
    (t, kind::EVENT, json.as_bytes().to_vec())
}

/// A recording of `segments`, each a list of records; the final one is `last` when `complete`.
fn build(h: &Header, segments: &[Vec<Rec>], complete: bool) -> Vec<u8> {
    let mut file = h.to_bytes();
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

fn sample() -> Vec<Vec<Rec>> {
    vec![
        vec![
            event(0, r#"{"event":"opened"}"#),
            (10, kind::OUTPUT, b"$ ".to_vec()),
        ],
        vec![
            (1_000_000, kind::OUTPUT, b"hello\r\n".to_vec()),
            (1_100_000, kind::RESIZE, vec![0, 100, 0, 30]),
        ],
        vec![(2_000_000, kind::OUTPUT, b"world\r\n".to_vec())],
        vec![
            (3_000_000, kind::OUTPUT, b"bye\r\n".to_vec()),
            event(
                3_500_000,
                r#"{"event":"end","reason":"exit","exit_status":0}"#,
            ),
        ],
    ]
}

fn check(data: &[u8]) -> Result<salsa_rec::Verified, ReadError> {
    verify(data, ID, |_| Ok(key()), |_| {})
}

fn invalid(data: &[u8]) -> String {
    match check(data) {
        Err(ReadError::Invalid(m)) => m,
        other => panic!("expected invalid, got {other:?}"),
    }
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
fn segments_seal_chain_and_verify() {
    let h = header(ID);
    let file = build(&h, &sample(), true);
    let v = check(&file).unwrap();
    assert!(v.complete);
    assert_eq!((v.segments, v.records, v.torn_tail_bytes), (4, 7, 0));
    assert_eq!(v.output_bytes, 2 + 7 + 7 + 5);
    assert_eq!(v.t_last_us, 3_500_000);
    assert_eq!(v.header, h);
    let segs = layout(&file);
    assert_eq!(segs.len(), 4);
    assert_eq!(file[segs[3].0 + 4 + 60], FLAG_LAST);

    let tamper = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut d = file.clone();
        f(&mut d);
        invalid(&d)
    };
    let seg = |k: usize| segs[k];
    // A bit flipped in a seal, an index and a prev.
    let m = tamper(&|d| d[seg(1).0 + 4 + 61 + 3] ^= 1);
    assert_eq!(m, "segment 1: the seal doesn't open");
    let m = tamper(&|d| d[seg(2).0 + 4 + 7] ^= 1);
    assert!(m.starts_with("segment 2: index 3, not 2"), "{m}");
    let m = tamper(&|d| d[seg(1).0 + 4 + 8 + 5] ^= 1);
    assert_eq!(m, "segment 1: prev isn't segment 0's hash");
    // A flipped flag bit.
    let m = tamper(&|d| d[seg(1).0 + 4 + 60] ^= 4);
    assert!(m.starts_with("segment 1: unknown flags"), "{m}");
    // The header's JSON changed, but still valid: segment 0 no longer follows it.
    let m = tamper(&|d| {
        let i = d.windows(9).position(|w| w == b"\"dev-ssh\"").unwrap();
        d[i + 1] = b'q';
    });
    assert_eq!(m, "segment 0: prev isn't the header's hash");
    // Removed, swapped, duplicated.
    let m = tamper(&|d| {
        d.drain(seg(1).0..seg(1).0 + seg(1).1);
    });
    assert!(m.starts_with("segment 1: index 2, not 1"), "{m}");
    let m = tamper(&|d| {
        let (a, b) = (seg(1), seg(2));
        let first = d[a.0..a.0 + a.1].to_vec();
        let second = d[b.0..b.0 + b.1].to_vec();
        d.splice(a.0..b.0 + b.1, second.into_iter().chain(first));
    });
    assert!(m.starts_with("segment 1: index 2, not 1"), "{m}");
    let m = tamper(&|d| {
        let s = seg(1);
        let piece = d[s.0..s.0 + s.1].to_vec();
        d.splice(s.0 + s.1..s.0 + s.1, piece);
    });
    assert!(m.starts_with("segment 2: index 1, not 2"), "{m}");
    // Bytes after the last segment.
    let m = tamper(&|d| d.extend_from_slice(&[0xab; 16]));
    assert_eq!(m, "data after the last segment (16 bytes)");
    // A len out of range is tampering even where the file is short.
    let m = tamper(&|d| d[seg(3).0..seg(3).0 + 4].copy_from_slice(&u32::MAX.to_be_bytes()));
    assert!(m.starts_with("segment 3: len"), "{m}");

    // The header: a wrong recording, an unknown key, another magic, another version, a bad len.
    let other = build(&header("s-ffffffffffffffffffffffff"), &sample(), true);
    let m = invalid(&other);
    assert!(
        m.starts_with("the header: the header names the recording"),
        "{m}"
    );
    let mut json = serde_json::to_value(&h).unwrap();
    json["extra"] = Value::from(1);
    let mut extra = b"SALSAREC\x00\x01".to_vec();
    let text = serde_json::to_vec(&json).unwrap();
    extra.extend_from_slice(&(text.len() as u32).to_be_bytes());
    extra.extend_from_slice(&text);
    let m = invalid(&extra);
    assert!(
        m.starts_with("the header: the header JSON is wrong") && m.contains("extra"),
        "{m}"
    );
    let m = tamper(&|d| d[0] = b'X');
    assert_eq!(m, "the header: the file doesn't start with SALSAREC");
    let m = tamper(&|d| d[9] = 2);
    assert_eq!(m, "the header: format version 2, not 1");
    let m = tamper(&|d| d[10..14].copy_from_slice(&20_000u32.to_be_bytes()));
    assert!(m.starts_with("the header: header_len 20000"), "{m}");
    let mut wrong_type = serde_json::to_value(&h).unwrap();
    wrong_type["cols"] = Value::from("80");
    let text = serde_json::to_vec(&wrong_type).unwrap();
    let mut d = b"SALSAREC\x00\x01".to_vec();
    d.extend_from_slice(&(text.len() as u32).to_be_bytes());
    d.extend_from_slice(&text);
    assert!(invalid(&d).starts_with("the header: the header JSON is wrong"));

    // A wrong data key opens no seal.
    let wrong = verify(
        &file,
        ID,
        |_| Ok(DataKey::from_bytes(&[8u8; 32]).unwrap()),
        |_| {},
    );
    assert!(matches!(wrong, Err(ReadError::Invalid(m)) if m == "segment 0: the seal doesn't open"));
    // A key that can't be had is the caller's error.
    let refused = verify(&file, ID, |_| Err(ReadError::Key("refused".into())), |_| {});
    assert!(matches!(refused, Err(ReadError::Key(m)) if m == "refused"));

    // Records that break the segment's rules.
    let bad_time = {
        let mut f = h.to_bytes();
        let mut sealer = Sealer::new(&key(), sha256(&f));
        let mut plain = Vec::new();
        encode_record(&mut plain, 50, kind::OUTPUT, b"x");
        sealer.seal(
            &plain,
            SegmentMeta {
                t_first_us: 0,
                t_last_us: 10,
                records: 1,
                last: true,
            },
            &mut f,
        );
        f
    };
    assert!(invalid(&bad_time).starts_with("segment 0: record 0's time 50 is outside 0–10"));
    let bad_count = {
        let mut f = h.to_bytes();
        let mut sealer = Sealer::new(&key(), sha256(&f));
        let mut plain = Vec::new();
        encode_record(&mut plain, 5, kind::OUTPUT, b"x");
        sealer.seal(
            &plain,
            SegmentMeta {
                t_first_us: 0,
                t_last_us: 10,
                records: 2,
                last: true,
            },
            &mut f,
        );
        f
    };
    assert_eq!(
        invalid(&bad_count),
        "segment 0: 1 records, but records says 2"
    );
    let bad_fill = {
        let mut f = h.to_bytes();
        let mut sealer = Sealer::new(&key(), sha256(&f));
        let mut plain = Vec::new();
        encode_record(&mut plain, 5, kind::OUTPUT, b"x");
        plain.extend_from_slice(b"junk");
        sealer.seal(
            &plain,
            SegmentMeta {
                t_first_us: 0,
                t_last_us: 10,
                records: 1,
                last: true,
            },
            &mut f,
        );
        f
    };
    assert_eq!(
        invalid(&bad_fill),
        "segment 0: the records end with 4 stray bytes"
    );
}

#[test]
fn records_round_trip_every_kind() {
    let gap = br#"{"viewer":"v-1","first":10,"count":5}"#.to_vec();
    let lost = br#"{"records":3,"bytes":300}"#.to_vec();
    let all: Vec<Rec> = vec![
        event(0, r#"{"event":"opened"}"#),
        (1, kind::OUTPUT, vec![0xff; MAX_OUTPUT_RECORD]),
        (2, kind::INPUT, vec![b'p'; MAX_RECORD as usize]),
        (3, kind::REDACTED, 17u32.to_be_bytes().to_vec()),
        (4, kind::RESIZE, vec![0, 100, 0, 30]),
        (5, kind::GAP, gap),
        (6, kind::LOST, lost),
        (7, 40, b"reserved kind".to_vec()),
        (8, kind::OUTPUT, Vec::new()),
        event(9, r#"{"event":"end","reason":"closed"}"#),
    ];
    let file = build(&header(ID), std::slice::from_ref(&all), true);
    let mut got: Vec<Rec> = Vec::new();
    let v = verify(
        &file,
        ID,
        |_| Ok(key()),
        |r: Record<'_>| got.push((r.t_us, r.kind, r.payload.to_vec())),
    )
    .unwrap();
    assert_eq!(got, all);
    assert_eq!(v.records, 10);
    assert_eq!(
        (v.input_bytes, v.redacted_bytes),
        (u64::from(MAX_RECORD), 17)
    );

    // Past the limits, or breaking a kind's rules.
    let breaks = |r: Rec, want: &str| {
        let m = invalid(&build(&header(ID), &[vec![r]], true));
        assert!(
            m.starts_with("segment 0: record 0") && m.contains(want),
            "{m} lacks {want}"
        );
    };
    breaks(
        (1, kind::OUTPUT, vec![0; MAX_OUTPUT_RECORD + 1]),
        "over 65536",
    );
    breaks((1, kind::REDACTED, vec![0; 3]), "not 4");
    breaks((1, kind::RESIZE, vec![0; 5]), "not 4");
    breaks(
        (1, kind::GAP, br#"{"viewer":"v","first":1}"#.to_vec()),
        "exactly",
    );
    breaks(
        (
            1,
            kind::GAP,
            br#"{"viewer":1,"first":1,"count":1}"#.to_vec(),
        ),
        "viewer",
    );
    breaks(
        (1, kind::LOST, br#"{"records":-1,"bytes":1}"#.to_vec()),
        "records",
    );
    breaks(
        (1, kind::EVENT, br#"{"name":"x"}"#.to_vec()),
        "no event name",
    );
    breaks(
        (1, kind::EVENT, b"not json".to_vec()),
        "isn't a JSON object",
    );
    // A record over MAX_RECORD, written by hand.
    let mut f = header(ID).to_bytes();
    let mut sealer = Sealer::new(&key(), sha256(&f));
    let mut plain = Vec::new();
    plain.extend_from_slice(&1u64.to_be_bytes());
    plain.push(kind::INPUT);
    plain.extend_from_slice(&(MAX_RECORD + 1).to_be_bytes());
    plain.extend_from_slice(&vec![0; MAX_RECORD as usize + 1]);
    sealer.seal(
        &plain,
        SegmentMeta {
            t_first_us: 1,
            t_last_us: 1,
            records: 1,
            last: true,
        },
        &mut f,
    );
    assert!(invalid(&f).contains("over 1048640"));
}

#[test]
fn torn_tails_are_not_tampering() {
    let file = build(&header(ID), &sample(), true);
    let segs = layout(&file);
    let (start, size) = segs[3];
    for cut in start + 1..start + size {
        let v = check(&file[..cut]).unwrap_or_else(|e| panic!("cut at {cut}: {e}"));
        assert!(!v.complete, "cut at {cut}");
        assert_eq!(v.torn_tail_bytes, (cut - start) as u64, "cut at {cut}");
        assert_eq!(v.segments, 3);
    }
    // A cut at a segment boundary: incomplete, with no torn bytes.
    let v = check(&file[..start]).unwrap();
    assert!(!v.complete);
    assert_eq!((v.segments, v.torn_tail_bytes), (3, 0));
    // An incomplete recording, still being written.
    let live = build(&header(ID), &sample()[..2], false);
    let v = check(&live).unwrap();
    assert_eq!((v.complete, v.segments), (false, 2));
    // A whole final segment that fails is tampering, not a tear.
    let mut d = file.clone();
    d[start + size - 1] ^= 1;
    assert_eq!(invalid(&d), "segment 3: the seal doesn't open");
    let mut d = live.clone();
    let last = *layout(&live).last().unwrap();
    d[last.0 + last.1 - 1] ^= 1;
    assert_eq!(invalid(&d), "segment 1: the seal doesn't open");
    // A header alone is an empty incomplete recording.
    let v = check(&header(ID).to_bytes()).unwrap();
    assert_eq!((v.complete, v.segments, v.torn_tail_bytes), (false, 0, 0));
    // A file cut inside its header is invalid.
    let h = header(ID).to_bytes();
    assert!(invalid(&h[..h.len() - 1]).starts_with("the header: the file ends inside the header"));
}

fn cast_of(segments: &[Vec<Rec>], complete: bool) -> (Value, Vec<Value>) {
    let file = build(&header(ID), segments, complete);
    let (cast, _) = export_cast(&file, ID, |_| Ok(key())).unwrap();
    let text = String::from_utf8(cast).unwrap();
    assert!(text.ends_with('\n'));
    let mut lines = text
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap());
    let head = lines.next().unwrap();
    (head, lines.collect())
}

#[test]
fn cast_export_follows_asciicast_v2() {
    let euro = "€".as_bytes();
    let recs = vec![
        event(0, r#"{"event":"opened"}"#),
        (100, kind::OUTPUT, [b"a".as_slice(), &euro[..1]].concat()),
        (
            200,
            kind::OUTPUT,
            [&euro[1..], b"b\xff".as_slice()].concat(),
        ),
        // Written late: recorded after later records, with its own time.
        (1_500_000, kind::INPUT, b"echo hi".to_vec()),
        (1_000_000, kind::RESIZE, vec![0, 100, 0, 30]),
        (1_400_000, kind::INPUT, b"\r".to_vec()),
        (1_400_000, kind::REDACTED, 9u32.to_be_bytes().to_vec()),
        (
            1_600_000,
            kind::LOST,
            br#"{"records":2,"bytes":40}"#.to_vec(),
        ),
        event(1_700_000, r#"{"event":"input_frozen","lag_ms":30512}"#),
        event(1_800_000, r#"{"event":"input_resumed","lag_ms":2000}"#),
        (
            1_850_000,
            kind::GAP,
            br#"{"viewer":"v","first":1,"count":2}"#.to_vec(),
        ),
        (1_900_000, 40, b"unknown".to_vec()),
        event(
            2_000_000,
            r#"{"event":"end","reason":"exit","exit_status":0}"#,
        ),
    ];
    // In segments the recorder would write: bounds are each segment's min and max.
    let (head, events) = cast_of(&[recs[..4].to_vec(), recs[4..].to_vec()], true);
    assert_eq!(
        head,
        serde_json::json!({"version": 2, "width": 80, "height": 24, "timestamp": 1_793_966_400,
            "title": "dev-ssh · s-0123456789abcdef01234567", "env": {"TERM": "xterm-256color"}})
    );
    let keys: Vec<&String> = head.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["version", "width", "height", "timestamp", "title", "env"]
    );
    let want = serde_json::json!([
        [0.0001, "o", "a"],
        [0.0002, "o", "€b\u{FFFD}"],
        [1, "r", "100x30"],
        [1.4, "i", "\r"],
        [1.4, "m", "input redacted (9 bytes)"],
        [1.5, "i", "echo hi"],
        [1.6, "m", "recording lost 2 records (40 bytes)"],
        [1.7, "m", "input paused: the recording was 30 s behind"],
        [1.8, "m", "input resumed"],
    ]);
    assert_eq!(Value::Array(events), want);

    // An incomplete sequence at the very end is one U+FFFD; an incomplete recording just ends.
    let (_, events) = cast_of(
        &[vec![
            event(0, r#"{"event":"opened"}"#),
            (5, kind::OUTPUT, euro[..2].to_vec()),
        ]],
        false,
    );
    assert_eq!(
        Value::Array(events),
        serde_json::json!([[0.000005, "o", "\u{FFFD}"]])
    );

    // An invalid recording exports nothing.
    let mut file = build(&header(ID), &sample(), true);
    let n = file.len();
    file[n - 1] ^= 1;
    assert!(matches!(
        export_cast(&file, ID, |_| Ok(key())),
        Err(ReadError::Invalid(_))
    ));
}

#[test]
fn jsonl_export_is_byte_exact() {
    let mut recs = vec![event(0, r#"{"event":"opened"}"#)];
    // Every byte value, in outputs and inputs, and the other kinds.
    let every: Vec<u8> = (0..=255u8).collect();
    recs.push((10, kind::OUTPUT, every.clone()));
    recs.push((20, kind::INPUT, every.iter().rev().copied().collect()));
    recs.push((30, kind::REDACTED, 5u32.to_be_bytes().to_vec()));
    recs.push((40, kind::RESIZE, vec![0, 120, 0, 40]));
    recs.push((
        50,
        kind::GAP,
        br#"{"viewer":"v-2","first":7,"count":3}"#.to_vec(),
    ));
    recs.push((60, kind::LOST, br#"{"records":1,"bytes":13}"#.to_vec()));
    // A kind the reader doesn't know: one of the desktops' reserved kinds that is still
    // unused (33 became `cursor`).
    recs.push((70, 47, vec![0, 1, 2, 250]));
    recs.push(event(
        80,
        r#"{"event":"end","reason":"open_failed","code":"auth_failed"}"#,
    ));
    let file = build(&header(ID), &[recs[..3].to_vec(), recs[3..].to_vec()], true);
    let (out, _) = export_jsonl(&file, ID, |_| Ok(key())).unwrap();
    let text = String::from_utf8(out).unwrap();
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), recs.len() + 2);
    // The header, verbatim, keys in order.
    assert_eq!(
        lines[0]["header"],
        serde_json::to_value(header(ID)).unwrap()
    );
    let keys: Vec<&String> = lines[0]["header"].as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "recording",
            "kind",
            "target",
            "ssh_user",
            "principal",
            "started_at",
            "cols",
            "rows",
            "mode",
            "input",
            "freeze_after_s",
            "key"
        ]
    );
    let b64 = |v: &Value| {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD
            .decode(v.as_str().unwrap())
            .unwrap()
    };
    assert_eq!(
        lines[1],
        serde_json::json!({"t_us": 0, "kind": "event", "event": "opened"})
    );
    assert_eq!(lines[2]["kind"], "output");
    assert_eq!(b64(&lines[2]["data"]), recs[1].2);
    assert_eq!(lines[3]["kind"], "input");
    assert_eq!(b64(&lines[3]["data"]), recs[2].2);
    assert_eq!(
        lines[4],
        serde_json::json!({"t_us": 30, "kind": "redacted", "bytes": 5})
    );
    assert_eq!(
        lines[5],
        serde_json::json!({"t_us": 40, "kind": "resize", "cols": 120, "rows": 40})
    );
    assert_eq!(
        lines[6],
        serde_json::json!({"t_us": 50, "kind": "gap", "viewer": "v-2", "first": 7, "count": 3})
    );
    assert_eq!(
        lines[7],
        serde_json::json!({"t_us": 60, "kind": "lost", "records": 1, "bytes": 13})
    );
    assert_eq!(lines[8]["kind"], 47);
    assert_eq!(b64(&lines[8]["data"]), recs[7].2);
    assert_eq!(
        lines[9],
        serde_json::json!({"t_us": 80, "kind": "event", "event": "end", "reason": "open_failed", "code": "auth_failed"})
    );
    assert_eq!(
        lines[10],
        serde_json::json!({"end": {"state": "complete", "segments": 2, "records": 9, "torn_tail_bytes": 0}})
    );
    // Standard base64 with padding.
    assert!(
        lines[2]["data"].as_str().unwrap().contains('+')
            || lines[2]["data"].as_str().unwrap().contains('/')
    );
    assert!(lines[2]["data"].as_str().unwrap().ends_with('='));

    // An incomplete recording's end line, and an invalid one exports nothing.
    let torn = &file[..file.len() - 3];
    let text = String::from_utf8(export_jsonl(torn, ID, |_| Ok(key())).unwrap().0).unwrap();
    let end: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    assert_eq!(end["end"]["state"], "incomplete");
    assert_eq!(end["end"]["segments"], 1);
    assert!(end["end"]["torn_tail_bytes"].as_u64().unwrap() > 0);
    let mut bad = file.clone();
    bad.extend_from_slice(b"x");
    assert!(matches!(
        export_jsonl(&bad, ID, |_| Ok(key())),
        Err(ReadError::Invalid(_))
    ));
}

#[test]
fn scan_reads_plaintext_fields_only() {
    let file = build(&header(ID), &sample(), true);
    let mut cur = std::io::Cursor::new(&file);
    let s = salsa_rec::scan(&mut cur, ID).unwrap().unwrap();
    assert_eq!(
        (s.complete, s.segments, s.t_last_us, s.bytes),
        (true, 4, 3_500_000, file.len() as u64)
    );
    let cut = &file[..file.len() - 5];
    let s = salsa_rec::scan(&mut std::io::Cursor::new(cut), ID)
        .unwrap()
        .unwrap();
    assert_eq!((s.complete, s.segments, s.t_last_us), (false, 3, 2_000_000));
    let e = salsa_rec::scan(&mut std::io::Cursor::new(&file[..10]), ID)
        .unwrap()
        .unwrap_err();
    assert!(e.contains("shorter than a header"), "{e}");
    let e = salsa_rec::scan(
        &mut std::io::Cursor::new(&file),
        "s-ffffffffffffffffffffffff",
    )
    .unwrap()
    .unwrap_err();
    assert!(e.contains("names the recording"), "{e}");
}
