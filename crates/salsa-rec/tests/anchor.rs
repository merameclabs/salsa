//! The anchor format's required tests.

use ring::signature::{Ed25519KeyPair, KeyPair};
use salsa_rec::anchor::{
    ANCHOR_MESSAGE_LEN, ANCHOR_MESSAGE_PREFIX, Anchor, Hash, Leaf, Line, Log, LogError, ZERO,
    audit_path, check_recording, check_spool, compare_witness, hex, kid_of, leaf_hash, parse_log,
    read_log, tree_hash, verify_log, verify_path,
};
use salsa_rec::{
    DataKey, Header, HeaderKey, Sealer, SegmentMeta, encode_record, encode_wrapped, kind,
    recording_path, sha256, verify,
};
use serde_json::Value;

const A: &str = "s-aaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "s-bbbbbbbbbbbbbbbbbbbbbbbb";
const C: &str = "s-cccccccccccccccccccccccc";

fn h(n: u8) -> Hash {
    [n; 32]
}

fn node(l: &Hash, r: &Hash) -> Hash {
    let mut d = vec![1u8];
    d.extend_from_slice(l);
    d.extend_from_slice(r);
    sha256(&d)
}

#[test]
fn merkle_trees_and_proofs_follow_rfc_9162() {
    let l: Vec<Hash> = (0..8u8).map(|i| leaf_hash(&[i])).collect();
    // By hand from §2.1.1.
    assert_eq!(tree_hash(&[]), sha256(b""));
    assert_eq!(leaf_hash(b"x"), sha256(b"\x00x"));
    assert_eq!(tree_hash(&l[..1]), l[0]);
    assert_eq!(tree_hash(&l[..2]), node(&l[0], &l[1]));
    assert_eq!(tree_hash(&l[..3]), node(&node(&l[0], &l[1]), &l[2]));
    let four = node(&node(&l[0], &l[1]), &node(&l[2], &l[3]));
    assert_eq!(tree_hash(&l[..5]), node(&four, &l[4]));
    let right = node(&node(&l[4], &l[5]), &node(&l[6], &l[7]));
    assert_eq!(tree_hash(&l[..8]), node(&four, &right));

    for n in 1..=33usize {
        let leaves: Vec<Hash> = (0..n)
            .map(|i| leaf_hash(&(i as u32).to_be_bytes()))
            .collect();
        let root = tree_hash(&leaves);
        for m in 0..n {
            let path = audit_path(m, &leaves);
            let (i, size) = (m as u64, n as u64);
            assert!(
                verify_path(&leaves[m], i, size, &path, &root),
                "leaf {m} of {n}"
            );
            assert!(!verify_path(&leaf_hash(b"other"), i, size, &path, &root));
            assert!(!verify_path(&leaves[m], i, size, &path, &h(9)));
            if n > 1 {
                assert!(!verify_path(&leaves[m], (i + 1) % size, size, &path, &root));
                let mut bad = path.clone();
                bad[0][0] ^= 1;
                assert!(!verify_path(&leaves[m], i, size, &bad, &root), "{m} of {n}");
            }
            assert!(!verify_path(&leaves[m], size, size, &path, &root));
        }
    }
}

fn anchor_at_limits() -> Anchor {
    Anchor {
        v: 1,
        seq: u64::MAX,
        time_ms: 0x0102_0304_0506_0708,
        prev: h(0xaa),
        root: h(0xbb),
        size: u32::MAX,
        audit_seq: u64::MAX - 1,
        audit_hash: h(0xcc),
        kid: "ak-0123456789abcdef".into(),
        sig: vec![0x5a; 64],
    }
}

#[test]
fn anchor_messages_encode_exactly() {
    let a = anchor_at_limits();
    let m = a.message();
    assert_eq!(m.len(), ANCHOR_MESSAGE_LEN);
    assert_eq!(ANCHOR_MESSAGE_LEN, 138);
    assert_eq!(&m[..13], b"salsa-anchor\0");
    assert_eq!(&m[..13], ANCHOR_MESSAGE_PREFIX);
    assert_eq!(m[13], 1);
    assert_eq!(&m[14..22], &[0xff; 8]);
    assert_eq!(&m[22..30], &[1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(&m[30..62], &[0xaa; 32]);
    assert_eq!(&m[62..94], &[0xbb; 32]);
    assert_eq!(&m[94..98], &[0xff; 4]);
    assert_eq!(&m[98..106], &(u64::MAX - 1).to_be_bytes());
    assert_eq!(&m[106..138], &[0xcc; 32]);
    // kid and sig aren't signed or hashed.
    let mut other = a.clone();
    other.kid = "ak-ffffffffffffffff".into();
    other.sig = vec![0; 64];
    assert_eq!(other.message(), m);
    assert_eq!(a.hash(), sha256(&m));

    // The JSON: keys in order, compact, and a round trip.
    let json = a.to_json();
    assert!(
        json.starts_with(r#"{"v":1,"seq":18446744073709551615,"time_ms":"#),
        "{json}"
    );
    let v: Value = serde_json::from_str(&json).unwrap();
    let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "v",
            "seq",
            "time_ms",
            "prev",
            "root",
            "size",
            "audit_seq",
            "audit_hash",
            "kid",
            "sig"
        ]
    );
    assert_eq!(v["prev"], hex(&h(0xaa)));
    assert_eq!(v["sig"].as_str().unwrap().len(), 86);
    assert_eq!(Anchor::from_value(&v).unwrap(), a);
    // Out of order, a missing or extra key, or a wrong type is refused.
    let mut swapped: serde_json::Map<String, Value> = serde_json::Map::new();
    swapped.insert("seq".into(), v["seq"].clone());
    for (k, x) in v.as_object().unwrap() {
        if k != "seq" {
            swapped.insert(k.clone(), x.clone());
        }
    }
    assert!(Anchor::from_value(&Value::Object(swapped)).is_err());
    for (k, x) in [
        ("v", Value::from(2)),
        ("seq", Value::from(-1)),
        ("prev", Value::from("AA".repeat(32))),
        ("sig", Value::from("x")),
        ("size", Value::from(u64::from(u32::MAX) + 1)),
    ] {
        let mut bad = v.clone();
        bad[k] = x;
        assert!(Anchor::from_value(&bad).is_err(), "{k}");
    }
    // audit_seq 0 goes with 64 zeros, and only it.
    let mut empty = a.clone();
    empty.audit_seq = 0;
    assert!(Anchor::from_value(&serde_json::from_str(&empty.to_json()).unwrap()).is_err());
    empty.audit_hash = ZERO;
    assert!(Anchor::from_value(&serde_json::from_str(&empty.to_json()).unwrap()).is_ok());

    // The next anchor's prev is this one's hash.
    let mut a = a;
    a.seq = 41;
    let next = Line::unsigned(Some(&a), 5, vec![], 3, h(1));
    assert_eq!(next.anchor.prev, a.hash());
    assert_eq!(next.anchor.seq, 42);
    let first = Line::unsigned(None, 5, vec![], 3, h(1));
    assert_eq!((first.anchor.seq, first.anchor.prev), (1, ZERO));
    assert_eq!(first.anchor.root, sha256(b""));
}

struct Key(Ed25519KeyPair);

impl Key {
    fn new(seed: u8) -> Self {
        Self(Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap())
    }

    fn public(&self) -> [u8; 32] {
        self.0.public_key().as_ref().try_into().unwrap()
    }

    fn sign(&self, line: &mut Line) {
        line.anchor.kid = kid_of(&self.public());
        line.anchor.sig = self.0.sign(&line.anchor.message()).as_ref().to_vec();
    }
}

fn leaf(id: &str, index: u64, segment: Hash) -> Leaf {
    Leaf {
        recording: id.into(),
        index,
        segment,
    }
}

/// A signed log of anchors, each holding `leaves` and an audit head.
fn signed(key: &Key, anchors: Vec<(Vec<Leaf>, u64)>) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    for (leaves, audit_seq) in anchors {
        let audit_hash = if audit_seq == 0 {
            ZERO
        } else {
            h(audit_seq as u8)
        };
        let mut line = Line::unsigned(
            out.last().map(|l| &l.anchor),
            1000,
            leaves,
            audit_seq,
            audit_hash,
        );
        key.sign(&mut line);
        out.push(line);
    }
    out
}

fn text(lines: &[Line]) -> Vec<u8> {
    lines
        .iter()
        .map(Line::to_line)
        .collect::<String>()
        .into_bytes()
}

fn good_log(key: &Key) -> Vec<Line> {
    signed(
        key,
        vec![
            (vec![leaf(B, 0, h(1)), leaf(A, 2, h(2))], 0),
            (vec![], 3),
            (vec![leaf(A, 5, h(3)), leaf(C, 1, h(4))], 3),
            (vec![leaf(B, 4, h(5))], 7),
        ],
    )
}

/// The first error reading and checking `data`.
fn broken(data: &[u8], key: &Key) -> String {
    match read_log(data, &key.public()) {
        Ok(_) => panic!("the log verified: {}", String::from_utf8_lossy(data)),
        Err(e) => e.to_string(),
    }
}

#[test]
fn anchor_logs_verify_and_name_what_breaks() {
    let key = Key::new(1);
    let lines = good_log(&key);
    let data = text(&lines);
    let log = parse_log(&data).unwrap();
    assert_eq!(log.lines, lines);
    verify_log(&log, &key.public()).unwrap();
    let last = log.last().unwrap();
    assert_eq!((last.seq, last.audit_seq, last.audit_hash), (4, 7, h(7)));
    let newest = log.newest_leaves();
    assert_eq!(newest[A].anchor, 3);
    assert_eq!(newest[A].index, 5);
    assert_eq!(newest[B].index, 4);
    // Leaves are stored sorted.
    assert_eq!(lines[0].leaves[0].recording, A);

    // A torn final line is ignored.
    let mut torn = data.clone();
    let tail = br#"{"anchor":{"v":1,"seq":"#;
    torn.extend_from_slice(tail);
    let log = parse_log(&torn).unwrap();
    assert_eq!((log.lines.len(), log.torn_bytes), (4, tail.len()));
    verify_log(&log, &key.public()).unwrap();
    assert_eq!(parse_log(b"").unwrap(), Log::default());

    // A line that doesn't parse names the line.
    let mut bad = data.clone();
    bad.splice(0..1, *b"[");
    assert!(
        broken(&bad, &key).starts_with("the anchor log: line 1: "),
        "{}",
        broken(&bad, &key)
    );

    // A changed field: the signature fails.
    let mut l = lines.clone();
    l[1].anchor.time_ms += 1;
    // (Each later prev follows, as an attacker without the key would make it.)
    for i in 2..l.len() {
        l[i].anchor.prev = l[i - 1].anchor.hash();
    }
    assert_eq!(
        broken(&text(&l), &key),
        "anchor 2: the signature doesn't verify"
    );
    let mut l = lines.clone();
    l[1].anchor.time_ms += 1;
    // Left as it was, the next prev breaks the chain, which the edge checks at start; every rule
    // of anchor 2 comes before anchor 3's, so verification names anchor 2.
    assert_eq!(
        broken(&text(&l), &key),
        "anchor 2: the signature doesn't verify"
    );
    assert_eq!(
        parse_log(&text(&l)).unwrap_err().to_string(),
        "anchor 3: prev isn't anchor 2's hash"
    );

    // Removed, reordered and duplicated lines.
    let mut l = lines.clone();
    l.remove(1);
    assert!(broken(&text(&l), &key).starts_with("anchor 3: it is on line 2"));
    let mut l = lines.clone();
    l.swap(1, 2);
    assert!(broken(&text(&l), &key).starts_with("anchor 3: it is on line 2"));
    let mut l = lines.clone();
    l.insert(2, l[1].clone());
    assert!(broken(&text(&l), &key).starts_with("anchor 2: it is on line 3"));
    let mut l = lines.clone();
    l.remove(0);
    assert!(broken(&text(&l), &key).starts_with("anchor 2: it is on line 1"));

    // Two servers that read the log at anchor 2 and each append to it: refused, with what it looks
    // like. A repeated line, above, isn't that; nor does a signed fork pass.
    let mut l = lines.clone();
    let mut second = l[2].clone();
    second.anchor.time_ms += 1;
    key.sign(&mut second);
    l.insert(3, second);
    let fork = "anchor 3: it is on line 4: anchors run 1, 2, … with no gap; it and the anchor on \
                line 3 both follow anchor 2, as when two servers ran on this state directory at once";
    assert_eq!(broken(&text(&l), &key), fork);
    assert_eq!(parse_log(&text(&l)).unwrap_err().to_string(), fork);
    let mut l = lines.clone();
    l.insert(2, l[1].clone());
    assert!(!broken(&text(&l), &key).contains("two servers"));

    // Another key, or another kid.
    let other = Key::new(2);
    assert!(broken(&data, &other).starts_with("anchor 1: kid "));
    let mut l = lines.clone();
    l[0].anchor.kid = "ak-0000000000000000".into();
    assert!(broken(&text(&l), &key).starts_with("anchor 1: kid ak-0000000000000000"));

    // A bad root; unsorted or repeated leaves; a size that isn't the leaves'.
    let resign = |l: &mut Vec<Line>| {
        for i in 0..l.len() {
            if i > 0 {
                l[i].anchor.prev = l[i - 1].anchor.hash();
            }
            key.sign(&mut l[i]);
        }
    };
    let mut l = lines.clone();
    l[2].anchor.root = h(9);
    resign(&mut l);
    assert_eq!(
        broken(&text(&l), &key),
        "anchor 3: root isn't the Merkle tree hash of its leaves"
    );
    let mut l = lines.clone();
    l[2].leaves.swap(0, 1);
    resign(&mut l);
    assert!(broken(&text(&l), &key).contains("aren't sorted"));
    let mut l = lines.clone();
    l[2].leaves[1].recording = A.into();
    resign(&mut l);
    assert!(broken(&text(&l), &key).contains("aren't sorted"));
    let mut l = lines.clone();
    l[2].leaves.pop();
    resign(&mut l);
    assert_eq!(broken(&text(&l), &key), "anchor 3: size 2, but 1 leaves");

    // A falling index, or a falling audit_seq; a repeated audit_seq with another hash.
    let falling = signed(
        &key,
        vec![(vec![leaf(A, 4, h(1))], 0), (vec![leaf(A, 4, h(2))], 0)],
    );
    assert!(
        broken(&text(&falling), &key).starts_with(&format!("anchor 2: {A}'s index 4 isn't past 4"))
    );
    let falling = signed(&key, vec![(vec![], 5), (vec![leaf(A, 0, h(1))], 4)]);
    assert_eq!(
        broken(&text(&falling), &key),
        "anchor 2: audit_seq fell from 5 to 4"
    );
    let mut l = signed(&key, vec![(vec![], 5), (vec![leaf(A, 0, h(1))], 5)]);
    l[1].anchor.audit_hash = h(8);
    resign(&mut l);
    assert!(broken(&text(&l), &key).starts_with("anchor 2: audit entry 5 has another hash"));

    // An empty anchor: no leaf, and the audit head didn't move.
    let empty = signed(&key, vec![(vec![], 0)]);
    assert!(broken(&text(&empty), &key).starts_with("anchor 1: it holds nothing new"));
    let empty = signed(&key, vec![(vec![], 2), (vec![], 2)]);
    assert!(broken(&text(&empty), &key).starts_with("anchor 2: it holds nothing new"));
}

const REC: &str = "s-0123456789abcdef01234567";

fn data_key() -> DataKey {
    DataKey::from_bytes(&[7u8; 32]).unwrap()
}

fn header() -> Header {
    Header {
        recording: REC.into(),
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

/// A complete recording whose segment `i` holds the output `texts[i]`; and where each segment
/// starts.
fn recording(texts: &[&str]) -> (Vec<u8>, Vec<usize>) {
    let mut file = header().to_bytes();
    let mut sealer = Sealer::new(&data_key(), sha256(&file));
    let mut starts = Vec::new();
    for (i, t) in texts.iter().enumerate() {
        let mut plain = Vec::new();
        encode_record(&mut plain, i as u64, kind::OUTPUT, t.as_bytes());
        let meta = SegmentMeta {
            t_first_us: i as u64,
            t_last_us: i as u64,
            records: 1,
            last: i == texts.len() - 1,
        };
        starts.push(file.len());
        sealer.seal(&plain, meta, &mut file);
    }
    (file, starts)
}

fn hashes(file: &[u8]) -> Vec<Hash> {
    verify(file, REC, |_| Ok(data_key()), |_| {})
        .unwrap()
        .segment_hashes
}

#[test]
fn recordings_are_checked_against_their_anchors() {
    let key = Key::new(3);
    let texts = ["zero", "one", "two", "three", "four"];
    let (file, starts) = recording(&texts);
    let segs = hashes(&file);
    assert_eq!(segs.len(), 5);
    let lines = signed(
        &key,
        vec![
            (vec![leaf(REC, 1, segs[1]), leaf(A, 0, h(1))], 0),
            (vec![leaf(REC, 4, segs[4])], 0),
        ],
    );
    let log = parse_log(&text(&lines)).unwrap();
    verify_log(&log, &key.public()).unwrap();

    // It agrees: anchored_segments, the anchor, and proofs that hold.
    let got = check_recording(&log, REC, &segs).unwrap();
    assert_eq!((got.anchored_segments, got.anchor), (5, Some(2)));
    assert_eq!(got.proofs.len(), 2);
    for p in &got.proofs {
        let line = &log.lines[p.anchor as usize - 1];
        let l = &line.leaves[p.leaf];
        assert_eq!(
            (p.index, p.segment, p.size),
            (l.index, l.segment, line.anchor.size)
        );
        assert!(verify_path(
            &l.hash(),
            p.leaf as u64,
            u64::from(p.size),
            &p.path,
            &line.anchor.root
        ));
    }
    assert_eq!(
        got.proofs[0].to_value()["path"].as_array().unwrap().len(),
        1
    );
    // A recording no anchor holds.
    let none = check_recording(&log, B, &[]).unwrap();
    assert_eq!(
        (none.anchored_segments, none.anchor, none.proofs.len()),
        (0, None, 0)
    );

    // Rewritten with the node's keys: the format's rules accept it, the anchors don't.
    let texts2 = ["zero", "one", "TWO", "three", "four"];
    let (forged, _) = recording(&texts2);
    let forged_segs = hashes(&forged);
    assert_eq!(forged_segs[1], segs[1]);
    assert_eq!(
        check_recording(&log, REC, &forged_segs).unwrap_err(),
        "segment 4 isn't the one anchor 2 holds"
    );
    // Only the older leaf's segment changed.
    let (forged, _) = recording(&["zero", "ONE", "two", "three", "four"]);
    assert_eq!(
        check_recording(&log, REC, &hashes(&forged)).unwrap_err(),
        "segment 1 isn't the one anchor 1 holds"
    );
    // Cut at a segment boundary: the format's check says incomplete, the anchors say cut.
    let cut = &file[..starts[3]];
    assert_eq!(
        check_recording(&log, REC, &hashes(cut)).unwrap_err(),
        "the recording ends before segment 4, which anchor 2 holds"
    );
    // Cut inside the last segment.
    let cut = &file[..file.len() - 3];
    assert_eq!(hashes(cut).len(), 4);
    assert_eq!(
        check_recording(&log, REC, &hashes(cut)).unwrap_err(),
        "the recording ends before segment 4, which anchor 2 holds"
    );

    // The spool, with no key: each file chains and holds its leaves; a missing one is named.
    let dir = std::env::temp_dir().join(format!("salsa-rec-anchor-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = recording_path(&dir, REC);
    std::fs::write(&path, &file).unwrap();
    let (n, errors) = check_spool(&dir, &log);
    assert_eq!(n, 2);
    assert_eq!(
        errors,
        [format!(
            "recording {A} is missing, but anchor 1 holds its segment 0"
        )]
    );
    let (forged, _) = recording(&texts2);
    std::fs::write(&path, &forged).unwrap();
    assert!(check_spool(&dir, &log).1.contains(&format!(
        "recording {REC}: segment 4 isn't the one anchor 2 holds"
    )));
    std::fs::write(&path, &file[..starts[2]]).unwrap();
    assert!(check_spool(&dir, &log).1.contains(&format!(
        "recording {REC}: the recording ends before segment 4, which anchor 2 holds"
    )));
    // A segment whose prev doesn't follow: the chain breaks without the key.
    let mut broken = file.clone();
    broken[starts[2] + 12] ^= 1;
    std::fs::write(&path, &broken).unwrap();
    assert!(check_spool(&dir, &log).1.contains(&format!(
        "recording {REC}: segment 2 doesn't continue the chain"
    )));
    std::fs::write(&path, b"SALSAREX").unwrap();
    let errors = check_spool(&dir, &log).1;
    assert!(
        errors
            .iter()
            .any(|e| e.starts_with(&format!("recording {REC}: the header can't be read: "))),
        "{errors:?}"
    );
    std::fs::remove_file(&path).unwrap();
    let errors = check_spool(&dir, &log).1;
    assert!(errors.contains(&format!(
        "recording {REC} is missing, but anchor 2 holds its segment 4"
    )));
    std::fs::remove_dir_all(&dir).unwrap();
}

fn witness_text(anchors: &[&Anchor]) -> Vec<u8> {
    anchors
        .iter()
        .map(|a| a.to_json() + "\n")
        .collect::<String>()
        .into_bytes()
}

#[test]
fn witness_copies_are_compared_with_the_log() {
    let key = Key::new(4);
    let lines = good_log(&key);
    let log = parse_log(&text(&lines)).unwrap();
    let a: Vec<&Anchor> = lines.iter().map(|l| &l.anchor).collect();
    let cmp = |w: &[u8]| compare_witness(w, &log, &key.public());

    // Identical, with a repeat (a restart), and a torn final line; and a shorter copy.
    let mut w = witness_text(&[a[0], a[1], a[1], a[2], a[3]]);
    w.extend_from_slice(b"{\"v\":1");
    let got = cmp(&w).unwrap();
    assert_eq!((got.last_seq, got.repeats), (4, 1));
    let got = cmp(&witness_text(&[a[0], a[1]])).unwrap();
    assert_eq!((got.last_seq, got.repeats), (2, 0));
    assert_eq!(cmp(b"").unwrap().last_seq, 0);

    // Another anchor numbered 3, as a remade log signed with the node's key makes it.
    let remade = signed(
        &key,
        vec![(vec![leaf(A, 9, h(9))], 0), (vec![], 1), (vec![], 2)],
    );
    let w = witness_text(&[a[0], a[1], &remade[2].anchor]);
    assert_eq!(cmp(&w).unwrap_err(), "anchor 3 differs from the witness's");
    // Two anchors with one seq: a log that was remade after the witness had its anchors.
    let w = witness_text(&[a[0], a[1], &remade[0].anchor]);
    assert_eq!(
        cmp(&w).unwrap_err(),
        "the witness holds two different anchors numbered 1"
    );
    // A gap.
    let w = witness_text(&[a[0], a[2]]);
    assert_eq!(cmp(&w).unwrap_err(), "the witness skips from anchor 1 to 3");
    // An anchor the local log lacks: the log was rolled back.
    let short = parse_log(&text(&lines[..2])).unwrap();
    let w = witness_text(&a);
    assert_eq!(
        compare_witness(&w, &short, &key.public()).unwrap_err(),
        "the witness holds anchor 3, which the local log lacks"
    );
    // A bad signature, or a line that isn't an anchor.
    let mut forged = a[1].clone();
    forged.time_ms += 1;
    let w = witness_text(&[a[0], &forged]);
    assert_eq!(
        cmp(&w).unwrap_err(),
        "the witness: line 2: the signature doesn't verify"
    );
    let mut w = witness_text(&[a[0]]);
    w.extend_from_slice(b"{\"seq\":2}\n");
    assert!(cmp(&w).unwrap_err().starts_with("the witness: line 2: "));
    assert!(matches!(parse_log(b"x\n"), Err(LogError::Line(1, _))));
}
