use axum::http::HeaderMap;
use serde_json::{Value, json};

use super::*;

const H: &str = "sh-000000000000000000000000";

fn meta() -> Value {
    json!({"io.modelcontextprotocol/protocolVersion": VERSION, "io.modelcontextprotocol/clientCapabilities": {}})
}

fn request(method: &str, mut params: Value) -> Request {
    if params.is_object() && params.get("_meta").is_none() {
        params["_meta"] = meta();
    }
    Request {
        id: json!(7),
        method: method.to_owned(),
        params,
    }
}

/// The headers a client sends for `request`, then `changes` (a `None` value removes one).
pub(super) fn headers(request: &Request, changes: &[(&str, Option<&str>)]) -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert("mcp-protocol-version", VERSION.parse().unwrap());
    h.insert("mcp-method", request.method.parse().unwrap());
    if let Some(name) = request.params.get("name").and_then(Value::as_str) {
        h.insert("mcp-name", name.parse().unwrap());
    }
    if let Some(handle) = request
        .params
        .get("arguments")
        .and_then(|a| a.get("handle"))
    {
        let text = match handle {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        h.insert("mcp-param-handle", text.parse().unwrap());
    }
    for (name, value) in changes {
        match value {
            Some(v) => {
                h.insert(
                    HeaderName::from_bytes(name.as_bytes()).unwrap(),
                    HeaderValue::from_bytes(v.as_bytes()).unwrap(),
                );
            }
            None => {
                h.remove(*name);
            }
        }
    }
    h
}

fn b64(s: &[u8]) -> String {
    format!("=?base64?{}?=", BASE64.encode(s))
}

#[test]
fn mcp_validates_headers_and_meta() {
    let discover = request("server/discover", json!({}));
    let close = request(
        "tools/call",
        json!({"name": "session_close", "arguments": {"handle": H}}),
    );
    let other = "sh-111111111111111111111111";
    let bad_utf8 = b64(&[0xff]);
    let name_b64 = b64(b"session_close");
    let handle_b64 = b64(H.as_bytes());
    let padded = format!("  {H}\t");
    let version_b64 = b64(VERSION.as_bytes());
    let int_handle = request(
        "tools/call",
        json!({"name": "session_close", "arguments": {"handle": 5}}),
    );
    let bool_handle = request(
        "tools/call",
        json!({"name": "shell_run", "arguments": {"handle": true}}),
    );
    let obj_handle = request(
        "tools/call",
        json!({"name": "session_close", "arguments": {"handle": {"a": 1}}}),
    );
    let float_handle = request(
        "tools/call",
        json!({"name": "session_close", "arguments": {"handle": 1.5}}),
    );
    let no_handle = request(
        "tools/call",
        json!({"name": "session_close", "arguments": {}}),
    );
    let null_handle = request(
        "tools/call",
        json!({"name": "session_close", "arguments": {"handle": null}}),
    );
    let open_handle = request(
        "tools/call",
        json!({"name": "session_open", "arguments": {"handle": H}}),
    );
    let unknown_handle = request(
        "tools/call",
        json!({"name": "no_such", "arguments": {"handle": H}}),
    );
    let literal = request(
        "tools/call",
        json!({"name": "=?base64?abc", "arguments": {}}),
    );
    let sentinel_name = request(
        "tools/call",
        json!({"name": "=?base64?x?=", "arguments": {}}),
    );
    let sentinel_b64 = b64(b"=?base64?x?=");
    let v = |version: Value, caps: Value| json!({"_meta": {"io.modelcontextprotocol/protocolVersion": version, "io.modelcontextprotocol/clientCapabilities": caps}});
    // (what, request, header changes, the error code or 0 for valid)
    type Case<'a> = (&'a str, &'a Request, Vec<(&'a str, Option<&'a str>)>, i64);
    let cases: Vec<Case> = vec![
        ("valid", &discover, vec![], 0),
        (
            "no MCP-Protocol-Version",
            &discover,
            vec![("mcp-protocol-version", None)],
            HEADER_MISMATCH,
        ),
        (
            "another MCP-Protocol-Version",
            &discover,
            vec![("mcp-protocol-version", Some("2025-11-25"))],
            HEADER_MISMATCH,
        ),
        (
            "an MCP-Protocol-Version in base64",
            &discover,
            vec![("mcp-protocol-version", Some(&version_b64))],
            0,
        ),
        (
            "no Mcp-Method",
            &discover,
            vec![("mcp-method", None)],
            HEADER_MISMATCH,
        ),
        (
            "another Mcp-Method",
            &discover,
            vec![("mcp-method", Some("tools/list"))],
            HEADER_MISMATCH,
        ),
        (
            "Mcp-Method in capitals",
            &discover,
            vec![("mcp-method", Some("SERVER/DISCOVER"))],
            HEADER_MISMATCH,
        ),
        (
            "padded values",
            &discover,
            vec![
                ("mcp-method", Some(" \tserver/discover  ")),
                ("mcp-protocol-version", Some("  2026-07-28 ")),
            ],
            0,
        ),
        ("a valid call", &close, vec![], 0),
        (
            "no Mcp-Name",
            &close,
            vec![("mcp-name", None)],
            HEADER_MISMATCH,
        ),
        (
            "another Mcp-Name",
            &close,
            vec![("mcp-name", Some("session_open"))],
            HEADER_MISMATCH,
        ),
        (
            "Mcp-Name in base64",
            &close,
            vec![("mcp-name", Some(&name_b64))],
            0,
        ),
        (
            "base64 without padding",
            &close,
            vec![("mcp-name", Some("=?base64?c2Vzc2lvbl9jbG9zZQ?="))],
            HEADER_MISMATCH,
        ),
        (
            "base64 with bad characters",
            &close,
            vec![("mcp-name", Some("=?base64?c2Vzc2lv!!!bl9jbG9zZQ==?="))],
            HEADER_MISMATCH,
        ),
        (
            "base64 that isn't UTF-8",
            &close,
            vec![("mcp-name", Some(&bad_utf8))],
            HEADER_MISMATCH,
        ),
        ("a literal name with only the prefix", &literal, vec![], 0),
        (
            "a literal name in the sentinel's shape, sent in base64",
            &sentinel_name,
            vec![("mcp-name", Some(&sentinel_b64))],
            0,
        ),
        (
            "a literal name in the sentinel's shape, sent as it is",
            &sentinel_name,
            vec![("mcp-name", Some("=?base64?x?="))],
            HEADER_MISMATCH,
        ),
        (
            "no Mcp-Param-Handle",
            &close,
            vec![("mcp-param-handle", None)],
            HEADER_MISMATCH,
        ),
        (
            "another Mcp-Param-Handle",
            &close,
            vec![("mcp-param-handle", Some(other))],
            HEADER_MISMATCH,
        ),
        (
            "Mcp-Param-Handle in base64",
            &close,
            vec![("mcp-param-handle", Some(&handle_b64))],
            0,
        ),
        (
            "Mcp-Param-Handle padded",
            &close,
            vec![("mcp-param-handle", Some(&padded))],
            0,
        ),
        (
            "invalid base64 in Mcp-Param-Handle",
            &close,
            vec![("mcp-param-handle", Some("=?base64?c2g?="))],
            HEADER_MISMATCH,
        ),
        ("an integer handle", &int_handle, vec![], 0),
        (
            "an integer handle and another header",
            &int_handle,
            vec![("mcp-param-handle", Some("6"))],
            HEADER_MISMATCH,
        ),
        ("a boolean handle", &bool_handle, vec![], 0),
        (
            "a boolean handle as TRUE",
            &bool_handle,
            vec![("mcp-param-handle", Some("TRUE"))],
            HEADER_MISMATCH,
        ),
        (
            "an object handle",
            &obj_handle,
            vec![("mcp-param-handle", Some(r#"{"a":1}"#))],
            HEADER_MISMATCH,
        ),
        (
            "a float handle",
            &float_handle,
            vec![("mcp-param-handle", Some("1.5"))],
            HEADER_MISMATCH,
        ),
        (
            "no handle: the header is ignored",
            &no_handle,
            vec![("mcp-param-handle", Some("anything"))],
            0,
        ),
        (
            "a null handle: the header is ignored",
            &null_handle,
            vec![("mcp-param-handle", Some("anything"))],
            0,
        ),
        (
            "session_open has no handle parameter",
            &open_handle,
            vec![("mcp-param-handle", None)],
            0,
        ),
        (
            "an unknown tool has no handle parameter",
            &unknown_handle,
            vec![("mcp-param-handle", None)],
            0,
        ),
    ];
    for (what, request, changes, want) in cases {
        let got = validate(&headers(request, &changes), request).map(drop);
        match want {
            0 => assert!(got.is_ok(), "{what}: {got:?}"),
            code => {
                let e = got.expect_err(what);
                assert_eq!(
                    (e.code, e.status),
                    (code, StatusCode::BAD_REQUEST),
                    "{what}: {e:?}"
                );
            }
        }
    }

    // Each _meta failure is -32602, before the headers are compared.
    let bad_meta = [
        request("server/discover", json!([])),
        request("server/discover", Value::Null),
        Request {
            params: json!({}),
            ..discover.clone()
        },
        request("server/discover", json!({"_meta": []})),
        request("server/discover", v(json!(2026), json!({}))),
        request(
            "server/discover",
            json!({"_meta": {"io.modelcontextprotocol/clientCapabilities": {}}}),
        ),
        request(
            "server/discover",
            json!({"_meta": {"io.modelcontextprotocol/protocolVersion": VERSION}}),
        ),
        request("server/discover", v(json!(VERSION), json!([]))),
    ];
    for r in &bad_meta {
        let e = validate(
            &headers(r, &[("mcp-protocol-version", Some("2025-11-25"))]),
            r,
        )
        .unwrap_err();
        assert_eq!(
            (e.code, e.status),
            (INVALID_PARAMS, StatusCode::BAD_REQUEST),
            "{:?}: {e:?}",
            r.params
        );
    }
    let no_tool_name = request("tools/call", json!({"name": 5, "arguments": {}}));
    let e = validate(
        &headers(&no_tool_name, &[("mcp-name", Some("5"))]),
        &no_tool_name,
    )
    .unwrap_err();
    assert_eq!(
        (e.code, e.status),
        (INVALID_PARAMS, StatusCode::BAD_REQUEST)
    );
    // The missing header comes first, though.
    let e = validate(
        &headers(&bad_meta[2], &[("mcp-protocol-version", None)]),
        &bad_meta[2],
    )
    .unwrap_err();
    assert_eq!(e.code, HEADER_MISMATCH);

    // An unsupported version: its data.
    let old = request("server/discover", v(json!("2025-11-25"), json!({})));
    let e = validate(
        &headers(&old, &[("mcp-protocol-version", Some("2025-11-25"))]),
        &old,
    )
    .unwrap_err();
    assert_eq!(
        (e.code, e.status),
        (UNSUPPORTED_VERSION, StatusCode::BAD_REQUEST)
    );
    assert_eq!(
        e.data,
        Some(json!({"supported": [VERSION], "requested": "2025-11-25"}))
    );

    // The body's message: requests, notifications and the rest.
    for bad in [
        json!([]),
        json!({"jsonrpc": "2.0", "id": 1}),
        json!({"jsonrpc": "1.0", "id": 1, "method": "m"}),
        json!({"jsonrpc": "2.0", "id": null, "method": "m"}),
        json!({"jsonrpc": "2.0", "id": 1.5, "method": "m"}),
        json!({"jsonrpc": "2.0", "id": {}, "method": "m"}),
        json!({"jsonrpc": "2.0", "id": 1, "result": {}}),
        json!({"jsonrpc": "2.0", "method": 5}),
    ] {
        let e = classify(bad.clone()).expect_err("invalid");
        assert_eq!(
            (e.code, e.status),
            (INVALID_REQUEST, StatusCode::BAD_REQUEST),
            "{bad}"
        );
    }
    assert_eq!(
        classify(json!({"jsonrpc": "2.0", "method": "notifications/cancelled"})).unwrap(),
        None
    );
    for id in [json!(0), json!(-3), json!("s-1"), json!(u64::MAX)] {
        let r = classify(json!({"jsonrpc": "2.0", "id": id, "method": "m"}))
            .unwrap()
            .unwrap();
        assert_eq!(r.id, id);
    }
}

/// The schema keywords tool definitions may use.
const ALLOWED_KEYWORDS: [&str; 16] = [
    "type",
    "description",
    "enum",
    "minimum",
    "maximum",
    "minLength",
    "maxLength",
    "pattern",
    "default",
    "properties",
    "required",
    "additionalProperties",
    "x-mcp-header",
    // act's actions and a drag's path.
    "items",
    "minItems",
    "maxItems",
];

/// Every keyword allowed, every type one string, every object closed; the x-mcp-headers found.
pub(super) fn walk_schema(schema: &Value, at: &str, headers: &mut Vec<String>) {
    let obj = schema
        .as_object()
        .unwrap_or_else(|| panic!("{at}: not an object"));
    for k in obj.keys() {
        assert!(
            ALLOWED_KEYWORDS.contains(&k.as_str()),
            "{at}: the keyword {k}"
        );
    }
    if let Some(t) = obj.get("type") {
        assert!(t.is_string(), "{at}: type {t}");
    }
    if obj.contains_key("x-mcp-header") {
        headers.push(at.to_owned());
    }
    if let Some(props) = obj.get("properties").and_then(Value::as_object) {
        for (name, sub) in props {
            walk_schema(sub, &format!("{at}.{name}"), headers);
        }
        assert_eq!(
            obj["additionalProperties"], false,
            "{at}: an object is closed"
        );
    }
    if let Some(sub @ Value::Object(_)) = obj.get("additionalProperties") {
        walk_schema(sub, &format!("{at}[*]"), headers);
    }
    if let Some(sub) = obj.get("items") {
        walk_schema(sub, &format!("{at}[]"), headers);
    }
}

#[test]
fn mcp_tool_definitions_follow_the_rules() {
    let tools = TOOL_LIST.as_array().expect("an array");
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, tools::NAMES);
    // session_open's ephemeral, after target, its keywords, patterns and
    // bounds as the spec fixes them (descriptions aside).
    let open = &tools[0]["inputSchema"]["properties"];
    let names: Vec<&String> = open.as_object().unwrap().keys().collect();
    assert_eq!(names[..2], ["target", "ephemeral"]);
    let mut ephemeral = open["ephemeral"].clone();
    fn strip(v: &mut Value) {
        if let Some(o) = v.as_object_mut() {
            o.remove("description");
            o.values_mut().for_each(strip);
        }
    }
    strip(&mut ephemeral);
    assert_eq!(
        ephemeral,
        json!({"type": "object",
          "properties": {
            "kind": {"type": "string", "enum": ["ssh", "vnc"]},
            "url": {"type": "string"},
            "user": {"type": "string"},
            "host_key_sha256": {"type": "string", "pattern": "^SHA256:[A-Za-z0-9+/]{43}$"},
            "cert_sha256": {"type": "string", "pattern": "^[0-9a-f]{64}$"},
            "name": {"type": "string", "pattern": "^sbx-[a-z0-9][a-z0-9-]{0,58}$"},
            "ttl_ms": {"type": "integer", "minimum": 10000, "maximum": 604800000, "default": 3600000}},
          "required": ["kind", "url"], "additionalProperties": false})
    );
    let description = tools[0]["description"].as_str().unwrap();
    for word in ["ephemeral", "suspends", "resumed=true", "session_close"] {
        assert!(description.contains(word), "session_open says {word}");
    }
    let hints = |r: bool, d: Option<bool>, i: Option<bool>| {
        let mut a = json!({"readOnlyHint": r});
        if let Some(d) = d {
            a["destructiveHint"] = d.into();
        }
        if let Some(i) = i {
            a["idempotentHint"] = i.into();
        }
        a["openWorldHint"] = false.into();
        a
    };
    let table = [
        (
            "Open a session",
            hints(false, Some(false), Some(true)),
            vec!["open_key"],
            // A desktop's image profile. Target or ephemeral, one of them.
            vec!["target", "ephemeral", "idle_ttl_ms", "run_id", "image"],
        ),
        (
            "Close a session",
            hints(false, Some(true), Some(false)),
            vec!["handle"],
            // Its run.
            vec!["run_id"],
        ),
        (
            "Run a command",
            hints(false, Some(true), Some(true)),
            vec!["handle", "cmd"],
            vec![
                "workdir",
                "env",
                "login",
                "shell",
                "stdin",
                "tty",
                "cols",
                "rows",
                "view",
                "yield_ms",
                "timeout_ms",
                "max_output_tokens",
                "justification",
                "sudo",
                "sudo_secret_ref",
                "step",
                "call_id",
                "run_id",
            ],
        ),
        (
            "Write to a job",
            hints(false, Some(true), Some(false)),
            vec!["handle", "job"],
            vec![
                "chars",
                "eof",
                "signal",
                "offset",
                "yield_ms",
                "max_output_tokens",
                "view",
                "step",
                "call_id",
                "run_id",
            ],
        ),
        (
            "Read a file",
            hints(true, None, None),
            vec!["handle", "path"],
            vec!["offset", "limit", "run_id"],
        ),
        (
            "Write or edit a file",
            hints(false, Some(true), Some(true)),
            vec!["handle", "path", "if_match"],
            vec!["content", "encoding", "edit", "step", "call_id", "run_id"],
        ),
        (
            "Wait for a job",
            hints(true, None, None),
            // A job or an approval, exactly one, which the server checks.
            vec!["handle"],
            vec![
                "job",
                "approval_id",
                "offset",
                "timeout_ms",
                "max_output_tokens",
                "view",
                "run_id",
            ],
        ),
        // A desktop's two tools, after wait_event.
        (
            "See the screen",
            hints(true, None, None),
            vec!["handle"],
            vec![
                "region",
                "space",
                "if_changed_since",
                "max_bytes",
                "draw_cursor",
                "settle",
                "run_id",
            ],
        ),
        (
            "Use the pointer and keyboard",
            hints(false, Some(true), Some(true)),
            vec!["handle", "actions"],
            vec![
                "space",
                "return",
                "justification",
                // A model's safety checks.
                "model_safety",
                "settle",
                "step",
                "call_id",
                "run_id",
            ],
        ),
        // After act.
        (
            "Ask for a person",
            hints(false, Some(false), Some(true)),
            vec!["handle", "kind", "reason"],
            vec!["timeout_ms", "run_id"],
        ),
        // last.
        (
            "Draw on the person's view",
            hints(false, Some(false), Some(false)),
            vec!["handle"],
            vec!["marks", "space", "clear", "ttl_ms", "run_id"],
        ),
    ];
    assert_eq!(tools.len(), table.len(), "eleven tools");
    for (tool, (title, annotations, required, optional)) in tools.iter().zip(table) {
        let name = tool["name"].as_str().unwrap();
        let keys: Vec<&String> = tool.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            ["name", "title", "description", "inputSchema", "annotations"],
            "{name}"
        );
        assert_eq!(tool["title"], title, "{name}");
        assert_eq!(tool["annotations"], annotations, "{name}");
        let description = tool["description"].as_str().unwrap();
        assert!(
            (1..=2000).contains(&description.len()),
            "{name}: {} bytes",
            description.len()
        );
        let schema = tool["inputSchema"].as_object().unwrap();
        let keys: Vec<&String> = schema.keys().collect();
        assert_eq!(
            keys,
            ["type", "properties", "required", "additionalProperties"],
            "{name}"
        );
        assert_eq!(
            (&schema["type"], &schema["additionalProperties"]),
            (&json!("object"), &json!(false))
        );
        let mut headers = Vec::new();
        walk_schema(&tool["inputSchema"], name, &mut headers);
        let props: Vec<&str> = schema["properties"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        let mut want: Vec<&str> = required.iter().chain(&optional).copied().collect();
        let mut got = props.clone();
        want.sort_unstable();
        got.sort_unstable();
        assert_eq!(got, want, "{name}: properties");
        let mut req: Vec<&str> = schema["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let mut want_req = required.clone();
        req.sort_unstable();
        want_req.sort_unstable();
        assert_eq!(req, want_req, "{name}: required");
        if tools::has_handle(name) {
            assert_eq!(headers, [format!("{name}.handle")], "{name}");
            let mut handle = schema["properties"]["handle"].clone();
            assert!(handle["description"].is_string());
            handle.as_object_mut().unwrap().remove("description");
            assert_eq!(
                handle,
                json!({"type": "string", "pattern": "^sh-[0-9a-f]{24}$", "x-mcp-header": "Handle"})
            );
        } else {
            assert!(headers.is_empty(), "{name}: {headers:?}");
        }
        for (field, pattern) in [
            (
                "step",
                r"^(0|[1-9][0-9]{0,9})\.(0|[1-9][0-9]{0,9})\.(0|[1-9][0-9]{0,9})$",
            ),
            ("call_id", "^[A-Za-z0-9._:-]{1,128}$"),
            // LANE or RUN/LANE.
            ("run_id", "^([A-Za-z0-9._:-]{1,64}/)?[A-Za-z0-9._:-]{1,64}$"),
        ] {
            if let Some(p) = schema["properties"].get(field) {
                assert_eq!(
                    (&p["type"], &p["pattern"]),
                    (&json!("string"), &json!(pattern)),
                    "{name}.{field}"
                );
            }
        }
    }
    // No combinators anywhere.
    for word in [
        "$ref", "$defs", "allOf", "anyOf", "oneOf", "\"not\"", "\"if\"", "\"then\"", "\"else\"",
    ] {
        assert!(!TOOLS.contains(word), "{word}");
    }
    let edit = &tools[5]["inputSchema"]["properties"]["edit"];
    assert_eq!(edit["additionalProperties"], false);
    let env = &tools[2]["inputSchema"]["properties"]["env"];
    assert_eq!(env["additionalProperties"], json!({"type": "string"}));
    let wait = &tools[6]["inputSchema"]["properties"]["timeout_ms"];
    assert_eq!(
        (&wait["minimum"], &wait["maximum"], &wait["default"]),
        (&json!(0), &json!(300000), &json!(10000))
    );
    // wait_event's approval_id, after job.
    let wait = tools[6]["inputSchema"]["properties"].as_object().unwrap();
    let keys: Vec<&str> = wait.keys().map(String::as_str).collect();
    assert_eq!(&keys[..3], ["handle", "job", "approval_id"]);
    assert_eq!(wait["approval_id"]["pattern"], "^ap-[0-9a-f]{24}$");
    assert!(
        tools[6]["description"]
            .as_str()
            .unwrap()
            .contains("approval_id")
    );
    // The acting tools say a call may need the user's confirmation.
    for i in [2, 3, 5, 8] {
        let description = tools[i]["description"].as_str().unwrap();
        assert!(description.contains("confirmation"), "{}", tools[i]["name"]);
        assert!(
            description.contains("approval_required"),
            "{}",
            tools[i]["name"]
        );
    }
    // The whole tools/list result, compact.
    let list = complete(json!({"tools": *TOOL_LIST, "ttlMs": TTL_MS, "cacheScope": "private"}));
    let size = list.to_string().len();
    assert!(size <= 32_768, "tools/list is {size} bytes");
    assert!(INSTRUCTIONS.len() <= 2000);
    for word in [
        "session_open",
        "wait_event",
        "next_offset",
        "if_match",
        "call_id",
        "run_id",
        // Confirmations.
        "input_required",
        "approval_required",
        "approval_id",
        "policy_denied",
        // Kills and limits.
        "agent_killed",
        "rate_limited",
        "retry_after",
        // Desktops.
        "observe",
        "if_changed_since",
        "region",
        "act",
        // The input lease.
        "control_revoked",
        "paused",
        "lease_returned",
        // Settling and staleness.
        "settle",
        "stale_observation",
    ] {
        assert!(INSTRUCTIONS.contains(word), "{word}");
    }
    assert!(INSTRUCTIONS.ends_with(
        " If a person takes over or pauses a session, its calls fail with control_revoked or \
         paused: call wait_event with only the handle until it says lease_returned, then use its \
         step."
    ));
    // wait_event's lease form: its texts; its title and schema stay.
    let wait = &tools[6];
    assert_eq!(wait["title"], "Wait for a job");
    assert_eq!(wait["annotations"]["readOnlyHint"], true);
    assert!(wait["description"].as_str().unwrap().contains(
        "(event=approval_decided, or event=timeout while it waits). With neither job nor \
         approval_id, it waits while a person has taken over or paused the session: \
         event=lease_returned once you hold it again (what they did, a new screen on a desktop, \
         and the step to use), or event=timeout. It is read-only"
    ));
    assert_eq!(
        wait["inputSchema"]["properties"]["job"]["description"],
        "The job's id (j-…), from shell_run. Give at most one of job and approval_id; with \
         neither, wait_event waits for the session's lease."
    );
    assert_eq!(wait["inputSchema"]["required"], json!(["handle"]));
    // settle: the same closed object on observe and act, no required; its
    // until has no default, which each description gives.
    for (i, default) in [
        (7, "until quiet by default"),
        (8, "until change_then_quiet"),
    ] {
        let settle = &tools[i]["inputSchema"]["properties"]["settle"];
        let props = settle["properties"].as_object().unwrap();
        let keys: Vec<&str> = props.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            ["until", "min_ms", "quiet_ms", "timeout_ms", "ignore"],
            "{i}"
        );
        assert!(settle.get("required").is_none());
        assert_eq!(settle["additionalProperties"], false);
        assert_eq!(
            props["until"]["enum"],
            json!(["change_then_quiet", "quiet", "change"])
        );
        assert!(props["until"].get("default").is_none());
        for (k, min, max, d) in [
            ("min_ms", 0, 10_000, 0),
            ("quiet_ms", 50, 5000, 300),
            ("timeout_ms", 100, 25_000, 2000),
        ] {
            assert_eq!(
                (
                    &props[k]["minimum"],
                    &props[k]["maximum"],
                    &props[k]["default"]
                ),
                (&json!(min), &json!(max), &json!(d)),
                "{k}"
            );
        }
        assert_eq!(props["ignore"]["maxItems"], 16);
        let mut region = tools[7]["inputSchema"]["properties"]["region"].clone();
        let mut item = props["ignore"]["items"].clone();
        region.as_object_mut().unwrap().remove("description");
        item.as_object_mut().unwrap().remove("description");
        assert_eq!(item, region);
        let description = tools[i]["description"].as_str().unwrap();
        assert!(description.contains("settle"), "{i}");
        assert!(
            settle["description"].as_str().unwrap().contains(default)
                || description.contains(default),
            "{i}"
        );
    }
    // request_human: its schema, and what it says of waiting.
    let human = &tools[9];
    assert_eq!(human["name"], "request_human");
    let props = &human["inputSchema"]["properties"];
    assert_eq!(
        props["kind"]["enum"],
        json!(["captcha", "2fa", "login", "approval", "other"])
    );
    assert_eq!(
        (&props["reason"]["minLength"], &props["reason"]["maxLength"]),
        (&json!(1), &json!(500))
    );
    assert_eq!(
        (
            &props["timeout_ms"]["type"],
            &props["timeout_ms"]["minimum"],
            &props["timeout_ms"]["maximum"],
            &props["timeout_ms"]["default"]
        ),
        (
            &json!("integer"),
            &json!(10_000),
            &json!(3_600_000),
            &json!(600_000)
        )
    );
    let description = human["description"].as_str().unwrap();
    for word in ["wait_event", "lease_returned", "timeout_ms"] {
        assert!(description.contains(word), "{word}");
    }
    // Every run_id is the short text, so tools/list stays within its budget.
    for tool in tools {
        if let Some(run_id) = tool["inputSchema"]["properties"].get("run_id") {
            assert_eq!(
                run_id["description"],
                "Optional: LANE or RUN/LANE. An unguessable RUN (a UUID) keeps the session to your \
                 run; a LANE's acting calls run in order, one at a time.",
                "{}",
                tool["name"]
            );
        }
    }
    let act = tools[8]["description"].as_str().unwrap();
    for word in ["stale_observation", "settled=false", "wait {ms}"] {
        assert!(act.contains(word), "{word}");
    }
    // model_safety: its schema, and what the description says of it.
    let mut safety = tools[8]["inputSchema"]["properties"]["model_safety"].clone();
    assert!(safety["description"].is_string());
    for p in ["id", "code", "message"] {
        let item = safety["items"]["properties"][p].as_object_mut().unwrap();
        assert!(item.remove("description").unwrap().is_string(), "{p}");
    }
    safety.as_object_mut().unwrap().remove("description");
    assert_eq!(
        safety,
        json!({"type": "array", "minItems": 1, "maxItems": 8, "items": {"type": "object",
            "properties": {"id": {"type": "string", "minLength": 1, "maxLength": 128},
                "code": {"type": "string", "minLength": 1, "maxLength": 64},
                "message": {"type": "string", "minLength": 1, "maxLength": 1000}},
            "required": ["id", "message"], "additionalProperties": false}})
    );
    for word in [
        "model_safety",
        "acknowledged",
        "as when it was held",
        "acting again asks again",
        "stopped says why",
    ] {
        assert!(act.contains(word), "{word}");
    }
    assert!(!act.contains("150 ms"), "the quiet wait is gone");
}

/// The answer to a call whose node didn't answer is a result as every other: the tool error
/// `busy`, with `resultType` and `serverInfo`; an older client's has no `resultType`.
#[tokio::test]
async fn a_call_whose_node_didnt_answer_is_a_complete_busy_result() {
    use http_body_util::BodyExt;
    let call = br#"{"jsonrpc": "2.0", "id": 7, "method": "tools/call"}"#;
    let answer = |older| async move {
        let response = busy(call, "the node that holds the session", "timed out", older);
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };
    let newer = answer(false).await;
    assert_eq!(newer["id"], 7);
    let result = &newer["result"];
    assert_eq!(result["resultType"], "complete", "{newer}");
    assert_eq!(
        result["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "salsa"
    );
    assert_eq!(result["isError"], true);
    assert_eq!(
        result["structuredContent"],
        json!({"code": "busy", "retryable": true, "message":
            "the node that holds the session didn't answer (timed out): try again shortly"})
    );
    let older = answer(true).await;
    assert_eq!(older["result"]["isError"], true);
    assert_eq!(older["result"]["structuredContent"]["code"], "busy");
    assert!(older["result"].get("resultType").is_none(), "{older}");
}
