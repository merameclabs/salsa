//! The exports: JSONL, byte-exact, and asciicast v2. Both verify first, and an
//! invalid recording exports nothing; each gives what verifying found with the export.

use std::io::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};

use crate::{
    AGENT_KIND, DESKTOP_KIND, DataKey, Header, ReadError, Record, Verified, agent, anchor::hex,
    kind, kind_name, parse_header, verify,
};

/// The recording as JSONL: `{"header": …}`, one line per record in stored order, then `{"end":
/// …}`.
pub fn export_jsonl(
    data: &[u8],
    id: &str,
    key: impl FnOnce(&Header) -> Result<DataKey, ReadError>,
) -> Result<(Vec<u8>, Verified), ReadError> {
    let mut lines = Vec::new();
    let v = verify(data, id, key, |r| {
        serde_json::to_writer(&mut lines, &record_json(&r)).expect("writing to a Vec");
        lines.push(b'\n');
    })?;
    // The stored header object, its keys in their stored order, on one line.
    let header: Value = serde_json::from_slice(&v.header_json).expect("verify parsed the header");
    let mut out = Vec::with_capacity(lines.len() + v.header_json.len() + 128);
    serde_json::to_writer(&mut out, &json!({ "header": header })).expect("writing to a Vec");
    out.push(b'\n');
    out.append(&mut lines);
    let end = json!({"end": {
        "state": v.state(),
        "segments": v.segments,
        "records": v.records,
        "torn_tail_bytes": v.torn_tail_bytes,
    }});
    serde_json::to_writer(&mut out, &end).expect("writing to a Vec");
    out.push(b'\n');
    Ok((out, v))
}

fn record_json(r: &Record<'_>) -> Value {
    let mut m = Map::new();
    m.insert("t_us".into(), r.t_us.into());
    let name = kind_name(r.kind);
    m.insert(
        "kind".into(),
        name.map_or_else(|| r.kind.into(), Into::into),
    );
    let u32_at = |i: usize| u32::from_be_bytes(r.payload[i..i + 4].try_into().expect("4 bytes"));
    let u16_at = |i: usize| u16::from_be_bytes(r.payload[i..i + 2].try_into().expect("2 bytes"));
    match r.kind {
        kind::REDACTED => {
            m.insert("bytes".into(), u32_at(0).into());
        }
        kind::RESIZE => {
            m.insert("cols".into(), u16_at(0).into());
            m.insert("rows".into(), u16_at(2).into());
        }
        kind::GAP | kind::LOST | kind::EVENT | kind::CALL | kind::REPLY => {
            // verify checked these are JSON objects.
            if let Ok(Value::Object(fields)) = serde_json::from_slice(r.payload) {
                m.extend(fields);
            }
        }
        kind::REQUEST | kind::REPLY_DATA => {
            let (call, data) = agent::split_data(r.payload);
            m.insert("call".into(), call.into());
            m.insert("data".into(), STANDARD.encode(data).into());
        }
        kind::IMAGE => {
            // verify checked its size.
            if let Some((sha, offset, data)) = crate::split_image(r.payload) {
                m.insert("sha256".into(), hex(&sha).into());
                m.insert("offset".into(), offset.into());
                m.insert("data".into(), STANDARD.encode(data).into());
            }
        }
        kind::JOB_OUTPUT => {
            let (job, offset, data) = agent::split_job_output(r.payload);
            m.insert("job".into(), job.into());
            m.insert("offset".into(), offset.into());
            m.insert("data".into(), STANDARD.encode(data).into());
        }
        _ => {
            m.insert("data".into(), STANDARD.encode(r.payload).into());
        }
    }
    Value::Object(m)
}

/// The recording as asciicast v2: the header line, then its output, input, resizes and markers,
/// sorted by time with ties kept in order. An agent recording's is a transcript of its calls,
/// replies and job output. A desktop recording has none.
pub fn export_cast(
    data: &[u8],
    id: &str,
    key: impl FnOnce(&Header) -> Result<DataKey, ReadError>,
) -> Result<(Vec<u8>, Verified), ReadError> {
    if parse_header(data, id).is_ok_and(|(h, _)| h.kind == DESKTOP_KIND) {
        return Err(ReadError::NoExport(
            "a desktop recording has no asciicast".into(),
        ));
    }
    let mut events: Vec<(u64, u8, Vec<u8>)> = Vec::new();
    let v = verify(data, id, key, |r| match r.kind {
        kind::OUTPUT | kind::INPUT | kind::RESIZE | kind::REDACTED | kind::LOST => {
            events.push((r.t_us, r.kind, r.payload.to_vec()))
        }
        kind::EVENT if is_cast_event(r.payload) => {
            events.push((r.t_us, r.kind, r.payload.to_vec()))
        }
        kind::CALL | kind::REQUEST | kind::REPLY_DATA | kind::REPLY | kind::JOB_OUTPUT => {
            events.push((r.t_us, r.kind, r.payload.to_vec()))
        }
        _ => {}
    })?;
    let lines = if v.header.kind == AGENT_KIND {
        agent::cast_lines(&events)
    } else {
        events.sort_by_key(|e| e.0);
        terminal_lines(&events)
    };
    Ok((cast_bytes(&v, &lines), v))
}

fn is_cast_event(payload: &[u8]) -> bool {
    const WATCHED: &[u8] = b"\"event\":\"watched\"";
    // A cheap filter before parsing: only the freeze events, lease marks, a person's
    // file transfers and an admin's unlisted watch (invisible monitoring)
    // become markers, and `job_ended` a line.
    payload.windows(6).any(|w| w == b"input_")
        || payload.windows(WATCHED.len()).any(|w| w == WATCHED)
        || payload.windows(9).any(|w| w == b"job_ended")
        || payload.windows(7).any(|w| w == b"\"lease\"")
        || payload.windows(14).any(|w| w == b"\"event\":\"file\"")
}

/// The marker text of a record of `kind` with `payload`: a `lost` record's, or an `input_frozen`,
/// `input_resumed` or `lease` event's, or an agent's `mark`'s; `None` for anything else. The terminal player's markers and
/// the desktop player's timeline use it.
pub fn marker_text(k: u8, payload: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(payload).unwrap_or_default();
    if k == kind::LOST {
        let (n, b) = (
            v["records"].as_u64().unwrap_or(0),
            v["bytes"].as_u64().unwrap_or(0),
        );
        return Some(format!("recording lost {n} records ({b} bytes)"));
    }
    if k != kind::EVENT {
        return None;
    }
    match v["event"].as_str() {
        Some("input_frozen") => {
            let s = v["lag_ms"].as_u64().unwrap_or(0) / 1000;
            Some(format!("input paused: the recording was {s} s behind"))
        }
        Some("input_resumed") => Some("input resumed".to_owned()),
        // A change of an agent session's input lease.
        Some("lease") => Some(format!(
            "lease: {} by {}, now {}",
            v["op"].as_str().unwrap_or("?"),
            v["by"].as_str().unwrap_or("?"),
            v["state"].as_str().unwrap_or("?")
        )),
        // What the agent drew on the desktop, by its label or its
        // words' start (the agent's words, unchecked).
        Some(crate::marks::MARK) => {
            let words = match v["label"].as_str().filter(|l| !l.is_empty()) {
                Some(label) => label.to_owned(),
                None => {
                    let text = v["text"].as_str().unwrap_or_default();
                    let cut: String = text.chars().take(40).collect();
                    if cut.len() < text.len() {
                        format!("{cut}…")
                    } else {
                        cut
                    }
                }
            };
            let kind = v["type"].as_str().unwrap_or("mark");
            Some(if words.is_empty() {
                format!("the agent's {kind}")
            } else {
                format!("the agent's {kind}: {words}")
            })
        }
        // Invisible monitoring: an admin joined to watch, unlisted.
        Some("watched") => Some(format!(
            "watched unlisted by {}",
            v["by"].as_str().unwrap_or("?")
        )),
        // A person's file transfer in a terminal session, at its end.
        Some("file") => {
            let (path, bytes) = (
                v["path"].as_str().unwrap_or("?"),
                v["bytes"].as_u64().unwrap_or(0),
            );
            let upload = v["direction"].as_str() == Some("upload");
            Some(match (v["outcome"].as_str(), upload) {
                (Some("done"), true) => format!("uploaded {path} ({bytes} bytes)"),
                (Some("done"), false) => format!("downloaded {path} ({bytes} bytes)"),
                (Some("cancelled"), true) => {
                    format!("upload of {path} cancelled after {bytes} bytes")
                }
                (Some("cancelled"), false) => {
                    format!("download of {path} cancelled after {bytes} bytes")
                }
                (_, true) => format!("upload of {path} failed after {bytes} bytes"),
                (_, false) => format!("download of {path} failed after {bytes} bytes"),
            })
        }
        _ => None,
    }
}

/// A terminal recording's cast lines, from its events sorted by time.
fn terminal_lines(events: &[(u64, u8, Vec<u8>)]) -> Vec<(u64, u8, String)> {
    let mut lines: Vec<(u64, u8, String)> = Vec::with_capacity(events.len());
    let (mut out_text, mut in_text) = (Utf8Stream::default(), Utf8Stream::default());
    let (mut last_o, mut last_i) = (None, None);
    for (t, k, payload) in events {
        let (code, text) = match *k {
            kind::OUTPUT => {
                last_o = Some(lines.len());
                (b'o', out_text.push(payload))
            }
            kind::INPUT => {
                last_i = Some(lines.len());
                (b'i', in_text.push(payload))
            }
            kind::RESIZE => {
                let cols = u16::from_be_bytes([payload[0], payload[1]]);
                let rows = u16::from_be_bytes([payload[2], payload[3]]);
                (b'r', format!("{cols}x{rows}"))
            }
            kind::REDACTED => {
                let n = u32::from_be_bytes(payload[..4].try_into().expect("4 bytes"));
                (b'm', format!("input redacted ({n} bytes)"))
            }
            _ => match marker_text(*k, payload) {
                Some(m) => (b'm', m),
                None => continue,
            },
        };
        lines.push((*t, code, text));
    }
    // A sequence cut off by the end of the recording is one U+FFFD.
    for (stream, last) in [(&mut out_text, last_o), (&mut in_text, last_i)] {
        if let (true, Some(i)) = (stream.finish(), last) {
            lines[i].2.push(char::REPLACEMENT_CHARACTER);
        }
    }
    lines
}

/// The cast's bytes: the header line, then each line as `[SECONDS,CODE,TEXT]`.
fn cast_bytes(v: &Verified, lines: &[(u64, u8, String)]) -> Vec<u8> {
    let h = &v.header;
    let header = json!({
        "version": 2,
        "width": h.cols,
        "height": h.rows,
        "timestamp": h.started_unix().unwrap_or(0),
        "title": format!("{} · {}", h.target, h.recording),
        "env": {"TERM": "xterm-256color"},
    });
    let mut out = Vec::with_capacity(lines.iter().map(|l| l.2.len() + 24).sum::<usize>() + 256);
    serde_json::to_writer(&mut out, &header).expect("writing to a Vec");
    out.push(b'\n');
    for (t, code, text) in lines {
        write!(out, "[{},\"{}\",", seconds(*t), *code as char).expect("writing to a Vec");
        serde_json::to_writer(&mut out, text).expect("writing to a Vec");
        out.extend_from_slice(b"]\n");
    }
    out
}

/// Microseconds as seconds, with at most 6 decimals and no trailing zeros.
fn seconds(t_us: u64) -> String {
    let (s, frac) = (t_us / 1_000_000, t_us % 1_000_000);
    if frac == 0 {
        return s.to_string();
    }
    let mut text = format!("{s}.{frac:06}");
    while text.ends_with('0') {
        text.pop();
    }
    text
}

/// UTF-8 decoding across records: an incomplete sequence at a record's end is joined to the next
/// record's start, and an invalid byte becomes U+FFFD.
#[derive(Default)]
pub(crate) struct Utf8Stream {
    carry: Vec<u8>,
}

impl Utf8Stream {
    pub(crate) fn push(&mut self, bytes: &[u8]) -> String {
        let joined;
        let mut rest = if self.carry.is_empty() {
            bytes
        } else {
            let mut j = std::mem::take(&mut self.carry);
            j.extend_from_slice(bytes);
            joined = j;
            &joined[..]
        };
        let mut text = String::with_capacity(rest.len());
        loop {
            match std::str::from_utf8(rest) {
                Ok(s) => {
                    text.push_str(s);
                    return text;
                }
                Err(e) => {
                    let (good, bad) = rest.split_at(e.valid_up_to());
                    text.push_str(std::str::from_utf8(good).expect("valid up to here"));
                    match e.error_len() {
                        Some(n) => {
                            text.push(char::REPLACEMENT_CHARACTER);
                            rest = &bad[n..];
                        }
                        None => {
                            self.carry = bad.to_vec();
                            return text;
                        }
                    }
                }
            }
        }
    }

    /// Whether an incomplete sequence was left at the end.
    pub(crate) fn finish(&mut self) -> bool {
        !std::mem::take(&mut self.carry).is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seconds_have_at_most_six_decimals() {
        assert_eq!(seconds(0), "0");
        assert_eq!(seconds(1_500_000), "1.5");
        assert_eq!(seconds(1), "0.000001");
        assert_eq!(seconds(12_345_678), "12.345678");
    }

    #[test]
    fn utf8_joins_across_pushes() {
        let mut s = Utf8Stream::default();
        let euro = "€".as_bytes();
        assert_eq!(s.push(&[b'a', euro[0]]), "a");
        assert_eq!(s.push(&euro[1..]), "€");
        assert_eq!(s.push(b"\xffb"), "\u{FFFD}b");
        assert!(!s.finish());
        assert_eq!(s.push(&euro[..2]), "");
        assert!(s.finish());
    }

    #[test]
    fn file_transfer_marks_say_what_moved() {
        let mark = |v: Value| marker_text(kind::EVENT, v.to_string().as_bytes());
        let file = |d: &str, o: &str| json!({"event": "file", "direction": d, "path": "/home/u/a.txt", "bytes": 12, "outcome": o});
        for (d, o, want) in [
            ("upload", "done", "uploaded /home/u/a.txt (12 bytes)"),
            ("download", "done", "downloaded /home/u/a.txt (12 bytes)"),
            (
                "upload",
                "cancelled",
                "upload of /home/u/a.txt cancelled after 12 bytes",
            ),
            (
                "download",
                "failed",
                "download of /home/u/a.txt failed after 12 bytes",
            ),
        ] {
            assert_eq!(mark(file(d, o)).as_deref(), Some(want));
            // The cast takes it.
            assert!(is_cast_event(file(d, o).to_string().as_bytes()));
        }
    }

    /// Invisible monitoring: an admin's unlisted watch is a marker, in the cast too.
    #[test]
    fn an_unlisted_watch_is_marked() {
        let watched = json!({"event": "watched", "by": "u-1", "unlisted": true}).to_string();
        assert_eq!(
            marker_text(kind::EVENT, watched.as_bytes()).as_deref(),
            Some("watched unlisted by u-1")
        );
        assert!(is_cast_event(watched.as_bytes()));
    }
}
