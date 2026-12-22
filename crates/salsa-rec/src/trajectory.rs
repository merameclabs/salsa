//! The trajectory export: an agent session's calls, laid out one per line,
//! with the evidence each act was based on, the approvals and their screens.
//!
//! - **Verified** as the other exports: an invalid recording exports nothing.
//! - **Lines,** JSON Lines: `{"trajectory": …}` from the header; in record order a `{"call": …}`
//!   line per agent call (at its `call` record), an `{"approval": …}` line per `approval`
//!   event, and a `{"mark": …}` line per mark the agent drew on the desktop (at its `mark` event,
//!   with when and why it ended: [`crate::marks`]); then `{"end": …}` with the counts.
//! - **Images:** every image a reply carried (MCP's image content items, REST's `data` members)
//!   and every `image` record set whose pieces make its SHA-256, each once, for `--images DIR`.
//!   An `image` set cut short is counted as partial and not kept. An image is a PNG, or a JPEG
//!   (an observation whose PNG was over `max_bytes`): its file is named by its type
//!   ([`image_file`]).
//! - **Untrusted input:** a reply's bytes are the agent session's; one that isn't JSON or an SSE
//!   stream holding a JSON-RPC response gives an outcome (`incomplete`), never a panic.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write as _;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};

use crate::{
    DataKey, Header, ReadError, Record, Verified, agent, anchor::hex, kind, sha256, verify,
};

/// A trajectory: its lines, and the images it names, by SHA-256.
#[derive(Default)]
pub struct Trajectory {
    /// The JSON Lines.
    pub lines: Vec<u8>,
    /// Each image once: its SHA-256 and its bytes, in the order first seen.
    pub images: Vec<([u8; 32], Vec<u8>)>,
}

impl std::fmt::Debug for Trajectory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Trajectory")
            .field("lines", &self.lines.len())
            .field("images", &self.images.len())
            .finish()
    }
}

/// One agent call as the recording holds it.
#[derive(Default)]
struct CallRecs {
    t_us: u64,
    head: Map<String, Value>,
    request: Vec<u8>,
    reply: Vec<u8>,
    /// The `reply` record: its status, content type and whether it was complete.
    end: Option<(Option<u64>, Option<String>, bool)>,
    evidence: Option<Map<String, Value>>,
}

/// An `image` record set: its pieces by offset.
type Pieces = BTreeMap<u64, Vec<u8>>;

enum Entry {
    Call(u64),
    Approval(u64, Map<String, Value>),
    /// A mark's line, in `marks`.
    Mark(usize),
}

/// The recording as a trajectory, verified first.
pub fn export_trajectory(
    data: &[u8],
    id: &str,
    key: impl FnOnce(&Header) -> Result<DataKey, ReadError>,
) -> Result<(Trajectory, Verified), ReadError> {
    let mut builder = TrajectoryBuilder::default();
    let v = verify(data, id, key, |r| builder.push(&r))?;
    Ok((builder.finish(&v.header, v.state()), v))
}

/// A trajectory built from a verified recording's records, handed in stored order: what
/// [`export_trajectory`] does over a whole file, for a reader that verified the records itself
/// and hands only those that matter (calls, their data and replies, events and images).
#[derive(Default)]
pub struct TrajectoryBuilder {
    calls: HashMap<u64, CallRecs>,
    entries: Vec<Entry>,
    sets: Vec<([u8; 32], Pieces)>,
    /// Each mark's line, and those shown now (their place in `marks`).
    marks: Vec<Map<String, Value>>,
    marked: crate::marks::Marked<usize>,
}

impl TrajectoryBuilder {
    /// Whether a record of kind `k` is one the trajectory reads.
    pub fn reads(k: u8) -> bool {
        matches!(
            k,
            kind::CALL | kind::REQUEST | kind::REPLY_DATA | kind::REPLY | kind::EVENT | kind::IMAGE
        )
    }

    /// Takes the next record, in stored order.
    pub fn push(&mut self, r: &Record<'_>) {
        let Self {
            calls,
            entries,
            sets,
            marks,
            marked,
        } = self;
        match r.kind {
            kind::CALL => {
                if let Ok(Value::Object(head)) = serde_json::from_slice::<Value>(r.payload)
                    && let Some(n) = head.get("call").and_then(Value::as_u64)
                    && !calls.contains_key(&n)
                {
                    entries.push(Entry::Call(n));
                    calls.insert(
                        n,
                        CallRecs {
                            t_us: r.t_us,
                            head,
                            ..CallRecs::default()
                        },
                    );
                }
            }
            kind::REQUEST | kind::REPLY_DATA => {
                let (n, piece) = agent::split_data(r.payload);
                if let Some(c) = calls.get_mut(&n) {
                    if r.kind == kind::REQUEST {
                        c.request.extend_from_slice(piece);
                    } else {
                        c.reply.extend_from_slice(piece);
                    }
                }
            }
            kind::REPLY => {
                if let Ok(Value::Object(end)) = serde_json::from_slice::<Value>(r.payload)
                    && let Some(c) = end
                        .get("call")
                        .and_then(Value::as_u64)
                        .and_then(|n| calls.get_mut(&n))
                {
                    c.end = Some((
                        end.get("status").and_then(Value::as_u64),
                        end.get("content_type")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        end.get("complete").and_then(Value::as_bool) == Some(true),
                    ));
                }
            }
            kind::EVENT => {
                let begun = |v: &Value| {
                    entries.push(Entry::Mark(marks.len()));
                    marks.push(mark_line(r.t_us, v));
                    marks.len() - 1
                };
                if let Some((why, ended)) = marked.push(r.kind, r.payload, begun) {
                    for i in ended {
                        marks[i].insert("ended_ms".into(), (r.t_us / 1000).into());
                        marks[i].insert("ended".into(), why.clone().into());
                    }
                }
                let Ok(Value::Object(mut event)) = serde_json::from_slice::<Value>(r.payload)
                else {
                    return;
                };
                match event.get("event").and_then(Value::as_str) {
                    Some("evidence") => {
                        if let Some(c) = event
                            .get("call")
                            .and_then(Value::as_u64)
                            .and_then(|n| calls.get_mut(&n))
                        {
                            c.evidence = Some(event);
                        }
                    }
                    Some("approval") => {
                        event.remove("event");
                        entries.push(Entry::Approval(r.t_us, event));
                    }
                    _ => {}
                }
            }
            kind::IMAGE => {
                if let Some((sha, offset, piece)) = crate::split_image(r.payload) {
                    let i = match sets.iter().position(|(s, _)| *s == sha) {
                        Some(i) => i,
                        None => {
                            sets.push((sha, Pieces::default()));
                            sets.len() - 1
                        }
                    };
                    sets[i].1.entry(offset).or_insert_with(|| piece.to_vec());
                }
            }
            _ => {}
        }
    }

    /// The trajectory of the records taken, with the recording's `header` and its `state`
    /// (`complete` or `incomplete`).
    pub fn finish(self, header: &Header, state: &str) -> Trajectory {
        let Self {
            mut calls,
            entries,
            sets,
            mut marks,
            marked: _,
        } = self;
        let mut t = Trajectory::default();
        let mut line = |value: Value| {
            serde_json::to_writer(&mut t.lines, &value).expect("writing to a Vec");
            t.lines.push(b'\n');
        };
        line(json!({"trajectory": {
            "recording": header.recording,
            "kind": header.kind,
            "target": header.target,
            "principal": header.principal,
            "started_at": header.started_at,
        }}));
        // Each image once, in the order first seen.
        let mut images: Vec<([u8; 32], Vec<u8>)> = Vec::new();
        let mut kept: HashSet<[u8; 32]> = HashSet::new();
        let mut keep = |sha: [u8; 32], bytes: Vec<u8>| {
            if kept.insert(sha) {
                images.push((sha, bytes));
            }
        };
        let (mut n_calls, mut n_approvals) = (0u64, 0u64);
        for entry in entries {
            match entry {
                Entry::Call(n) => {
                    let c = calls.remove(&n).unwrap_or_default();
                    let (mut value, found) = call_line(&c);
                    let shas: Vec<Value> = found
                        .into_iter()
                        .map(|bytes| {
                            let sha = sha256(&bytes);
                            keep(sha, bytes);
                            Value::String(hex(&sha))
                        })
                        .collect();
                    value["images"] = Value::Array(shas);
                    line(json!({ "call": value }));
                    n_calls += 1;
                }
                Entry::Approval(t_us, event) => {
                    let mut value = Map::new();
                    value.insert("t_ms".into(), (t_us / 1000).into());
                    value.extend(event);
                    line(json!({ "approval": value }));
                    n_approvals += 1;
                }
                Entry::Mark(i) => {
                    line(json!({ "mark": std::mem::take(&mut marks[i]) }));
                }
            }
        }
        let mut partial = 0u64;
        for (sha, pieces) in sets {
            match whole(&sha, pieces) {
                Some(bytes) => keep(sha, bytes),
                None => partial += 1,
            }
        }
        line(json!({"end": {
            "calls": n_calls,
            "approvals": n_approvals,
            "images": images.len(),
            "partial_images": partial,
            "state": state,
        }}));
        t.images = images;
        t
    }
}

impl Trajectory {
    /// The image whose SHA-256 is `sha`, if the trajectory has it.
    pub fn image(&self, sha: &[u8; 32]) -> Option<&[u8]> {
        self.images
            .iter()
            .find(|(s, _)| s == sha)
            .map(|(_, bytes)| bytes.as_slice())
    }

    /// Its lines' and its images' bytes.
    pub fn bytes(&self) -> usize {
        self.lines.len() + self.images.iter().map(|(_, b)| b.len()).sum::<usize>()
    }
}

/// An image's file name: `SHA256.jpg` (lowercase hex) for a JPEG (its bytes start `FF D8 FF`),
/// else `SHA256.png`.
pub fn image_file(sha: &[u8; 32], bytes: &[u8]) -> String {
    let extension = if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "jpg"
    } else {
        "png"
    };
    format!("{}.{extension}", hex(sha))
}

/// Writes each image as `DIR/SHA256.png`, or `DIR/SHA256.jpg` for a JPEG ([`image_file`]; 0600),
/// DIR made (0700) when missing; a file of that name already there is left alone. A DIR that
/// exists and isn't a directory is an error. How many it wrote.
pub fn write_images(dir: &Path, images: &[([u8; 32], Vec<u8>)]) -> std::io::Result<usize> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let context = |what: &str, path: &Path, e: std::io::Error| {
        std::io::Error::new(e.kind(), format!("{what} {}: {e}", path.display()))
    };
    match std::fs::metadata(dir) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => {
            return Err(std::io::Error::other(format!(
                "{} isn't a directory",
                dir.display()
            )));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| context("making", dir, e))?,
        Err(e) => return Err(context("reading", dir, e)),
    }
    let mut written = 0;
    for (sha, bytes) in images {
        let path = dir.join(image_file(sha, bytes));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(bytes)
                    .map_err(|e| context("writing", &path, e))?;
                written += 1;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(context("writing", &path, e)),
        }
    }
    Ok(written)
}

/// An `image` record set's PNG, when its pieces run from offset 0 without a gap and make its
/// SHA-256.
fn whole(sha: &[u8; 32], pieces: Pieces) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    for (offset, piece) in pieces {
        if offset != bytes.len() as u64 {
            return None;
        }
        bytes.extend_from_slice(&piece);
    }
    (sha256(&bytes) == *sha).then_some(bytes)
}

/// A mark's line, from its `mark` event at `t_us`: `ended_ms` and `ended` null until its end.
fn mark_line(t_us: u64, event: &Value) -> Map<String, Value> {
    let mut line = Map::new();
    line.insert("t_ms".into(), (t_us / 1000).into());
    for k in [
        "call", "by", "id", "type", "rect", "label", "text", "screen",
    ] {
        line.insert(k.into(), event.get(k).cloned().unwrap_or(Value::Null));
    }
    line.insert("ended_ms".into(), Value::Null);
    line.insert("ended".into(), Value::Null);
    line
}

/// A call's line, but its `images`, and the images its reply carried, in order.
fn call_line(c: &CallRecs) -> (Value, Vec<Vec<u8>>) {
    let get = |k: &str| c.head.get(k).cloned().unwrap_or(Value::Null);
    let mcp = c.head.get("api").and_then(Value::as_str) == Some("mcp");
    let request = serde_json::from_slice::<Value>(&c.request).ok();
    let arguments = if mcp {
        request
            .as_ref()
            .filter(|r| r.get("method").and_then(Value::as_str) == Some("tools/call"))
            .and_then(|r| r.get("params")?.get("arguments").cloned())
            .unwrap_or(Value::Null)
    } else {
        request.filter(Value::is_object).unwrap_or(Value::Null)
    };
    let status = c.end.as_ref().and_then(|e| e.0);
    let (outcome, error, result, images) = match &c.end {
        None | Some((_, _, false)) => ("incomplete", Value::Null, Value::Null, Vec::new()),
        Some((status, content_type, true)) => {
            if mcp {
                mcp_reply(&c.reply, content_type.as_deref())
            } else {
                rest_reply(&c.reply, *status)
            }
        }
    };
    let evidence = |k: &str| {
        c.evidence
            .as_ref()
            .and_then(|e| e.get(k).cloned())
            .unwrap_or(Value::Null)
    };
    let value = json!({
        "call": get("call"),
        "t_ms": c.t_us / 1000,
        "api": get("api"),
        "tool": get("tool"),
        "run_id": get("run_id"),
        "traceparent": get("traceparent"),
        "arguments": arguments,
        "status": status,
        "outcome": outcome,
        "error": error,
        "result": result,
        "images": [],
        "step": evidence("step"),
        "based_on": evidence("based_on"),
        "approval": evidence("approval"),
    });
    (value, images)
}

/// The JSON-RPC response an MCP reply holds: a JSON body as is; an SSE stream's last `data:`
/// event that is a response (`result` or `error`), progress notifications skipped.
fn rpc_response(body: &[u8], content_type: Option<&str>) -> Option<Map<String, Value>> {
    let response = |v: Value| match v {
        Value::Object(m) if m.contains_key("result") || m.contains_key("error") => Some(m),
        _ => None,
    };
    let sse = content_type.is_some_and(|t| t.trim_start().starts_with("text/event-stream"));
    if !sse {
        return serde_json::from_slice(body).ok().and_then(response);
    }
    let text = String::from_utf8_lossy(body);
    let mut last = None;
    let mut data = String::new();
    let mut flush = |data: &mut String| {
        if !data.is_empty() {
            if let Some(r) = serde_json::from_str(data).ok().and_then(response) {
                last = Some(r);
            }
            data.clear();
        }
    };
    for raw in text.split('\n') {
        let l = raw.strip_suffix('\r').unwrap_or(raw);
        if l.is_empty() {
            flush(&mut data);
        } else if let Some(rest) = l.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
        }
    }
    flush(&mut data);
    last
}

/// An image's bytes from its base64, when it decodes.
fn decoded(data: &Value) -> Option<Vec<u8>> {
    STANDARD.decode(data.as_str()?).ok()
}

/// An MCP reply's outcome, error, result and images.
fn mcp_reply(
    body: &[u8],
    content_type: Option<&str>,
) -> (&'static str, Value, Value, Vec<Vec<u8>>) {
    let Some(response) = rpc_response(body, content_type) else {
        return ("incomplete", Value::Null, Value::Null, Vec::new());
    };
    let (outcome, error) = mcp_outcome(&response);
    if matches!(outcome, "rpc_error" | "input_required") {
        return (outcome, error, Value::Null, Vec::new());
    }
    let result = response.get("result").cloned().unwrap_or(Value::Null);
    let images: Vec<Vec<u8>> = result
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("image"))
        .filter_map(|item| decoded(item.get("data")?))
        .collect();
    let sc = result
        .get("structuredContent")
        .cloned()
        .unwrap_or(Value::Null);
    (outcome, error, sc, images)
}

/// An MCP response's outcome and error: `rpc_error`, `input_required`, `error` (a result with
/// `isError`) or `complete`.
fn mcp_outcome(response: &Map<String, Value>) -> (&'static str, Value) {
    if let Some(e) = response.get("error") {
        return ("rpc_error", error_of(e));
    }
    let result = response.get("result").unwrap_or(&Value::Null);
    if result.get("resultType").and_then(Value::as_str) == Some("input_required") {
        return ("input_required", Value::Null);
    }
    if result.get("isError") == Some(&Value::Bool(true)) {
        return ("error", error_of(&result["structuredContent"]));
    }
    ("complete", Value::Null)
}

/// What came of a call whose reply ended whole, and its error's `code` (null when it didn't fail
/// or its error has none), as its trajectory line says them (`outcome`, `error.code`): for a
/// reader that wants no more of the reply (the edge's spans). `mcp` is the call's `api`, `status`
/// and `content_type` its `reply` record's, `reply` its `reply_data` joined; a REST call's
/// outcome needs its reply only when `status` isn't a success.
pub fn outcome(
    mcp: bool,
    status: u16,
    content_type: Option<&str>,
    reply: &[u8],
) -> (&'static str, Value) {
    let (outcome, error) = if mcp {
        rpc_response(reply, content_type).map_or(("incomplete", Value::Null), |r| mcp_outcome(&r))
    } else {
        let (outcome, error, ..) = rest_reply(reply, Some(status.into()));
        (outcome, error)
    };
    (outcome, error.get("code").cloned().unwrap_or(Value::Null))
}

/// A REST reply's outcome, error, result (its body with every image's `data` taken out) and the
/// images those carried.
fn rest_reply(body: &[u8], status: Option<u64>) -> (&'static str, Value, Value, Vec<Vec<u8>>) {
    let ok = status.is_some_and(|s| (200..300).contains(&s));
    let mut images = Vec::new();
    let result = match serde_json::from_slice::<Value>(body) {
        Ok(mut v) => {
            take_images(&mut v, &mut images);
            v
        }
        Err(_) => Value::Null,
    };
    if ok {
        return ("complete", Value::Null, result, images);
    }
    ("error", error_of(&result["error"]), result, images)
}

/// An error's `code` and `message`, each null when it has none.
fn error_of(e: &Value) -> Value {
    json!({"code": e["code"], "message": e["message"]})
}

/// Takes the base64 `data` out of every image object in `v` (one with an `image/…` `mime_type`),
/// keeping its bytes, depth first in order.
fn take_images(v: &mut Value, images: &mut Vec<Vec<u8>>) {
    match v {
        Value::Object(m) => {
            let image = m
                .get("mime_type")
                .and_then(Value::as_str)
                .is_some_and(|t| t.starts_with("image/"));
            if image
                && m.get("data").is_some_and(Value::is_string)
                && let Some(bytes) = m.remove("data").as_ref().and_then(decoded)
            {
                images.push(bytes);
            }
            for sub in m.values_mut() {
                take_images(sub, images);
            }
        }
        Value::Array(items) => {
            for sub in items {
                take_images(sub, images);
            }
        }
        _ => {}
    }
}
