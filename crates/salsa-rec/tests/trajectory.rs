//! The trajectory export's required tests.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use salsa_rec::{
    AGENT_COLS, AGENT_ROWS, CallHead, DataKey, Header, HeaderKey, ReadError, ReplyEnd, Sealer,
    SegmentMeta, data_payload, encode_record, encode_wrapped, export_trajectory, image_file,
    image_payloads, kind, sha256, write_images,
};
use serde_json::{Value, json};

const ID: &str = "s-0123456789abcdef01234567";
const H: &str = "sh-00112233445566778899aabb";

fn key() -> DataKey {
    DataKey::from_bytes(&[7u8; 32]).unwrap()
}

fn header() -> Header {
    Header {
        recording: ID.into(),
        kind: "desktop".into(),
        target: "prod-vnc".into(),
        ssh_user: String::new(),
        principal: "dev".into(),
        user: None,
        started_at: "2026-11-18T12:00:00Z".into(),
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

/// A recording of `recs` in one segment, the last unless `open`.
fn build(recs: &[Rec], open: bool) -> Vec<u8> {
    let mut file = header().to_bytes();
    let mut sealer = Sealer::new(&key(), sha256(&file));
    let mut plain = Vec::new();
    for (t, k, p) in recs {
        encode_record(&mut plain, *t, *k, p);
    }
    let meta = SegmentMeta {
        t_first_us: recs.iter().map(|r| r.0).min().unwrap(),
        t_last_us: recs.iter().map(|r| r.0).max().unwrap(),
        records: recs.len() as u32,
        last: !open,
    };
    sealer.seal(&plain, meta, &mut file);
    file
}

/// A call's records: its `call`, its request body, its reply's bytes and its `reply`, at `t` ms
/// (`reply` `None` for a call with no reply record).
fn call(
    t: u64,
    n: u64,
    api: &'static str,
    tool: &'static str,
    request: &Value,
    reply: Option<(u16, &str, &[u8], bool)>,
) -> Vec<Rec> {
    let body = request.to_string().into_bytes();
    let head = CallHead {
        call: n,
        api,
        method: "POST".into(),
        path: if api == "mcp" {
            "/mcp".into()
        } else {
            format!("/api/v1/sessions/{H}/act")
        },
        tool,
        rpc_id: if api == "mcp" { json!(n) } else { Value::Null },
        run_id: Some("run/lane".into()),
        traceparent: Some("00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01".into()),
        bytes: Some(body.len() as u64),
    };
    let mut out = vec![
        (t * 1000 + 1, kind::CALL, head.to_payload()),
        (t * 1000 + 2, kind::REQUEST, data_payload(n, &body)),
    ];
    if let Some((status, content_type, bytes, complete)) = reply {
        out.push((t * 1000 + 3, kind::REPLY_DATA, data_payload(n, bytes)));
        let end = ReplyEnd {
            call: n,
            status,
            content_type: Some(content_type.into()),
            bytes: bytes.len() as u64,
            complete,
        };
        out.push((t * 1000 + 4, kind::REPLY, end.to_payload()));
    }
    out
}

fn tools_call(n: u64, tool: &str, arguments: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": n, "method": "tools/call",
           "params": {"name": tool, "arguments": arguments}})
}

fn event(t_us: u64, v: Value) -> Rec {
    (t_us, kind::EVENT, serde_json::to_vec(&v).unwrap())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn lines(out: &[u8]) -> Vec<Value> {
    out.split(|&b| b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_slice(l).unwrap())
        .collect()
}

const CALL_KEYS: [&str; 15] = [
    "call",
    "t_ms",
    "api",
    "tool",
    "run_id",
    "traceparent",
    "arguments",
    "status",
    "outcome",
    "error",
    "result",
    "images",
    "step",
    "based_on",
    "approval",
];

#[test]
fn trajectory_export_lists_calls_approvals_and_images() {
    let png1 = b"\x89PNG one".to_vec();
    let png2: Vec<u8> = (0..70_000u32).map(|i| (i % 253) as u8).collect();
    let (sha1, sha2) = (sha256(&png1), sha256(&png2));
    let ap = "ap-0123456789abcdef01234567";
    let observe_reply = json!({"jsonrpc": "2.0", "id": 1, "result": {"resultType": "complete",
        "content": [{"type": "image", "data": STANDARD.encode(&png1), "mimeType": "image/png"},
                    {"type": "text", "text": "frame=7"}],
        "structuredContent": {"frame": 7, "image": {"sha256": hex(&sha1)}}, "isError": false}})
    .to_string();
    let held_reply = json!({"jsonrpc": "2.0", "id": 2, "result": {"resultType": "complete",
        "content": [{"type": "text", "text": "error code=approval_required"}],
        "structuredContent": {"code": "approval_required", "message": "Confirm: …", "retryable": true,
                              "approval": {"id": ap}}, "isError": true}})
    .to_string();
    let ran_reply = json!({"jsonrpc": "2.0", "id": 3, "result": {"resultType": "complete",
        "content": [{"type": "text", "text": "actions=1"}],
        "structuredContent": {"actions": 1, "acknowledged": null}, "isError": false}})
    .to_string();
    let click = json!({"handle": H, "actions": [{"type": "click", "x": 1, "y": 2}]});
    let screen = json!({"step": "0.7.1", "frame": 7, "width": 1024, "height": 768,
        "image": {"width": 1024, "height": 768, "sha256": hex(&sha2), "bytes": png2.len()},
        "targets": [{"x": 1, "y": 2}], "binds": "targets"});
    let mut recs: Vec<Rec> = Vec::new();
    recs.extend(call(
        1,
        1,
        "mcp",
        "observe",
        &tools_call(1, "observe", json!({"handle": H})),
        Some((200, "application/json", observe_reply.as_bytes(), true)),
    ));
    recs.extend(call(
        2,
        2,
        "mcp",
        "act",
        &tools_call(2, "act", click.clone()),
        None,
    ));
    // The approval's screen, its pieces before its pending event; then the held reply.
    for p in image_payloads(&sha2, &png2) {
        recs.push((2500, kind::IMAGE, p));
    }
    let pending = json!({"event": "approval", "approval": ap, "status": "pending", "call": 2,
        "via": null, "action": "pointer", "command": "click 1,2 left x1",
        "based_on": {"frame": 7, "sha256": hex(&sha1)}, "screen": screen, "safety_checks": null});
    recs.push(event(2600, pending.clone()));
    let end = ReplyEnd {
        call: 2,
        status: 200,
        content_type: Some("application/json".into()),
        bytes: held_reply.len() as u64,
        complete: true,
    };
    recs.push((
        2700,
        kind::REPLY_DATA,
        data_payload(2, held_reply.as_bytes()),
    ));
    recs.push((2800, kind::REPLY, end.to_payload()));
    recs.push(event(
        2900,
        json!({"event": "approval", "approval": ap, "status": "confirmed", "call": null,
               "via": "page", "action": "pointer", "command": null, "based_on": null, "screen": null,
               "safety_checks": null}),
    ));
    // The confirmed act: its evidence, its approval used, its reply.
    let mut ran = call(
        3,
        3,
        "mcp",
        "act",
        &tools_call(3, "act", click.clone()),
        Some((200, "application/json", ran_reply.as_bytes(), true)),
    );
    let tail = ran.split_off(2);
    recs.extend(ran);
    recs.push(event(
        3002,
        json!({"event": "evidence", "call": 3, "step": "0.7.1",
               "based_on": {"frame": 7, "sha256": hex(&sha1)}, "approval": ap}),
    ));
    recs.push(event(
        3002,
        json!({"event": "approval", "approval": ap, "status": "used", "call": 3, "via": null,
               "action": "pointer", "command": null, "based_on": null, "screen": null,
               "safety_checks": null}),
    ));
    recs.extend(tail);
    // A lease mark and an unknown event are no lines.
    recs.push(event(3500, json!({"event": "lease", "op": "pause"})));
    // The same image again in a second set, recorded once in DIR; a REST observe carrying png1.
    let rest_reply = json!({"frame": 8, "image": {"width": 4, "height": 2, "mime_type": "image/png",
        "sha256": hex(&sha1), "data": STANDARD.encode(&png1)}, "nested": [{"mime_type": "text/plain",
        "data": "kept"}]})
    .to_string();
    recs.extend(call(
        4,
        4,
        "rest",
        "observe",
        &json!({"space": "screen"}),
        Some((200, "application/json", rest_reply.as_bytes(), true)),
    ));
    let data = build(&recs, false);
    let (t, v) = export_trajectory(&data, ID, |_| Ok(key())).unwrap();
    assert_eq!(v.state(), "complete");
    let got = lines(&t.lines);
    assert_eq!(got.len(), 1 + 4 + 3 + 1, "{got:#?}");
    // The header line.
    assert_eq!(
        got[0],
        json!({"trajectory": {"recording": ID, "kind": "desktop", "target": "prod-vnc",
               "principal": "dev", "started_at": "2026-11-18T12:00:00Z"}})
    );
    // In record order: call 1, call 2, the pending approval, the confirmation, call 3, used,
    // call 4.
    let kinds: Vec<&str> = got[1..got.len() - 1]
        .iter()
        .map(|l| l.as_object().unwrap().keys().next().unwrap().as_str())
        .collect();
    assert_eq!(
        kinds,
        [
            "call", "call", "approval", "approval", "call", "approval", "call"
        ]
    );
    for l in &got[1..got.len() - 1] {
        if let Some(c) = l.get("call") {
            let keys: Vec<&String> = c.as_object().unwrap().keys().collect();
            assert_eq!(keys, CALL_KEYS);
        }
    }
    let c1 = &got[1]["call"];
    assert_eq!(
        *c1,
        json!({"call": 1, "t_ms": 1, "api": "mcp", "tool": "observe", "run_id": "run/lane",
               "traceparent": "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
               "arguments": {"handle": H}, "status": 200, "outcome": "complete", "error": null,
               "result": {"frame": 7, "image": {"sha256": hex(&sha1)}}, "images": [hex(&sha1)],
               "step": null, "based_on": null, "approval": null})
    );
    let c2 = &got[2]["call"];
    assert_eq!(
        (
            &c2["outcome"],
            &c2["error"],
            &c2["arguments"],
            &c2["images"]
        ),
        (
            &json!("error"),
            &json!({"code": "approval_required", "message": "Confirm: …"}),
            &click,
            &json!([])
        )
    );
    assert_eq!(c2["result"]["approval"]["id"], ap);
    let mut want_pending = pending.as_object().unwrap().clone();
    want_pending.remove("event");
    let mut want = serde_json::Map::new();
    want.insert("t_ms".into(), 2.into());
    want.extend(want_pending);
    assert_eq!(got[3]["approval"], Value::Object(want));
    assert_eq!(
        (&got[4]["approval"]["status"], &got[4]["approval"]["via"]),
        (&json!("confirmed"), &json!("page"))
    );
    let c3 = &got[5]["call"];
    assert_eq!(
        (
            &c3["outcome"],
            &c3["step"],
            &c3["based_on"],
            &c3["approval"]
        ),
        (
            &json!("complete"),
            &json!("0.7.1"),
            &json!({"frame": 7, "sha256": hex(&sha1)}),
            &json!(ap)
        )
    );
    assert_eq!(
        (&got[6]["approval"]["status"], &got[6]["approval"]["call"]),
        (&json!("used"), &json!(3))
    );
    // REST: the body is its arguments; its image's data is taken out, another object's kept.
    let c4 = &got[7]["call"];
    assert_eq!(
        (&c4["api"], &c4["arguments"], &c4["outcome"]),
        (
            &json!("rest"),
            &json!({"space": "screen"}),
            &json!("complete")
        )
    );
    assert!(c4["result"]["image"].get("data").is_none());
    assert_eq!(c4["result"]["nested"][0]["data"], "kept");
    assert_eq!(c4["images"], json!([hex(&sha1)]));
    // The end line: two distinct images.
    assert_eq!(
        got[8],
        json!({"end": {"calls": 4, "approvals": 3, "images": 2, "partial_images": 0,
               "state": "complete"}})
    );
    assert_eq!(
        t.images,
        vec![(sha1, png1.clone()), (sha2, png2.clone())],
        "each image once"
    );

    // DIR: made 0700, each image once as SHA256.png 0600; a file already there is left alone.
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("images");
    assert_eq!(write_images(&dir, &t.images).unwrap(), 2);
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dir), 0o700);
    let p1 = dir.join(format!("{}.png", hex(&sha1)));
    assert_eq!(std::fs::read(&p1).unwrap(), png1);
    assert_eq!(mode(&p1), 0o600);
    assert_eq!(
        std::fs::read(dir.join(format!("{}.png", hex(&sha2)))).unwrap(),
        png2
    );
    std::fs::write(&p1, b"kept").unwrap();
    assert_eq!(write_images(&dir, &t.images).unwrap(), 0);
    assert_eq!(std::fs::read(&p1).unwrap(), b"kept");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    // A DIR that is a file is an error.
    let file = tmp.path().join("file");
    std::fs::write(&file, b"x").unwrap();
    assert!(
        write_images(&file, &t.images)
            .unwrap_err()
            .to_string()
            .contains("isn't a directory")
    );

    // An invalid recording exports nothing.
    let mut bad = data.clone();
    let last = bad.len() - 20;
    bad[last] ^= 1;
    assert!(matches!(
        export_trajectory(&bad, ID, |_| Ok(key())),
        Err(ReadError::Invalid(_))
    ));
    // A terminal recording: its header and end lines only.
    let data = build(&[(10, kind::OUTPUT, b"hello".to_vec())], false);
    let (t, _) = export_trajectory(&data, ID, |_| Ok(key())).unwrap();
    let got = lines(&t.lines);
    assert_eq!(got.len(), 2);
    assert_eq!(
        got[1],
        json!({"end": {"calls": 0, "approvals": 0, "images": 0, "partial_images": 0,
               "state": "complete"}})
    );
}

/// A call's api, tool and request, and its reply: status, content type, bytes and whether it was
/// complete.
type Case<'a> = (
    &'a str,
    &'a str,
    Value,
    Option<(u16, &'a str, Vec<u8>, bool)>,
);

#[test]
fn trajectory_export_reads_sse_and_rest_replies() {
    let png = b"\x89PNG sse".to_vec();
    let progress = json!({"jsonrpc": "2.0", "method": "notifications/progress",
                          "params": {"progressToken": 1, "progress": 1}});
    let final_ = json!({"jsonrpc": "2.0", "id": 1, "result": {"resultType": "complete",
        "content": [{"type": "image", "data": STANDARD.encode(&png)}],
        "structuredContent": {"job": "j-1", "status": "exited"}, "isError": false}});
    let sse = format!(
        "event: message\r\ndata: {progress}\r\n\r\nevent: message\ndata: {final_}\n\ndata: {progress}\n\n"
    );
    let input = json!({"jsonrpc": "2.0", "id": 2, "result": {"resultType": "input_required",
        "inputRequests": {}, "requestState": "x"}});
    let rpc = json!({"jsonrpc": "2.0", "id": 3, "error": {"code": -32602, "message": "bad"}});
    let rest_err = json!({"error": {"code": "policy_denied", "message": "no"}});
    let a = json!({"handle": H});
    let mut recs: Vec<Rec> = Vec::new();
    let cases: Vec<Case> = vec![
        // An SSE stream: its last response, progress skipped.
        (
            "mcp",
            "shell_run",
            tools_call(1, "shell_run", a.clone()),
            Some((200, "text/event-stream", sse.into_bytes(), true)),
        ),
        (
            "mcp",
            "act",
            tools_call(2, "act", a.clone()),
            Some((
                200,
                "application/json",
                input.to_string().into_bytes(),
                true,
            )),
        ),
        (
            "mcp",
            "act",
            tools_call(3, "act", a.clone()),
            Some((200, "application/json", rpc.to_string().into_bytes(), true)),
        ),
        // Not a tools/call: no arguments; a cut-short reply: incomplete.
        (
            "mcp",
            "observe",
            json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list"}),
            Some((200, "application/json", b"{\"jsonrpc\"".to_vec(), false)),
        ),
        // No reply record: incomplete.
        ("mcp", "observe", tools_call(5, "observe", a.clone()), None),
        // Bytes that are neither JSON nor SSE: an outcome, no panic.
        (
            "mcp",
            "observe",
            tools_call(6, "observe", a.clone()),
            Some((200, "application/json", vec![0xff, 0xfe, b'{'], true)),
        ),
        (
            "mcp",
            "observe",
            tools_call(7, "observe", a.clone()),
            Some((
                200,
                "text/event-stream",
                b"data: {\ndata: nope\n\n".to_vec(),
                true,
            )),
        ),
        // REST: an error's code and message; a body that isn't an object has no arguments.
        (
            "rest",
            "act",
            json!({"actions": []}),
            Some((
                403,
                "application/json",
                rest_err.to_string().into_bytes(),
                true,
            )),
        ),
        (
            "rest",
            "act",
            json!([1, 2]),
            Some((500, "text/plain", b"oops".to_vec(), true)),
        ),
    ];
    for (i, (api, tool, request, reply)) in cases.iter().enumerate() {
        let n = i as u64 + 1;
        let reply = reply
            .as_ref()
            .map(|(s, ct, b, complete)| (*s, *ct, b.as_slice(), *complete));
        recs.extend(call(n, n, api, tool, request, reply));
    }
    let data = build(&recs, true);
    let (t, v) = export_trajectory(&data, ID, |_| Ok(key())).unwrap();
    assert_eq!(v.state(), "incomplete");
    let got = lines(&t.lines);
    let calls: Vec<&Value> = got.iter().filter_map(|l| l.get("call")).collect();
    let summary: Vec<(Value, Value, Value)> = calls
        .iter()
        .map(|c| {
            (
                c["outcome"].clone(),
                c["error"].clone(),
                c["status"].clone(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (json!("complete"), Value::Null, json!(200)),
            (json!("input_required"), Value::Null, json!(200)),
            (
                json!("rpc_error"),
                json!({"code": -32602, "message": "bad"}),
                json!(200)
            ),
            (json!("incomplete"), Value::Null, json!(200)),
            (json!("incomplete"), Value::Null, Value::Null),
            (json!("incomplete"), Value::Null, json!(200)),
            (json!("incomplete"), Value::Null, json!(200)),
            (
                json!("error"),
                json!({"code": "policy_denied", "message": "no"}),
                json!(403)
            ),
            (
                json!("error"),
                json!({"code": null, "message": null}),
                json!(500)
            ),
        ]
    );
    // A reader of the reply alone (the edge's spans) has the line's outcome and its error's code.
    for (c, (api, _, _, reply)) in calls.iter().zip(&cases) {
        let Some((status, content_type, bytes, true)) = reply else {
            continue;
        };
        assert_eq!(
            salsa_rec::outcome(*api == "mcp", *status, Some(content_type), bytes),
            (c["outcome"].as_str().unwrap(), c["error"]["code"].clone()),
            "{c}"
        );
    }
    // The SSE reply's result and image; input_required and rpc_error have no result.
    assert_eq!(
        calls[0]["result"],
        json!({"job": "j-1", "status": "exited"})
    );
    assert_eq!(calls[0]["images"], json!([hex(&sha256(&png))]));
    assert_eq!(calls[0]["arguments"], a);
    assert_eq!(
        (&calls[1]["result"], &calls[2]["result"]),
        (&Value::Null, &Value::Null)
    );
    assert_eq!(calls[3]["arguments"], Value::Null);
    assert_eq!(calls[7]["arguments"], json!({"actions": []}));
    assert_eq!(calls[7]["result"], rest_err);
    assert_eq!(
        (&calls[8]["arguments"], &calls[8]["result"]),
        (&Value::Null, &Value::Null)
    );
    assert_eq!(
        got.last().unwrap()["end"],
        json!({"calls": 9, "approvals": 0, "images": 1, "partial_images": 0, "state": "incomplete"})
    );
}

#[test]
fn trajectory_export_keeps_a_jpeg_s_type() {
    // Observations whose PNG was over max_bytes came as JPEGs: over MCP, over REST, and as an
    // approval's screen. Each is kept, its type in its line, and written as SHA256.jpg; a PNG
    // beside them stays SHA256.png.
    let jpeg1 = b"\xFF\xD8\xFF\xE0 one".to_vec();
    let jpeg2: Vec<u8> = [0xFF, 0xD8, 0xFF, 0xDB]
        .into_iter()
        .chain((0..70_000u32).map(|i| (i % 249) as u8))
        .collect();
    let png = b"\x89PNG\r\n\x1a\n".to_vec();
    let (s1, s2, sp) = (sha256(&jpeg1), sha256(&jpeg2), sha256(&png));
    let ap = "ap-0123456789abcdef01234567";
    let observe_reply = json!({"jsonrpc": "2.0", "id": 1, "result": {"resultType": "complete",
        "content": [{"type": "image", "data": STANDARD.encode(&jpeg1), "mimeType": "image/jpeg"}],
        "structuredContent": {"frame": 7, "image": {"mime_type": "image/jpeg", "sha256": hex(&s1)}},
        "isError": false}})
    .to_string();
    let rest_reply =
        json!({"frame": 8, "image": {"width": 4, "height": 2, "mime_type": "image/png",
        "sha256": hex(&sp), "data": STANDARD.encode(&png)}})
        .to_string();
    let mut recs: Vec<Rec> = Vec::new();
    recs.extend(call(
        1,
        1,
        "mcp",
        "observe",
        &tools_call(1, "observe", json!({"handle": H, "max_bytes": 16384})),
        Some((200, "application/json", observe_reply.as_bytes(), true)),
    ));
    recs.extend(call(
        2,
        2,
        "rest",
        "observe",
        &json!({}),
        Some((200, "application/json", rest_reply.as_bytes(), true)),
    ));
    for p in image_payloads(&s2, &jpeg2) {
        recs.push((2500, kind::IMAGE, p));
    }
    let based_on = json!({"frame": 7, "sha256": hex(&s1), "mime_type": "image/jpeg"});
    let screen = json!({"step": "0.7.1", "frame": 7, "width": 1024, "height": 768,
        "image": {"width": 1024, "height": 768, "mime_type": "image/jpeg", "sha256": hex(&s2),
                  "bytes": jpeg2.len()},
        "targets": [{"x": 1, "y": 2}], "binds": "targets"});
    recs.push(event(
        2600,
        json!({"event": "approval", "approval": ap, "status": "pending", "call": null,
               "via": null, "action": "pointer", "command": "click 1,2 left x1",
               "based_on": based_on, "screen": screen, "safety_checks": null}),
    ));
    let data = build(&recs, false);
    let (t, _) = export_trajectory(&data, ID, |_| Ok(key())).unwrap();
    let got = lines(&t.lines);
    let c1 = &got[1]["call"];
    assert_eq!(c1["images"], json!([hex(&s1)]));
    assert_eq!(c1["result"]["image"]["mime_type"], "image/jpeg");
    assert_eq!(got[2]["call"]["images"], json!([hex(&sp)]));
    let approval = &got[3]["approval"];
    assert_eq!(approval["based_on"], based_on);
    assert_eq!(approval["screen"]["image"]["mime_type"], "image/jpeg");
    assert_eq!(
        t.images,
        vec![(s1, jpeg1.clone()), (sp, png.clone()), (s2, jpeg2.clone())]
    );

    let tmp = tempfile::tempdir().unwrap();
    assert_eq!(write_images(tmp.path(), &t.images).unwrap(), 3);
    let mut names: Vec<String> = std::fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    let mut want = vec![
        format!("{}.jpg", hex(&s1)),
        format!("{}.jpg", hex(&s2)),
        format!("{}.png", hex(&sp)),
    ];
    want.sort();
    assert_eq!(names, want);
    assert_eq!(
        std::fs::read(tmp.path().join(image_file(&s2, &jpeg2))).unwrap(),
        jpeg2
    );
}

#[test]
fn trajectory_export_counts_partial_images() {
    let whole: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
    let cut: Vec<u8> = (0..140_000u32).map(|i| (i % 241) as u8).collect();
    let (sw, sc) = (sha256(&whole), sha256(&cut));
    let mut recs: Vec<Rec> = Vec::new();
    for p in image_payloads(&sw, &whole) {
        recs.push((10, kind::IMAGE, p));
    }
    // A set cut short: its last piece never came.
    let pieces = image_payloads(&sc, &cut);
    assert_eq!(pieces.len(), 3);
    for p in &pieces[..2] {
        recs.push((20, kind::IMAGE, p.clone()));
    }
    // A set whose pieces don't make its hash.
    let lying = [9u8; 32];
    for p in image_payloads(&lying, b"not that") {
        recs.push((30, kind::IMAGE, p));
    }
    let data = build(&recs, true);
    let (t, _) = export_trajectory(&data, ID, |_| Ok(key())).unwrap();
    let got = lines(&t.lines);
    assert_eq!(
        got.last().unwrap()["end"],
        json!({"calls": 0, "approvals": 0, "images": 1, "partial_images": 2, "state": "incomplete"})
    );
    assert_eq!(t.images, vec![(sw, whole)]);
    let tmp = tempfile::tempdir().unwrap();
    write_images(tmp.path(), &t.images).unwrap();
    let names: Vec<String> = std::fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, [format!("{}.png", hex(&sw))]);
}

/// A `{"mark": …}` line per mark, at its `mark` event among the
/// calls, with when and why it ended: its `mark_ended`, the recording's `end` (`closed`), or
/// none yet in a recording still being written.
#[test]
fn trajectory_export_lists_the_agents_marks_with_their_ends() {
    let mark = |t_us: u64, id: u64, kind: &str, label: &str| {
        event(
            t_us,
            json!({"event": "mark", "call": 1, "by": "dev", "id": id, "type": kind,
                "rect": {"x": 10, "y": 20, "width": 30, "height": 40}, "label": label, "text": "",
                "screen": {"width": 1024, "height": 768}}),
        )
    };
    let annotate = tools_call(1, "annotate", json!({"handle": H}));
    let act = tools_call(2, "act", json!({"handle": H}));
    let done = br#"{"jsonrpc":"2.0","id":1,"result":{"content":[],"structuredContent":{}}}"#;
    let recs = [
        call(1, 1, "mcp", "annotate", &annotate, None),
        vec![
            mark(1_500, 1, "circle", "Sign in"),
            mark(1_501, 2, "box", "Code"),
            mark(1_502, 3, "point", ""),
        ],
        call(
            2,
            2,
            "mcp",
            "act",
            &act,
            Some((200, "application/json", done, true)),
        ),
        vec![event(
            3_000,
            json!({"event": "mark_ended", "ids": [1], "why": "expired"}),
        )],
    ]
    .concat();
    let ended = |data: &[u8]| -> Vec<(String, Value, Value)> {
        let (t, _) = export_trajectory(data, ID, |_| Ok(key())).unwrap();
        lines(&t.lines)
            .into_iter()
            .filter_map(|l| {
                let (what, v) = l
                    .as_object()?
                    .iter()
                    .next()
                    .map(|(k, v)| (k.clone(), v.clone()))?;
                match what.as_str() {
                    "call" => Some((
                        format!("call {}", v["tool"].as_str()?),
                        Value::Null,
                        Value::Null,
                    )),
                    "mark" => Some((
                        format!("mark {}", v["id"]),
                        v["ended_ms"].clone(),
                        v["ended"].clone(),
                    )),
                    _ => None,
                }
            })
            .collect()
    };
    // Still being written: the marks not ended have no end yet.
    let open = |s: &str| (s.to_owned(), Value::Null, Value::Null);
    assert_eq!(
        ended(&build(&recs, true)),
        [
            open("call annotate"),
            ("mark 1".into(), json!(3), json!("expired")),
            open("mark 2"),
            open("mark 3"),
            open("call act"),
        ]
    );
    // The session's end ends the rest.
    let whole = [
        recs,
        vec![event(9_000, json!({"event": "end", "reason": "closed"}))],
    ]
    .concat();
    assert_eq!(
        ended(&build(&whole, false)),
        [
            open("call annotate"),
            ("mark 1".into(), json!(3), json!("expired")),
            ("mark 2".into(), json!(9), json!("closed")),
            ("mark 3".into(), json!(9), json!("closed")),
            open("call act"),
        ]
    );
    let (t, _) = export_trajectory(&build(&whole, false), ID, |_| Ok(key())).unwrap();
    assert_eq!(
        lines(&t.lines)[2],
        json!({"mark": {"t_ms": 1, "call": 1, "by": "dev", "id": 1, "type": "circle",
            "rect": {"x": 10, "y": 20, "width": 30, "height": 40}, "label": "Sign in", "text": "",
            "screen": {"width": 1024, "height": 768}, "ended_ms": 3, "ended": "expired"}})
    );
}
