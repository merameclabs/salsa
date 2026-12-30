//! Agent recordings' required tests.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use salsa_rec::{
    AGENT_COLS, AGENT_ROWS, CallHead, DataKey, Header, HeaderKey, MAX_AGENT_DATA, ReadError,
    Record, ReplyEnd, Sealer, SegmentMeta, data_payload, encode_record, encode_wrapped,
    export_cast, export_jsonl, job_output_payload, kind, sha256, verify,
};
use serde_json::{Value, json};

const ID: &str = "s-0123456789abcdef01234567";
const JOB: &str = "j-00112233445566778899aabb";
const JOB2: &str = "j-ffeeddccbbaa998877665544";

fn key() -> DataKey {
    DataKey::from_bytes(&[7u8; 32]).unwrap()
}

fn header() -> Header {
    Header {
        recording: ID.into(),
        kind: "agent".into(),
        target: "dev-ssh".into(),
        ssh_user: "dev".into(),
        principal: "dev".into(),
        user: None,
        started_at: "2026-11-06T12:00:00Z".into(),
        cols: AGENT_COLS,
        rows: AGENT_ROWS,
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

fn build(segments: &[Vec<Rec>]) -> Vec<u8> {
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
            last: i == segments.len() - 1,
        };
        sealer.seal(&plain, meta, &mut file);
    }
    file
}

fn event(t: u64, json: Value) -> Rec {
    (t, kind::EVENT, serde_json::to_vec(&json).unwrap())
}

fn call(t: u64, n: u64, tool: &'static str, bytes: Option<u64>) -> Rec {
    let head = CallHead {
        call: n,
        api: "rest",
        method: "POST".into(),
        path: "/api/v1/sessions/sh-0123/jobs".into(),
        tool,
        rpc_id: Value::Null,
        run_id: None,
        traceparent: Some("00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01".into()),
        bytes,
    };
    (t, kind::CALL, head.to_payload())
}

fn reply(t: u64, n: u64, status: u16, bytes: u64, complete: bool) -> Rec {
    let end = ReplyEnd {
        call: n,
        status,
        content_type: Some("application/json".into()),
        bytes,
        complete,
    };
    (t, kind::REPLY, end.to_payload())
}

fn invalid(data: &[u8]) -> String {
    match verify(data, ID, |_| Ok(key()), |_| {}) {
        Err(ReadError::Invalid(m)) => m,
        other => panic!("expected invalid, got {other:?}"),
    }
}

#[test]
fn agent_records_round_trip_and_verify() {
    let mcp = CallHead {
        call: 2,
        api: "mcp",
        method: "POST".into(),
        path: "/mcp".into(),
        tool: "shell_run",
        rpc_id: json!("req-7"),
        run_id: Some("run-1".into()),
        traceparent: None,
        bytes: None,
    };
    let all: Vec<Rec> = vec![
        event(0, json!({"event": "opened"})),
        call(1, 1, "session_open", Some(2)),
        (2, kind::REQUEST, data_payload(1, &[0xff; MAX_AGENT_DATA])),
        (3, kind::REQUEST, data_payload(1, b"x")),
        (4, kind::REPLY_DATA, data_payload(1, &[0; MAX_AGENT_DATA])),
        reply(5, 1, 201, MAX_AGENT_DATA as u64, true),
        (6, kind::CALL, mcp.to_payload()),
        (
            7,
            kind::REPLY,
            br#"{"call":2,"status":599,"content_type":null,"bytes":0,"complete":false}"#.to_vec(),
        ),
        (
            8,
            kind::JOB_OUTPUT,
            job_output_payload(JOB, 0, &[b'a'; MAX_AGENT_DATA]),
        ),
        (
            9,
            kind::JOB_OUTPUT,
            job_output_payload(JOB, u64::MAX - 1, b"z"),
        ),
        event(
            10,
            json!({"event": "job_ended", "job": JOB, "status": "exited", "exit_code": 0, "bytes": 65537}),
        ),
        // Reserved kinds are kept, unchecked (21 is the image kind, so 22).
        (11, 22, b"reserved".to_vec()),
        (12, 31, Vec::new()),
        event(13, json!({"event": "end", "reason": "closed"})),
    ];
    let file = build(std::slice::from_ref(&all));
    let mut got: Vec<Rec> = Vec::new();
    let v = verify(
        &file,
        ID,
        |_| Ok(key()),
        |r: Record<'_>| got.push((r.t_us, r.kind, r.payload.to_vec())),
    )
    .unwrap();
    assert_eq!(got, all);
    assert!(v.complete);
    assert_eq!(v.records, all.len() as u64);
    assert_eq!(v.output_bytes, MAX_AGENT_DATA as u64 + 1);
    assert_eq!((v.header.cols, v.header.rows), (120, 40));
    // An integer rpc_id, too.
    let int_id = CallHead {
        rpc_id: json!(-4),
        ..mcp.clone()
    };
    verify(
        &build(&[vec![(1, kind::CALL, int_id.to_payload())]]),
        ID,
        |_| Ok(key()),
        |_| {},
    )
    .unwrap();

    // Each payload error, named where it is.
    let breaks = |r: Rec, want: &str| {
        let m = invalid(&build(&[vec![r]]));
        assert!(
            m.starts_with("segment 0: record 0: ") && m.contains(want),
            "{m} lacks {want}"
        );
    };
    let head = |f: &dyn Fn(&mut Value)| {
        let mut v: Value = serde_json::from_slice(&mcp.to_payload()).unwrap();
        f(&mut v);
        (1, kind::CALL, serde_json::to_vec(&v).unwrap())
    };
    let end = |f: &dyn Fn(&mut Value)| {
        let mut v: Value = serde_json::from_slice(&reply(1, 1, 200, 2, true).2).unwrap();
        f(&mut v);
        (1, kind::REPLY, serde_json::to_vec(&v).unwrap())
    };
    breaks(
        (1, kind::CALL, b"[]".to_vec()),
        "a call record's payload isn't a JSON object",
    );
    breaks(
        head(&|v| {
            v.as_object_mut().unwrap().remove("bytes");
        }),
        "exactly",
    );
    breaks(head(&|v| v["extra"] = json!(1)), "exactly");
    breaks(head(&|v| v["call"] = json!(0)), "call is 0");
    breaks(
        head(&|v| v["call"] = json!("1")),
        "call isn't an unsigned integer",
    );
    breaks(head(&|v| v["tool"] = json!(5)), "tool isn't a string");
    breaks(head(&|v| v["rpc_id"] = json!(1.5)), "rpc_id");
    breaks(head(&|v| v["rpc_id"] = json!({})), "rpc_id");
    breaks(head(&|v| v["run_id"] = json!(7)), "run_id");
    breaks(head(&|v| v["traceparent"] = json!([])), "traceparent");
    breaks(head(&|v| v["bytes"] = json!(-1)), "bytes");
    breaks(
        (1, kind::REPLY, b"null".to_vec()),
        "a reply record's payload isn't a JSON object",
    );
    breaks(
        end(&|v| {
            v.as_object_mut().unwrap().remove("complete");
        }),
        "exactly",
    );
    breaks(end(&|v| v["call"] = json!(0)), "call is 0");
    breaks(end(&|v| v["status"] = json!(99)), "status");
    breaks(end(&|v| v["status"] = json!(600)), "status");
    breaks(end(&|v| v["content_type"] = json!(1)), "content_type");
    breaks(end(&|v| v["bytes"] = Value::Null), "bytes");
    breaks(end(&|v| v["complete"] = json!(1)), "complete");
    for k in [kind::REQUEST, kind::REPLY_DATA] {
        breaks((1, k, vec![0; 8]), "of 8 bytes, outside 9–65544");
        breaks((1, k, vec![0; 8 + MAX_AGENT_DATA + 1]), "of 65545 bytes");
    }
    breaks(
        (1, kind::JOB_OUTPUT, [JOB.as_bytes(), &[0; 8]].concat()),
        "of 34 bytes, outside 35–65570",
    );
    breaks(
        (1, kind::JOB_OUTPUT, vec![b'j'; 26 + 8 + MAX_AGENT_DATA + 1]),
        "of 65571 bytes",
    );
    let mut upper = job_output_payload(JOB, 0, b"x");
    upper[5] = b'A';
    breaks((1, kind::JOB_OUTPUT, upper), "job isn't a job id");
    let mut other = job_output_payload(JOB, 0, b"x");
    other[0] = b's';
    breaks((1, kind::JOB_OUTPUT, other), "job isn't a job id");
}

#[test]
fn agent_jsonl_export_is_byte_exact() {
    let every: Vec<u8> = (0..=255u8).cycle().take(3 * MAX_AGENT_DATA / 2).collect();
    let request: Vec<u8> = every.iter().rev().copied().collect();
    let mut recs = vec![
        event(0, json!({"event": "opened"})),
        call(10, 1, "fs_write", Some(request.len() as u64)),
    ];
    for (i, piece) in request.chunks(MAX_AGENT_DATA).enumerate() {
        recs.push((11 + i as u64, kind::REQUEST, data_payload(1, piece)));
    }
    // Two jobs' output, interleaved, and a reply in pieces among them.
    let out1: Vec<u8> = (0..100_000u32).map(|i| (i * 7 % 256) as u8).collect();
    let out2 = b"second job\n".to_vec();
    let reply_body = b"{\"job\":\"j-...\",\"output\":\"\\u0000\xff\"}".to_vec();
    recs.push((
        20,
        kind::JOB_OUTPUT,
        job_output_payload(JOB, 0, &out1[..MAX_AGENT_DATA]),
    ));
    recs.push((21, kind::REPLY_DATA, data_payload(1, &reply_body[..10])));
    recs.push((22, kind::JOB_OUTPUT, job_output_payload(JOB2, 0, &out2)));
    recs.push((
        23,
        kind::JOB_OUTPUT,
        job_output_payload(JOB, MAX_AGENT_DATA as u64, &out1[MAX_AGENT_DATA..]),
    ));
    recs.push((24, kind::REPLY_DATA, data_payload(1, &reply_body[10..])));
    recs.push(reply(25, 1, 201, reply_body.len() as u64, true));
    recs.push(event(26, json!({"event": "end", "reason": "closed"})));
    let file = build(&[recs[..5].to_vec(), recs[5..].to_vec()]);
    let (jsonl, v) = export_jsonl(&file, ID, |_| Ok(key())).unwrap();
    assert_eq!(v.output_bytes, (out1.len() + out2.len()) as u64);

    let lines: Vec<Value> = String::from_utf8(jsonl)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines[0]["header"]["kind"], "agent");
    assert_eq!(lines.last().unwrap()["end"]["records"], recs.len());
    let records = &lines[1..lines.len() - 1];
    assert_eq!(records.len(), recs.len());
    let b64 = |v: &Value| STANDARD.decode(v.as_str().unwrap()).unwrap();
    let joined = |kind: &str, call: u64| -> Vec<u8> {
        records
            .iter()
            .filter(|r| r["kind"] == kind && r["call"] == call)
            .flat_map(|r| b64(&r["data"]))
            .collect()
    };
    assert_eq!(joined("request", 1), request);
    assert_eq!(joined("reply_data", 1), reply_body);
    for (job, want) in [(JOB, &out1), (JOB2, &out2)] {
        let mut out = Vec::new();
        for r in records
            .iter()
            .filter(|r| r["kind"] == "job_output" && r["job"] == job)
        {
            assert_eq!(r["offset"].as_u64().unwrap(), out.len() as u64);
            out.extend(b64(&r["data"]));
        }
        assert_eq!(&out, want);
    }
    // The call and reply objects' keys, in order, after t_us and kind.
    let keys = |r: &Value| r.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(
        keys(&records[1]),
        [
            "t_us",
            "kind",
            "call",
            "api",
            "method",
            "path",
            "tool",
            "rpc_id",
            "run_id",
            "traceparent",
            "bytes"
        ]
    );
    assert_eq!(records[1]["tool"], "fs_write");
    assert_eq!(records[1]["bytes"], request.len());
    let last_reply = records.iter().find(|r| r["kind"] == "reply").unwrap();
    assert_eq!(
        keys(last_reply),
        [
            "t_us",
            "kind",
            "call",
            "status",
            "content_type",
            "bytes",
            "complete"
        ]
    );
    assert_eq!(last_reply["status"], 201);
    assert_eq!(keys(&records[2]), ["t_us", "kind", "call", "data"]);
    let job_rec = records.iter().find(|r| r["kind"] == "job_output").unwrap();
    assert_eq!(keys(job_rec), ["t_us", "kind", "job", "offset", "data"]);
}

fn cast_of(segments: &[Vec<Rec>]) -> (Value, Vec<Value>) {
    let (cast, _) = export_cast(&build(segments), ID, |_| Ok(key())).unwrap();
    let text = String::from_utf8(cast).unwrap();
    let mut lines = text
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap());
    let head = lines.next().unwrap();
    (head, lines.collect())
}

/// A lease mark plays as `lease: OP by BY, now STATE`, in its place.
#[test]
fn lease_marks_play_as_markers() {
    let mark = |t, op, state, epoch| {
        event(
            t,
            json!({"event": "lease", "op": op, "state": state, "epoch": epoch, "by": "u-alice", "job": null}),
        )
    };
    let recs = vec![
        event(0, json!({"event": "opened"})),
        call(1_000_000, 1, "observe", Some(2)),
        (1_000_001, kind::REQUEST, data_payload(1, b"{}")),
        reply(1_100_000, 1, 200, 0, true),
        mark(2_000_000, "take_over", "person", 1),
        mark(3_000_000, "released", "paused", 2),
        mark(4_000_000, "hand_back", "agent", 3),
        event(5_000_000, json!({"event": "end", "reason": "closed"})),
    ];
    let (_, events) = cast_of(&[recs]);
    let markers: Vec<&Value> = events.iter().filter(|e| e[1] == "m").collect();
    assert_eq!(
        markers,
        [
            &json!([2, "m", "lease: take_over by u-alice, now person"]),
            &json!([3, "m", "lease: released by u-alice, now paused"]),
            &json!([4, "m", "lease: hand_back by u-alice, now agent"]),
        ]
    );
}

#[test]
fn agent_cast_is_a_transcript() {
    let euro = "€".as_bytes();
    // A request body with LF line ends, and a reply cut at 4,096 bytes inside a character.
    let mut long = vec![b'a'; 4095];
    long.extend_from_slice(euro);
    long.extend_from_slice(b"tail");
    let recs = vec![
        event(0, json!({"event": "opened"})),
        call(1_000_000, 1, "session_open", Some(9)),
        (1_000_001, kind::REQUEST, data_payload(1, b"{\n\"a\":1}\n")),
        reply(1_100_000, 1, 201, long.len() as u64, true),
        // A reply's data recorded before its call's: rendered with the reply all the same.
        (1_000_002, kind::REPLY_DATA, data_payload(1, &long[..4000])),
        call(2_000_000, 2, "shell_run", Some(0)),
        // Job output across records: a character split, LF after CR and alone, across records.
        (
            2_100_000,
            kind::JOB_OUTPUT,
            job_output_payload(JOB, 0, b"one\r"),
        ),
        (1_100_001, kind::REPLY_DATA, data_payload(1, &long[4000..])),
        (
            2_200_000,
            kind::JOB_OUTPUT,
            job_output_payload(JOB, 4, &[b"\n".as_slice(), &euro[..1]].concat()),
        ),
        (
            2_250_000,
            kind::JOB_OUTPUT,
            job_output_payload(JOB2, 0, b"other\n"),
        ),
        (
            2_300_000,
            kind::JOB_OUTPUT,
            job_output_payload(JOB, 6, &[&euro[1..], b"\nx\ny\n".as_slice()].concat()),
        ),
        event(
            2_400_000,
            json!({"event": "job_ended", "job": JOB, "status": "exited", "exit_code": 3, "bytes": 13}),
        ),
        event(
            2_450_000,
            json!({"event": "job_ended", "job": JOB2, "status": "lost", "exit_code": null, "bytes": 6}),
        ),
        event(
            2_460_000,
            json!({"event": "input_frozen", "lag_ms": 30_500}),
        ),
        event(2_470_000, json!({"event": "input_resumed", "lag_ms": 100})),
        (
            2_480_000,
            kind::LOST,
            br#"{"records":2,"bytes":40}"#.to_vec(),
        ),
        (2_490_000, 25, b"reserved".to_vec()),
        (2_500_000, kind::REPLY_DATA, data_payload(2, b"{\"job\":1}")),
        reply(2_500_001, 2, 201, 9, false),
        event(3_000_000, json!({"event": "end", "reason": "closed"})),
    ];
    let (head, events) = cast_of(&[recs[..4].to_vec(), recs[4..].to_vec()]);
    assert_eq!(
        head,
        json!({"version": 2, "width": 120, "height": 40, "timestamp": 1_793_966_400,
            "title": "dev-ssh · s-0123456789abcdef01234567", "env": {"TERM": "xterm-256color"}})
    );
    let cut = format!("{}… (7 more bytes)\r\n", "a".repeat(4095));
    let want = json!([
        [
            1,
            "o",
            "\r\n\x1b[1mopens the session\x1b[0m\x1b[2m  #1\x1b[0m\r\n"
        ],
        [1.1, "o", format!("\x1b[2m#1 answered 201\x1b[0m\r\n{cut}")],
        [2, "o", "\r\n\x1b[1mshell_run\x1b[0m\x1b[2m  #2\x1b[0m\r\n"],
        [2.1, "o", format!("\x1b[2m[{JOB}]\x1b[0m\r\none\r")],
        [2.2, "o", "\n"],
        [2.25, "o", format!("\x1b[2m[{JOB2}]\x1b[0m\r\nother\r\n")],
        [
            2.3,
            "o",
            format!("\x1b[2m[{JOB}]\x1b[0m\r\n€\r\nx\r\ny\r\n")
        ],
        [2.4, "o", "\x1b[2m[exited 3]\x1b[0m\r\n"],
        [2.45, "o", format!("\x1b[2m[{JOB2} lost]\x1b[0m\r\n")],
        [2.46, "m", "input paused: the recording was 30 s behind"],
        [2.47, "m", "input resumed"],
        [2.48, "m", "recording lost 2 records (40 bytes)"],
        [2.500001, "o", "job=1\r\n"],
        [2.500001, "m", "call #2: the client went away after 9 bytes"],
    ]);
    assert_eq!(Value::Array(events.clone()), want);
    // Time order throughout.
    let times: Vec<f64> = events.iter().map(|e| e[0].as_f64().unwrap()).collect();
    assert!(times.windows(2).all(|w| w[0] <= w[1]));

    // A body of exactly 4,096 bytes isn't cut; a cut at a boundary counts the rest; an empty reply
    // adds no line end; output ending inside a character ends with U+FFFD.
    let exact = vec![b'b'; 4096];
    let (_, events) = cast_of(&[vec![
        call(1, 1, "fs_read", Some(4096)),
        (2, kind::REQUEST, data_payload(1, &exact)),
        (3, kind::REPLY_DATA, data_payload(1, &[b'c'; 5000])),
        reply(4, 1, 200, 5000, true),
        call(5, 2, "session_close", Some(0)),
        reply(6, 2, 204, 0, true),
        (7, kind::JOB_OUTPUT, job_output_payload(JOB, 0, &euro[..2])),
    ]]);
    assert_eq!(
        events[0][2],
        format!(
            "\r\n\x1b[1mfs_read\x1b[0m\x1b[2m  #1\x1b[0m\r\n{}\r\n",
            "b".repeat(4096)
        )
    );
    assert_eq!(
        events[1][2],
        format!(
            "\x1b[2m#1 answered 200\x1b[0m\r\n{}… (904 more bytes)\r\n",
            "c".repeat(4096)
        )
    );
    assert_eq!(
        events[2][2],
        "\r\n\x1b[1mcloses the session\x1b[0m\x1b[2m  #2\x1b[0m\r\n"
    );
    assert_eq!(events[3][2], format!("\x1b[2m[{JOB}]\x1b[0m\r\n\u{FFFD}"));
    assert_eq!(events.len(), 4);
}

/// Over MCP, a session reads as its commands and what came of them, with no JSON-RPC: a job's
/// output under its command, another's named by its own, a refusal by its code and words, and a
/// job with no output recorded by what the agent was shown.
#[test]
fn an_mcp_session_reads_as_commands_and_what_came_out() {
    let mcp = |t, n, tool: &str, arguments: Value| {
        let head = CallHead {
            call: n,
            api: "mcp",
            method: "POST".into(),
            path: "/mcp".into(),
            tool: if tool == "fs_read" {
                "fs_read"
            } else {
                "shell_run"
            },
            rpc_id: json!(n),
            run_id: None,
            traceparent: None,
            bytes: None,
        };
        let body = json!({"jsonrpc": "2.0", "id": n, "method": "tools/call", "params": {"name": tool, "arguments": arguments}});
        [
            (t, kind::CALL, head.to_payload()),
            (
                t,
                kind::REQUEST,
                data_payload(n, body.to_string().as_bytes()),
            ),
        ]
    };
    let answer = |t, n, sc: Value, is_error: bool| {
        let body = json!({"jsonrpc": "2.0", "id": n, "result": {"resultType": "complete", "content": [], "structuredContent": sc, "isError": is_error}}).to_string();
        [
            (t, kind::REPLY_DATA, data_payload(n, body.as_bytes())),
            reply(t, n, 200, body.len() as u64, true),
        ]
    };
    let job = |job: &str, status: &str, head: &str| json!({"job": job, "status": status, "exit_code": null, "offset": 0, "next_offset": 0, "head": head, "tail": "", "omitted": null});
    let ended = |t, job: &str, code: i64| {
        event(
            t,
            json!({"event": "job_ended", "job": job, "status": "exited", "exit_code": code, "bytes": 1}),
        )
    };
    let quiet = "j-333333333333333333333333";
    let recs: Vec<Rec> = [
        vec![event(0, json!({"event": "opened"}))],
        mcp(
            1_000_000,
            1,
            "shell_run",
            json!({"handle": "h", "cmd": "tail -f /var/log/app"}),
        )
        .to_vec(),
        vec![(
            1_500_000,
            kind::JOB_OUTPUT,
            job_output_payload(JOB, 0, b"started"),
        )],
        answer(2_000_000, 1, job(JOB, "running", "started"), false).to_vec(),
        mcp(
            3_000_000,
            2,
            "shell_run",
            json!({"handle": "h", "cmd": "systemctl restart app"}),
        )
        .to_vec(),
        vec![
            (
                3_100_000,
                kind::JOB_OUTPUT,
                job_output_payload(JOB2, 0, b"done\n"),
            ),
            ended(3_200_000, JOB2, 0),
            (
                3_300_000,
                kind::JOB_OUTPUT,
                job_output_payload(JOB, 7, b" again\n"),
            ),
        ],
        answer(3_400_000, 2, job(JOB2, "exited", "done\n"), false).to_vec(),
        mcp(4_000_000, 3, "shell_run", json!({"cmd": "rm -rf /srv"})).to_vec(),
        answer(
            4_100_000,
            3,
            json!({"code": "denied", "message": "a person declined it"}),
            true,
        )
        .to_vec(),
        mcp(5_000_000, 4, "fs_read", json!({"path": "/etc/motd"})).to_vec(),
        answer(
            5_100_000,
            4,
            json!({"path": "/etc/motd", "encoding": "utf-8", "content": "hi\n"}),
            false,
        )
        .to_vec(),
        mcp(6_000_000, 5, "shell_run", json!({"cmd": "date"})).to_vec(),
        answer(6_100_000, 5, job(quiet, "exited", "Monday\n"), false).to_vec(),
        vec![ended(7_000_000, JOB, 1)],
    ]
    .concat();
    let (_, events) = cast_of(&[recs]);
    let text: String = events.iter().map(|e| e[2].as_str().unwrap()).collect();
    let plain = ["\x1b[0m", "\x1b[1m", "\x1b[2m", "\x1b[1;31m", "\r"]
        .iter()
        .fold(text, |text, code| text.replace(code, ""));
    assert_eq!(
        plain,
        "\n$ tail -f /var/log/app  #1\nstarted\n[running]\n\
         \n$ systemctl restart app  #2\ndone\n[exited 0]\n\
         [$ tail -f /var/log/app]\n again\n\
         \n$ rm -rf /srv  #3\n#3 failed: denied: a person declined it\n\
         \nreads /etc/motd  #4\nhi\n\
         \n$ date  #5\nMonday\n\
         [$ tail -f /var/log/app exited 1]\n"
    );
}

/// An `image` record is a PNG's SHA-256 (32 bytes), the piece's offset (8
/// bytes, big-endian) and 1 to 65,536 bytes of it; the JSONL export gives each piece's hash in
/// hex, its offset and its bytes in base64.
#[test]
fn image_records_hold_a_hash_an_offset_and_a_piece() {
    use salsa_rec::{
        IMAGE_HEAD, MAX_IMAGE_PIECE, MAX_IMAGE_RECORD, MIN_IMAGE_RECORD, check_payload,
        image_payloads, kind_name, split_image,
    };
    assert_eq!(kind::IMAGE, 21);
    assert_eq!(kind_name(kind::IMAGE), Some("image"));
    assert_eq!((MIN_IMAGE_RECORD, MAX_IMAGE_RECORD), (41, 65_576));
    // A PNG of 1.5 pieces: two records, in order from offset 0.
    let png: Vec<u8> = (0..MAX_IMAGE_PIECE + MAX_IMAGE_PIECE / 2)
        .map(|i| (i % 251) as u8)
        .collect();
    let sha: [u8; 32] = sha256(&png);
    let pieces = image_payloads(&sha, &png);
    assert_eq!(pieces.len(), 2);
    assert_eq!(pieces[0].len(), MAX_IMAGE_RECORD);
    assert_eq!(pieces[1].len(), IMAGE_HEAD + MAX_IMAGE_PIECE / 2);
    for (i, p) in pieces.iter().enumerate() {
        check_payload(kind::IMAGE, p).unwrap();
        let (s, offset, data) = split_image(p).unwrap();
        assert_eq!(s, sha);
        assert_eq!(offset, (i * MAX_IMAGE_PIECE) as u64);
        assert_eq!(&p[32..40], &offset.to_be_bytes());
        assert_eq!(data, &png[i * MAX_IMAGE_PIECE..][..data.len()]);
    }
    // The rule: a head and 1 to 65,536 bytes.
    let sized = |n: usize| {
        let mut p = sha.to_vec();
        p.extend_from_slice(&0u64.to_be_bytes());
        p.resize(n, 5);
        p
    };
    check_payload(kind::IMAGE, &sized(41)).unwrap();
    check_payload(kind::IMAGE, &sized(65_576)).unwrap();
    for n in [0, 32, 40, 65_577] {
        let err = check_payload(kind::IMAGE, &sized(n)).unwrap_err();
        assert!(err.contains("image record"), "{n}: {err}");
    }
    // A recording that holds them verifies, and exports them as JSONL.
    let recs: Vec<Rec> = pieces
        .iter()
        .enumerate()
        .map(|(i, p)| (10 + i as u64, kind::IMAGE, p.clone()))
        .collect();
    let data = build(&[recs]);
    let (out, v) = export_jsonl(&data, ID, |_| Ok(key())).unwrap();
    assert_eq!(v.state(), "complete");
    let lines: Vec<Value> = out
        .split(|&b| b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_slice(l).unwrap())
        .collect();
    let hex: String = sha.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(
        lines[1],
        json!({"t_us": 10, "kind": "image", "sha256": hex, "offset": 0,
               "data": STANDARD.encode(&png[..MAX_IMAGE_PIECE])})
    );
    assert_eq!(
        lines[2],
        json!({"t_us": 11, "kind": "image", "sha256": hex, "offset": MAX_IMAGE_PIECE,
               "data": STANDARD.encode(&png[MAX_IMAGE_PIECE..])})
    );
    let keys: Vec<&String> = lines[1].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["t_us", "kind", "sha256", "offset", "data"]);
    // A recording with a short one is invalid, and exports nothing.
    let bad = build(&[vec![(10, kind::IMAGE, sized(40))]]);
    assert!(invalid(&bad).contains("image record"), "{}", invalid(&bad));
}
