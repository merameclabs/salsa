//! Agent recordings' record kinds: their payloads, the rules a reader holds
//! them to, and the transcript cast.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use serde_json::{Map, Value};

use crate::export::{Utf8Stream, marker_text};
use crate::{CAST_BODY_MAX, JOB_ID_LEN, MAX_AGENT_DATA, kind, told};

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

/// `text` as the cast shows it: its first [`CAST_BODY_MAX`] bytes (back to a character's start),
/// how many more there are, CRLF line ends, then `\r\n` unless it is empty.
fn shown(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut cut = text.len().min(CAST_BODY_MAX);
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut out = crlf(&text[..cut], &mut false);
    if cut < text.len() {
        out.push_str(&format!("… ({} more bytes)", text.len() - cut));
    }
    if !out.ends_with('\n') {
        out.push_str("\r\n");
    }
    out
}

/// A body as it was sent, which isn't the operation's: as [`shown`], by its bytes.
fn as_sent(body: &[u8]) -> String {
    let mut cut = body.len().min(CAST_BODY_MAX);
    while cut < body.len() && cut > 0 && body[cut] & 0xc0 == 0x80 {
        cut -= 1;
    }
    let mut text = String::from_utf8_lossy(&body[..cut]).into_owned();
    if cut < body.len() {
        text.push_str(&format!("… ({} more bytes)", body.len() - cut));
    }
    match text.is_empty() {
        true => text,
        false => crlf(&text, &mut false) + "\r\n",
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
    api: String,
    tool: String,
    request: Vec<u8>,
    reply: Vec<u8>,
    status: u64,
    complete: bool,
}

impl Call {
    /// The job its reply names: the one it started, or wrote to.
    fn job(&self) -> Option<told::Job> {
        match told::said(&self.api, &self.tool, self.status, &self.reply)? {
            told::Said::Job(job) => Some(job),
            _ => None,
        }
    }
}

enum Item {
    Call(u64),
    Reply(u64),
    Output(String, Vec<u8>),
    JobEnded(String, String),
    Marker(String),
}

const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const RED: &str = "\x1b[1;31m";
const PLAIN: &str = "\x1b[0m";

/// The most characters of a job's command that name it beside another's output.
const JOB_NAME_MAX: usize = 60;

/// An agent recording's cast lines, from its records in stored order: `(t_us, code,
/// text)`, sorted by time with ties kept in order. Each call reads as what it did and what came of
/// it ([`told`]).
pub(crate) fn cast_lines(records: &[(u64, u8, Vec<u8>)]) -> Vec<(u64, u8, String)> {
    let mut calls: HashMap<u64, Call> = HashMap::new();
    let mut items: Vec<(u64, Item)> = Vec::new();
    // The jobs whose own output is recorded.
    let mut heard: HashSet<String> = HashSet::new();
    for (t, k, payload) in records {
        match *k {
            kind::CALL | kind::REPLY => {
                let v: Value = serde_json::from_slice(payload).unwrap_or_default();
                let n = v["call"].as_u64().unwrap_or(0);
                let call = calls.entry(n).or_default();
                if *k == kind::CALL {
                    call.api = v["api"].as_str().unwrap_or_default().to_owned();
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
                    call.request.extend_from_slice(data);
                } else {
                    call.reply.extend_from_slice(data);
                }
            }
            kind::JOB_OUTPUT => {
                let (job, _, data) = split_job_output(payload);
                heard.insert(job.to_owned());
                items.push((*t, Item::Output(job.to_owned(), data.to_vec())));
            }
            kind::EVENT => {
                let v: Value = serde_json::from_slice(payload).unwrap_or_default();
                if v["event"] == "job_ended" {
                    let mut text = v["status"].as_str().unwrap_or_default().to_owned();
                    if let Some(code) = v["exit_code"].as_i64() {
                        text.push_str(&format!(" {code}"));
                    }
                    let job = v["job"].as_str().unwrap_or_default().to_owned();
                    items.push((*t, Item::JobEnded(job, text)));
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

    // Each job by the command that started it, and the job each call is about.
    let mut names: HashMap<String, String> = HashMap::new();
    let mut about: HashMap<u64, String> = HashMap::new();
    for (n, c) in &calls {
        let Some(job) = c.job() else { continue };
        about.insert(*n, job.id.clone());
        if c.tool == "shell_run"
            && let Some(asked) = told::asked(&c.api, &c.tool, &c.request)
        {
            let line = asked.line.lines().next().unwrap_or_default().to_owned();
            let mut name: String = line.chars().take(JOB_NAME_MAX).collect();
            if name.len() < asked.line.len() {
                name.push('…');
            }
            names.insert(job.id, name);
        }
    }
    let name_of = |job: &str| names.get(job).cloned().unwrap_or_else(|| job.to_owned());

    let mut lines: Vec<(u64, u8, String)> = Vec::with_capacity(items.len());
    // Each job's decoding state: UTF-8 across its records, whether its text ended with `\r`, and
    // its last line.
    let mut jobs: HashMap<String, (Utf8Stream, bool, usize)> = HashMap::new();
    // The job whose output is what follows, as the last line says it.
    let mut current: Option<String> = None;
    for (t, item) in items {
        let (code, text) = match item {
            Item::Call(n) => {
                current = about.get(&n).cloned();
                let c = &calls[&n];
                let text = match told::asked(&c.api, &c.tool, &c.request) {
                    Some(a) => {
                        let line = crlf(&a.line, &mut false);
                        format!(
                            "\r\n{BOLD}{line}{PLAIN}{DIM}  #{n}{PLAIN}\r\n{}",
                            shown(&a.more)
                        )
                    }
                    None => {
                        let body = as_sent(&c.request);
                        format!("\r\n{BOLD}{}{PLAIN}{DIM}  #{n}{PLAIN}\r\n{body}", c.tool)
                    }
                };
                (b'o', text)
            }
            Item::Reply(n) => {
                let c = &calls[&n];
                let text = match told::said(&c.api, &c.tool, c.status, &c.reply) {
                    Some(told::Said::Failed(why)) => {
                        let why = shown(&why);
                        format!("{RED}#{n} failed:{PLAIN} {why}")
                    }
                    Some(told::Said::Text(text)) => shown(&text),
                    // Its output is beside it already, unless none was recorded.
                    Some(told::Said::Job(job)) => {
                        let mut text = String::new();
                        if !heard.contains(&job.id) {
                            text = shown(&job.output());
                        }
                        if job.status != "exited" {
                            text.push_str(&format!("{DIM}[{}]{PLAIN}\r\n", job.status));
                        }
                        text
                    }
                    None => {
                        let body = as_sent(&c.reply);
                        format!("{DIM}#{n} answered {}{PLAIN}\r\n{body}", c.status)
                    }
                };
                if !text.is_empty() {
                    lines.push((t, b'o', own_line(&lines, text)));
                }
                if !c.complete {
                    let m = format!(
                        "call #{n}: the client went away after {} bytes",
                        c.reply.len()
                    );
                    lines.push((t, b'm', m));
                }
                continue;
            }
            Item::Output(job, data) => {
                let (stream, cr, last) = jobs.entry(job.clone()).or_default();
                let mut text = String::new();
                if current.as_deref() != Some(&job) {
                    text = own_line(&lines, format!("{DIM}[{}]{PLAIN}\r\n", name_of(&job)));
                }
                text.push_str(&crlf(&stream.push(&data), cr));
                *last = lines.len();
                current = Some(job);
                (b'o', text)
            }
            Item::JobEnded(job, how) => {
                let of = match current.as_deref() == Some(&job) {
                    true => String::new(),
                    false => format!("{} ", name_of(&job)),
                };
                let text = format!("{DIM}[{of}{how}]{PLAIN}\r\n");
                (b'o', own_line(&lines, text))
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

/// `text`, which starts a line: after the end of one an output left open.
fn own_line(lines: &[(u64, u8, String)], text: String) -> String {
    let last = lines.iter().rev().find(|(_, code, _)| *code == b'o');
    match last {
        Some((_, _, before)) if !before.ends_with('\n') => format!("\r\n{text}"),
        _ => text,
    }
}
