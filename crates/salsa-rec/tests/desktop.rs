//! Desktop recordings' required test.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use salsa_rec::{
    DESKTOP_KIND, DataKey, Header, HeaderKey, MAX_RECORD, ReadError, Sealer, SegmentMeta,
    encode_record, encode_wrapped, export_cast, export_jsonl, kind, sha256, verify,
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
        target: "dev-vnc".into(),
        ssh_user: String::new(),
        principal: "dev".into(),
        user: None,
        started_at: "2026-11-10T12:00:00Z".into(),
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

fn build(records: &[Rec]) -> Vec<u8> {
    let mut file = header().to_bytes();
    let mut sealer = Sealer::new(&key(), sha256(&file));
    let mut plain = Vec::new();
    for (t, k, p) in records {
        encode_record(&mut plain, *t, *k, p);
    }
    let meta = SegmentMeta {
        t_first_us: records.iter().map(|r| r.0).min().unwrap(),
        t_last_us: records.iter().map(|r| r.0).max().unwrap(),
        records: records.len() as u32,
        last: true,
    };
    sealer.seal(&plain, meta, &mut file);
    file
}

fn event(t: u64, json: Value) -> Rec {
    (t, kind::EVENT, serde_json::to_vec(&json).unwrap())
}

#[test]
fn desktop_recordings_verify_and_export() {
    // An Epoch, a CursorShape, then the end.
    let epoch = vec![1, 1, 1, 1, 2, 5, b's', b't', b'a', b'r', b't'];
    let cursor = vec![1, 1, 1, 0, 2, 1, 0, 3, 1, 0, 4, 1, 0, 5, 0];
    let records = vec![
        event(0, json!({"event": "opened"})),
        (10, kind::DISPLAY, epoch.clone()),
        (11, kind::CURSOR, cursor.clone()),
        (20, kind::DISPLAY, vec![0xAB; MAX_RECORD as usize]),
        event(30, json!({"event": "end", "reason": "closed"})),
    ];
    let file = build(&records);
    let mut seen = Vec::new();
    let v = verify(&file, ID, |_| Ok(key()), |r| seen.push(r.kind)).unwrap();
    assert!(v.complete);
    assert_eq!(v.header.kind, "desktop");
    assert_eq!(
        (v.header.cols, v.header.rows, v.header.ssh_user.as_str()),
        (0, 0, "")
    );
    assert_eq!(seen, [kind::EVENT, 32, 33, 32, kind::EVENT]);

    // An empty payload is a payload error.
    for k in [kind::DISPLAY, kind::CURSOR] {
        let bad = build(&[event(0, json!({"event": "opened"})), (1, k, vec![])]);
        match verify(&bad, ID, |_| Ok(key()), |_| {}) {
            Err(ReadError::Invalid(m)) => assert!(m.contains("record 1"), "{m}"),
            other => panic!("kind {k}: {other:?}"),
        }
    }

    // JSONL names them, with their bytes in base64.
    let (jsonl, _) = export_jsonl(&file, ID, |_| Ok(key())).unwrap();
    let lines: Vec<Value> = String::from_utf8(jsonl)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines[0]["header"]["kind"], "desktop");
    assert_eq!(
        lines[2],
        json!({"t_us": 10, "kind": "display", "data": STANDARD.encode(&epoch)})
    );
    assert_eq!(
        lines[3],
        json!({"t_us": 11, "kind": "cursor", "data": STANDARD.encode(&cursor)})
    );
    assert_eq!(lines[4]["kind"], "display");

    // export_cast refuses a desktop recording.
    match export_cast(&file, ID, |_| Ok(key())) {
        Err(ReadError::NoExport(m)) => assert_eq!(m, "a desktop recording has no asciicast"),
        other => panic!("{:?}", other.map(|(_, v)| v.records)),
    }
}
