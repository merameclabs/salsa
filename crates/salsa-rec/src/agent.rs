//! Agent recordings' record kinds: their payloads, the rules a reader holds
//! them to, and the transcript cast.

use std::collections::HashMap;

use serde::Serialize;
use serde_json::{Map, Value};

use crate::export::{Utf8Stream, marker_text};
use crate::{CAST_BODY_MAX, JOB_ID_LEN, MAX_AGENT_DATA, kind};

/// A `call` record's JSON: one call's head, its keys in this order.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CallHead {
    /// The call's number in its recording, from 1.
    pub call: u64,
    /// `rest` or `mcp`.
    pub api: &'static str,
    pub method: String,
    /// The request's path and query, as received.
    pub path: String,
    /// The operation: MCP's tool name, or REST's operation by the same name.
    pub tool: &'static str,
    /// MCP's JSON-RPC `id` as received (a string or an integer); null for REST.
    pub rpc_id: Value,
    pub run_id: Option<String>,
    pub traceparent: Option<String>,
    /// The request body's length, or none when it was refused for its size and not kept.
    pub bytes: Option<u64>,
}

/// A `reply` record's JSON: the end of one call's reply, its keys in this order.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ReplyEnd {
    pub call: u64,
    pub status: u16,
    pub content_type: Option<String>,
    /// The body bytes Salsa sent.
    pub bytes: u64,
    /// False when the client went away before the body ended.
    pub complete: bool,
}

impl CallHead {
    pub fn to_payload(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a call head serializes")
    }
}

impl ReplyEnd {
    pub fn to_payload(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a reply end serializes")
    }
}

/// A `request` or `reply_data` payload: the call's number, then up to [`MAX_AGENT_DATA`] bytes of
/// its body.
pub fn data_payload(call: u64, data: &[u8]) -> Vec<u8> {
    debug_assert!(!data.is_empty() && data.len() <= MAX_AGENT_DATA);
    let mut out = Vec::with_capacity(8 + data.len());
    out.extend_from_slice(&call.to_be_bytes());
    out.extend_from_slice(data);
    out
}

/// A `job_output` payload: the job's id, the offset, then up to [`MAX_AGENT_DATA`] bytes of its
/// output from that offset.
pub fn job_output_payload(job: &str, offset: u64, data: &[u8]) -> Vec<u8> {
    debug_assert!(valid_job_id(job.as_bytes()));
    debug_assert!(!data.is_empty() && data.len() <= MAX_AGENT_DATA);
    let mut out = Vec::with_capacity(JOB_ID_LEN + 8 + data.len());
    out.extend_from_slice(job.as_bytes());
    out.extend_from_slice(&offset.to_be_bytes());
    out.extend_from_slice(data);
    out
}

/// Whether `id` is a job's id: `^j-[0-9a-f]{24}$`.
pub fn valid_job_id(id: &[u8]) -> bool {
    id.len() == JOB_ID_LEN
        && id.starts_with(b"j-")
        && id[2..]
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
}

/// The payload rules for the agent kinds.
pub(crate) fn check_payload(k: u8, payload: &[u8]) -> Result<(), String> {
    match k {
        kind::CALL => {
            let map = object("call", payload)?;
            keys(
                "call",
                &map,
                &[
                    "call",
                    "api",
                    "method",
                    "path",
                    "tool",
                    "rpc_id",
                    "run_id",
                    "traceparent",
                    "bytes",
                ],
            )?;
            number("call", &map)?;
            for key in ["api", "method", "path", "tool"] {
                if !map[key].is_string() {
                    return Err(format!("a call record's {key} isn't a string"));
                }
            }
            let rpc_id = &map["rpc_id"];
            if !(rpc_id.is_null() || rpc_id.is_string() || rpc_id.is_i64() || rpc_id.is_u64()) {
                return Err("a call record's rpc_id isn't a string, an integer or null".into());
            }
            for key in ["run_id", "traceparent"] {
                if !(map[key].is_null() || map[key].is_string()) {
                    return Err(format!("a call record's {key} isn't a string or null"));
                }
            }
            if !(map["bytes"].is_null() || map["bytes"].is_u64()) {
                return Err("a call record's bytes isn't an unsigned integer or null".into());
            }
            Ok(())
        }
        kind::REPLY => {
            let map = object("reply", payload)?;
            keys(
                "reply",
                &map,
                &["call", "status", "content_type", "bytes", "complete"],
            )?;
            number("reply", &map)?;
            if !map["status"]
                .as_u64()
                .is_some_and(|s| (100..=599).contains(&s))
            {
                return Err("a reply record's status isn't an HTTP status (100–599)".into());
            }
            if !(map["content_type"].is_null() || map["content_type"].is_string()) {
                return Err("a reply record's content_type isn't a string or null".into());
            }
            if !map["bytes"].is_u64() {
                return Err("a reply record's bytes isn't an unsigned integer".into());
            }
            if !map["complete"].is_boolean() {
                return Err("a reply record's complete isn't a boolean".into());
            }
            Ok(())
        }
        kind::REQUEST | kind::REPLY_DATA => {
            let name = if k == kind::REQUEST {
                "request"
            } else {
                "reply_data"
            };
            let n = payload.len();
            if !(9..=8 + MAX_AGENT_DATA).contains(&n) {
                return Err(format!(
                    "a {name} record of {n} bytes, outside 9–{}",
                    8 + MAX_AGENT_DATA
                ));
            }
            Ok(())
        }
        kind::JOB_OUTPUT => {
            let n = payload.len();
            let min = JOB_ID_LEN + 8 + 1;
            if !(min..=JOB_ID_LEN + 8 + MAX_AGENT_DATA).contains(&n) {
                return Err(format!(
                    "a job_output record of {n} bytes, outside {min}–{}",
                    JOB_ID_LEN + 8 + MAX_AGENT_DATA
                ));
            }
            if !valid_job_id(&payload[..JOB_ID_LEN]) {
                return Err("a job_output record's job isn't a job id".into());
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn object(what: &str, payload: &[u8]) -> Result<Map<String, Value>, String> {
    match serde_json::from_slice::<Value>(payload) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(format!("a {what} record's payload isn't a JSON object")),
    }
}

fn keys(what: &str, map: &Map<String, Value>, want: &[&str]) -> Result<(), String> {
    if map.len() != want.len() || want.iter().any(|k| !map.contains_key(*k)) {
        return Err(format!(
            "a {what} record's payload must have exactly {want:?}"
        ));
    }
    Ok(())
}

fn number(what: &str, map: &Map<String, Value>) -> Result<(), String> {
    match map["call"].as_u64() {
        Some(0) => Err(format!("a {what} record's call is 0")),
        Some(_) => Ok(()),
        None => Err(format!("a {what} record's call isn't an unsigned integer")),
    }
}

/// The call number at the start of a `request` or `reply_data` payload, and its data.
pub(crate) fn split_data(payload: &[u8]) -> (u64, &[u8]) {
    let (head, data) = payload.split_at(8);
    (u64::from_be_bytes(head.try_into().expect("8 bytes")), data)
}

/// A `job_output` payload's job, offset and data.
pub(crate) fn split_job_output(payload: &[u8]) -> (&str, u64, &[u8]) {
    let job = std::str::from_utf8(&payload[..JOB_ID_LEN]).expect("verify checked the job id");
    let offset = u64::from_be_bytes(
        payload[JOB_ID_LEN..JOB_ID_LEN + 8]
            .try_into()
            .expect("8 bytes"),
    );
    (job, offset, &payload[JOB_ID_LEN + 8..])
}

/// What a cast shows of one body: its first [`CAST_BODY_MAX`] bytes and how many there were.
#[derive(Default)]
struct Body {
    shown: Vec<u8>,
    total: u64,
}

impl Body {
    fn push(&mut self, data: &[u8]) {
        // A few bytes past the cut, to find a character boundary there.
        let room = (CAST_BODY_MAX + 4).saturating_sub(self.shown.len());
        self.shown.extend_from_slice(&data[..data.len().min(room)]);
        self.total += data.len() as u64;
    }

    /// The body as text, cut at [`CAST_BODY_MAX`] bytes, with CRLF line ends; then `\r\n` unless
    /// it is empty.
    fn text(&self) -> String {
        if self.total == 0 {
            return String::new();
        }
        let mut cut = self.shown.len().min(CAST_BODY_MAX);
        if (cut as u64) < self.total {
            // Back to the start of a character the cut would split.
            while cut > 0 && self.shown.get(cut).is_some_and(|b| b & 0xc0 == 0x80) {
                cut -= 1;
            }
        }
        let mut text = String::from_utf8_lossy(&self.shown[..cut]).into_owned();
        if (cut as u64) < self.total {
            text.push_str(&format!("… ({} more bytes)", self.total - cut as u64));
        }
        let mut out = crlf(&text, &mut false);
        out.push_str("\r\n");
        out
    }
}

/// `text` with every `\n` not preceded by `\r` made `\r\n`; `cr` says whether the text before it
/// ended with `\r`, and is left saying whether this text did.
fn crlf(text: &str, cr: &mut bool) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    for c in text.chars() {
        if c == '\n' && !*cr {
            out.push('\r');
        }
        out.push(c);
        *cr = c == '\r';
    }
    out
}

#[derive(Default)]
struct Call {
    tool: String,
    request: Body,
    reply: Body,
    status: u64,
    complete: bool,
}

enum Item {
    Call(u64),
    Reply(u64),
    Output(String, Vec<u8>),
    JobEnded(String),
    Marker(String),
}

/// An agent recording's cast lines, from its records in stored order: `(t_us, code,
/// text)`, sorted by time with ties kept in order.
pub(crate) fn cast_lines(records: &[(u64, u8, Vec<u8>)]) -> Vec<(u64, u8, String)> {
    let mut calls: HashMap<u64, Call> = HashMap::new();
    let mut items: Vec<(u64, Item)> = Vec::new();
    for (t, k, payload) in records {
        match *k {
            kind::CALL | kind::REPLY => {
                let v: Value = serde_json::from_slice(payload).unwrap_or_default();
                let n = v["call"].as_u64().unwrap_or(0);
                let call = calls.entry(n).or_default();
                if *k == kind::CALL {
                    call.tool = v["tool"].as_str().unwrap_or_default().to_owned();
                    items.push((*t, Item::Call(n)));
                } else {
                    call.status = v["status"].as_u64().unwrap_or(0);
                    call.complete = v["complete"].as_bool().unwrap_or(true);
                    items.push((*t, Item::Reply(n)));
                }
            }
            kind::REQUEST | kind::REPLY_DATA => {
                let (n, data) = split_data(payload);
                let call = calls.entry(n).or_default();
                if *k == kind::REQUEST {
                    call.request.push(data);
                } else {
                    call.reply.push(data);
                }
            }
            kind::JOB_OUTPUT => {
                let (job, _, data) = split_job_output(payload);
                items.push((*t, Item::Output(job.to_owned(), data.to_vec())));
            }
            kind::EVENT => {
                let v: Value = serde_json::from_slice(payload).unwrap_or_default();
                if v["event"] == "job_ended" {
                    let mut text = format!(
                        "\x1b[2m[{} {}",
                        v["job"].as_str().unwrap_or_default(),
                        v["status"].as_str().unwrap_or_default()
                    );
                    if let Some(code) = v["exit_code"].as_i64() {
                        text.push_str(&format!(" {code}"));
                    }
                    text.push_str("]\x1b[0m\r\n");
                    items.push((*t, Item::JobEnded(text)));
                } else if let Some(m) = marker_text(*k, payload) {
                    items.push((*t, Item::Marker(m)));
                }
            }
            kind::LOST => {
                if let Some(m) = marker_text(*k, payload) {
                    items.push((*t, Item::Marker(m)));
                }
            }
            _ => {}
        }
    }
    items.sort_by_key(|i| i.0);

    let mut lines: Vec<(u64, u8, String)> = Vec::with_capacity(items.len());
    // Each job's decoding state: UTF-8 across its records, whether its text ended with `\r`, and
    // its last line.
    let mut jobs: HashMap<String, (Utf8Stream, bool, usize)> = HashMap::new();
    let mut prev_job: Option<String> = None;
    for (t, item) in items {
        let (code, text) = match item {
            Item::Call(n) => {
                prev_job = None;
                let c = &calls[&n];
                let text = format!(
                    "\r\n\x1b[1m→ #{n} {}\x1b[0m\r\n{}",
                    c.tool,
                    c.request.text()
                );
                (b'o', text)
            }
            Item::Reply(n) => {
                prev_job = None;
                let c = &calls[&n];
                let text = format!("\x1b[1m← #{n} {}\x1b[0m\r\n{}", c.status, c.reply.text());
                lines.push((t, b'o', text));
                if !c.complete {
                    let m = format!(
                        "call #{n}: the client went away after {} bytes",
                        c.reply.total
                    );
                    lines.push((t, b'm', m));
                }
                continue;
            }
            Item::Output(job, data) => {
                let (stream, cr, last) = jobs.entry(job.clone()).or_default();
                let mut text = String::new();
                if prev_job.as_deref() != Some(&job) {
                    text.push_str(&format!("\x1b[2m[{job}]\x1b[0m\r\n"));
                }
                text.push_str(&crlf(&stream.push(&data), cr));
                *last = lines.len();
                prev_job = Some(job);
                (b'o', text)
            }
            Item::JobEnded(text) => {
                prev_job = None;
                (b'o', text)
            }
            Item::Marker(m) => (b'm', m),
        };
        lines.push((t, code, text));
    }
    // A sequence cut off by the end of a job's output is one U+FFFD.
    for (stream, _, last) in jobs.values_mut() {
        if stream.finish() {
            lines[*last].2.push(char::REPLACEMENT_CHARACTER);
        }
    }
    lines
}
