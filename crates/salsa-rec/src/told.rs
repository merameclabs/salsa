//! An agent's call and its reply as a person reads them in the transcript cast: the command it ran,
//! the file it read, what went wrong, out of the JSON (MCP's JSON-RPC, or REST's) they travel in.
//!
//! The records keep every byte, and `export_jsonl` gives them; this only says less. What it can't
//! read (a body that isn't the operation's) is `None`, and the cast shows it as it was sent. The
//! agent's text is made of printable characters first (`visible`): a command can't move the cursor,
//! or hide what it says, in the terminal that plays the cast.

use serde_json::{Map, Value};

/// A job's result, in short: its id, and its output as the agent was shown it.
pub(crate) struct Job {
    pub id: String,
    pub status: String,
    head: String,
    tail: String,
    omitted: u64,
}

/// What a call asks: its first line, and what follows it (a file's content, a job's input).
pub(crate) struct Asked {
    pub line: String,
    pub more: String,
}

/// What a reply says.
pub(crate) enum Said {
    /// It failed: its code and why.
    Failed(String),
    /// A job's result.
    Job(Job),
    /// Anything else, or nothing.
    Text(String),
}

/// `text` with each control character but a line's end and a tab, and each that reorders the text
/// around it, written out (`^[`, `<U+202E>`).
fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.replace("\r\n", "\n").chars() {
        match c {
            '\n' | '\t' => out.push(c),
            '\0'..='\x1f' => out.extend(['^', char::from(c as u8 + 0x40)]),
            '\x7f'..='\u{9f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}' => out.push_str(&format!("<U+{:04X}>", c as u32)),
            _ => out.push(c),
        }
    }
    out
}

fn text<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    map.get(key).and_then(Value::as_str)
}

/// `KEY=VALUE` for each member that says something, but those the reader has no use for.
fn members(map: &Map<String, Value>, but: &[&str]) -> String {
    map.iter()
        .filter(|(k, v)| {
            !but.contains(&k.as_str())
                && !matches!(
                    k.as_str(),
                    "handle" | "run_id" | "step" | "_meta" | "replayed"
                )
                && !v.is_null()
        })
        .map(|(k, v)| match v {
            Value::String(s) => format!("{k}={}", visible(s)),
            _ => format!("{k}={}", visible(&v.to_string())),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn spaced(line: &str, rest: &str) -> String {
    if rest.is_empty() {
        line.to_owned()
    } else {
        format!("{line} {rest}")
    }
}

/// The arguments of a call of `tool`: MCP's `tools/call`, or REST's body (none: no arguments).
fn arguments(api: &str, body: &[u8]) -> Option<Map<String, Value>> {
    if body.is_empty() {
        return (api == "rest").then(Map::new);
    }
    let Ok(Value::Object(mut map)) = serde_json::from_slice(body) else {
        return None;
    };
    if api == "rest" {
        return Some(map);
    }
    match map.get_mut("params")?.get_mut("arguments").map(Value::take) {
        Some(Value::Object(arguments)) => Some(arguments),
        None | Some(Value::Null) => Some(Map::new()),
        Some(_) => None,
    }
}

/// A call of `tool` with the request `body`.
pub(crate) fn asked(api: &str, tool: &str, body: &[u8]) -> Option<Asked> {
    let a = arguments(api, body)?;
    let path = || text(&a, "path").map(visible);
    let (line, more) = match tool {
        "shell_run" => {
            let cmd = visible(text(&a, "cmd")?);
            let mut line = format!("$ {}", cmd.trim_end_matches('\n'));
            if a.get("sudo") == Some(&Value::Bool(true)) {
                line.push_str("  (with sudo)");
            }
            if let Some(dir) = text(&a, "workdir") {
                line.push_str(&format!("  (in {})", visible(dir)));
            }
            (line, String::new())
        }
        "shell_write" => {
            let mut line = String::from("types into the job");
            if let Some(signal) = text(&a, "signal") {
                line = format!("sends the job {}", visible(signal));
            } else if a.get("eof") == Some(&Value::Bool(true)) && text(&a, "chars").is_none() {
                line = "ends the job's input".into();
            } else if text(&a, "chars").is_none() {
                line = "reads the job's output".into();
            }
            (line, text(&a, "chars").map(visible).unwrap_or_default())
        }
        "fs_read" => (format!("reads {}", path()?), String::new()),
        "fs_write" => match a.get("edit") {
            Some(Value::Object(edit)) => (
                format!("edits {}", path()?),
                format!(
                    "- {}\n+ {}",
                    visible(text(edit, "old_string")?).replace('\n', "\n- "),
                    visible(text(edit, "new_string")?).replace('\n', "\n+ ")
                ),
            ),
            _ => (
                format!("writes {}", path()?),
                text(&a, "content").map(visible).unwrap_or_default(),
            ),
        },
        "session_open" => ("opens the session".into(), String::new()),
        "session_close" => ("closes the session".into(), String::new()),
        _ => (spaced(tool, &members(&a, &[])), String::new()),
    };
    Some(Asked { line, more })
}

/// The result in a reply of `status` with `body`: MCP's `result` (its error, if it is one), or
/// REST's body. MCP's may be the last of an SSE stream's messages.
fn result(api: &str, status: u64, body: &[u8]) -> Option<Result<Map<String, Value>, String>> {
    if body.is_empty() {
        return (status < 400).then(|| Ok(Map::new()));
    }
    let mut map = match serde_json::from_slice(body) {
        Ok(Value::Object(map)) => map,
        _ => std::str::from_utf8(body)
            .ok()?
            .lines()
            .filter_map(|l| serde_json::from_str(l.strip_prefix("data:")?).ok())
            .rfind(|m: &Map<String, Value>| m.contains_key("result") || m.contains_key("error"))?,
    };
    let failed = |e: &Map<String, Value>| {
        let code = match e.get("code") {
            Some(Value::String(code)) => format!("{code}: "),
            _ => String::new(),
        };
        let why = text(e, "message").or(text(e, "detail"))?;
        Some(Err(visible(&format!("{code}{why}"))))
    };
    if let Some(Value::Object(e)) = map.get("error") {
        return failed(e);
    }
    if api == "rest" {
        return if status < 400 {
            Some(Ok(map))
        } else {
            failed(&map)
        };
    }
    let Some(Value::Object(mut result)) = map.get_mut("result").map(Value::take) else {
        return None;
    };
    if text(&result, "resultType") == Some("input_required") {
        return Some(Err("it waits for a person's confirmation".into()));
    }
    let Some(Value::Object(said)) = result.get_mut("structuredContent").map(Value::take) else {
        return None;
    };
    if result.get("isError") == Some(&Value::Bool(true)) {
        failed(&said)
    } else {
        Some(Ok(said))
    }
}

/// The reply to a call of `tool`.
pub(crate) fn said(api: &str, tool: &str, status: u64, body: &[u8]) -> Option<Said> {
    let r = match result(api, status, body)? {
        Err(why) => return Some(Said::Failed(why)),
        Ok(r) => r,
    };
    if let (Some(id), Some(status), Some(head)) =
        (text(&r, "job"), text(&r, "status"), text(&r, "head"))
    {
        let omitted = |key| r.get("omitted").and_then(|o| o[key].as_u64()).unwrap_or(0);
        return Some(Said::Job(Job {
            id: id.into(),
            status: status.into(),
            head: head.into(),
            tail: text(&r, "tail").unwrap_or_default().into(),
            omitted: omitted("to").saturating_sub(omitted("from")),
        }));
    }
    Some(Said::Text(match tool {
        "fs_read" if text(&r, "encoding") == Some("utf-8") => visible(text(&r, "content")?),
        "fs_write" => format!("{} bytes written", r.get("size")?.as_u64()?),
        "session_open" | "session_close" => String::new(),
        _ => members(&r, &[]),
    }))
}

impl Job {
    /// Its output as the agent was shown it, for a recording that has none of the job's own.
    pub fn output(&self) -> String {
        let mut out = visible(&self.head);
        if self.omitted > 0 {
            out.push_str(&format!("\n… ({} more bytes)\n", self.omitted));
        }
        out.push_str(&visible(&self.tail));
        out
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn mcp(arguments: &Value) -> Vec<u8> {
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "t", "arguments": arguments, "_meta": {"x": 1}}})
        .to_string()
        .into_bytes()
    }

    #[test]
    fn a_call_reads_as_what_it_does_by_either_api() {
        for (tool, args, line, more) in [
            (
                "shell_run",
                json!({"handle": "h", "cmd": "uptime\n", "yield_ms": 5}),
                "$ uptime",
                "",
            ),
            (
                "shell_run",
                json!({"cmd": "id", "sudo": true, "workdir": "/srv"}),
                "$ id  (with sudo)  (in /srv)",
                "",
            ),
            (
                "shell_write",
                json!({"job": "j", "chars": "y\n"}),
                "types into the job",
                "y\n",
            ),
            (
                "shell_write",
                json!({"job": "j", "signal": "INT"}),
                "sends the job INT",
                "",
            ),
            (
                "shell_write",
                json!({"job": "j", "eof": true}),
                "ends the job's input",
                "",
            ),
            (
                "shell_write",
                json!({"job": "j", "offset": 9}),
                "reads the job's output",
                "",
            ),
            (
                "fs_read",
                json!({"path": "/etc/motd"}),
                "reads /etc/motd",
                "",
            ),
            (
                "fs_write",
                json!({"path": "/a", "content": "one\ntwo", "if_match": "*"}),
                "writes /a",
                "one\ntwo",
            ),
            (
                "fs_write",
                json!({"path": "/a", "edit": {"old_string": "a\nb", "new_string": "c"}}),
                "edits /a",
                "- a\n- b\n+ c",
            ),
            (
                "session_close",
                json!({"handle": "h"}),
                "closes the session",
                "",
            ),
            (
                "wait_event",
                json!({"handle": "h", "timeout_ms": 0, "job": null}),
                "wait_event timeout_ms=0",
                "",
            ),
        ] {
            for (api, body) in [("mcp", mcp(&args)), ("rest", args.to_string().into_bytes())] {
                let a = asked(api, tool, &body).unwrap();
                assert_eq!(
                    (a.line.as_str(), a.more.as_str()),
                    (line, more),
                    "{api} {tool}"
                );
            }
        }
        assert_eq!(
            asked("rest", "session_close", b"").unwrap().line,
            "closes the session"
        );
        // What isn't the operation's is shown as it was sent.
        assert!(asked("mcp", "shell_run", b"not json").is_none());
        assert!(asked("mcp", "shell_run", &mcp(&json!({"command": "x"}))).is_none());
        assert!(asked("mcp", "shell_run", &mcp(&json!([1]))).is_none());
    }

    #[test]
    fn a_command_cant_hide_what_it_says() {
        let body = mcp(&json!({"cmd": "rm -rf /srv\u{1b}[2K\recho hi \u{202e}x\u{9b}1m"}));
        assert_eq!(
            asked("mcp", "shell_run", &body).unwrap().line,
            "$ rm -rf /srv^[[2K^Mecho hi <U+202E>x<U+009B>1m"
        );
    }

    #[test]
    fn a_reply_reads_as_what_came_of_it() {
        let of = |api: &str, tool: &str, status, body: &Value| match said(
            api,
            tool,
            status,
            body.to_string().as_bytes(),
        ) {
            Some(Said::Failed(why)) => format!("FAILED {why}"),
            Some(Said::Job(j)) => format!("JOB {} {} {}", j.id, j.status, j.output()),
            Some(Said::Text(t)) => format!("TEXT {t}"),
            None => "AS SENT".into(),
        };
        let done = |sc: Value| json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [], "structuredContent": sc, "isError": false}});
        let job = json!({"job": "j-1", "status": "exited", "exit_code": 0, "head": "a\n", "tail": "z\n", "omitted": {"from": 2, "to": 12}});
        assert_eq!(
            of("mcp", "shell_run", 200, &done(job.clone())),
            "JOB j-1 exited a\n\n… (10 more bytes)\nz\n"
        );
        assert_eq!(
            of("rest", "shell_run", 201, &job),
            "JOB j-1 exited a\n\n… (10 more bytes)\nz\n"
        );
        let read = json!({"path": "/a", "encoding": "utf-8", "content": "hi\u{7}"});
        assert_eq!(of("mcp", "fs_read", 200, &done(read)), "TEXT hi^G");
        assert_eq!(
            of("rest", "fs_write", 201, &json!({"path": "/a", "size": 7})),
            "TEXT 7 bytes written"
        );
        assert_eq!(
            of("rest", "session_open", 201, &json!({"handle": "h"})),
            "TEXT "
        );
        assert_eq!(
            of(
                "mcp",
                "wait_event",
                200,
                &done(json!({"event": "none", "handle": "h"}))
            ),
            "TEXT event=none"
        );
        let tool_error = json!({"result": {"isError": true, "structuredContent": {"code": "approval_required", "message": "ask"}}});
        assert_eq!(
            of("mcp", "shell_run", 200, &tool_error),
            "FAILED approval_required: ask"
        );
        assert_eq!(
            of(
                "mcp",
                "shell_run",
                200,
                &json!({"error": {"code": -32602, "message": "no"}})
            ),
            "FAILED no"
        );
        assert_eq!(
            of(
                "rest",
                "shell_run",
                409,
                &json!({"code": "conflict", "detail": "held", "status": 409})
            ),
            "FAILED conflict: held"
        );
        assert_eq!(
            of(
                "mcp",
                "shell_run",
                200,
                &json!({"result": {"resultType": "input_required"}})
            ),
            "FAILED it waits for a person's confirmation"
        );
        assert_eq!(of("mcp", "shell_run", 200, &json!({"x": 1})), "AS SENT");
        // An SSE stream's last message is the reply.
        let sse = format!(
            "data: {{\"method\":\"notifications/progress\"}}\n\ndata: {}\n\n",
            done(json!({"size": 3}))
        );
        assert!(
            matches!(said("mcp", "fs_write", 200, sse.as_bytes()), Some(Said::Text(t)) if t == "3 bytes written")
        );
        assert!(
            matches!(said("rest", "session_close", 204, b""), Some(Said::Text(t)) if t.is_empty())
        );
    }
}
