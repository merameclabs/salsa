//! An agent's calls as OpenTelemetry spans (`design/agent-surface.md` §14): every call recorded
//! on an agent session ([`crate::calls`]) is one `execute_tool {tool}` span with the GenAI
//! semantic conventions' attributes, which the exporter sends to `[telemetry]`'s collector
//! (`POST …/v1/traces`). A span is made from what the call's `call` and `reply` records say, as
//! the trajectory export's line is.
//!
//! - **Its time** is from the request's arrival to the end of its reply (an SSE stream's end), or
//!   to the client's going, whether its reply had begun or not (or a run's stop).
//! - **Its trace:** a call whose `call` record has a `traceparent` (a W3C trace context) is a
//!   child of the caller's span, in the caller's trace; when the caller didn't sample its trace,
//!   the call has no span, as a tracer with the default sampler makes none. A call with none
//!   starts no trace of its own: the calls of a named run (a `run_id`'s `RUN`, or a run in the
//!   app) are in one trace, and those of a session in the unnamed run in one, each a root span.
//!   Those trace ids are the SHA-256 of the principal and run, or of the session's id.
//! - **What it says:** the tool, the session, its target and principal, the call's number in the
//!   session's recording, its `run_id`, and what came of it ([`salsa_rec::outcome`], the
//!   trajectory's word): a call that failed has status `ERROR` and `error.type`, Salsa's error
//!   code (`policy_denied`), a JSON-RPC error's number, `incomplete` when the client went before
//!   the reply ended, or `_OTHER`. **Never** an argument, a result, or an error's message, and of
//!   the caller's own words only bounded ones (its JSON-RPC id up to [`MAX_REQUEST_ID`] bytes).
//! - **Its kind** is `SERVER`, the MCP conventions' for a server's `tools/call`: Salsa serves
//!   the call, where the GenAI conventions' `INTERNAL` is for a tool run in its caller's process.
//! - **The queue** holds at most [`QUEUE`] spans, in memory: when the collector doesn't take
//!   them in time the oldest are dropped, and counted. Nothing a call does waits for it.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;

use super::attr;
use crate::agent::Agent;
use crate::calls::Head;

/// The most spans that wait for the collector.
pub(crate) const QUEUE: usize = 2048;
/// The most spans in one export; as many waiting wake the exporter before its interval.
pub(crate) const BATCH: usize = 512;

/// The longest JSON-RPC id a span says, in bytes: every other word of a caller's in a span is
/// bounded where it is taken (a `run_id`'s parts at 64, a `traceparent` at 128).
const MAX_REQUEST_ID: usize = 128;

/// OTLP's `SPAN_KIND_SERVER` and `STATUS_CODE_ERROR`.
const KIND_SERVER: u8 = 2;
const STATUS_ERROR: u8 = 2;
/// OTLP's span flags above the W3C trace flags: whether the parent is remote is known, and it is.
const HAS_IS_REMOTE: u32 = 0x100;
const IS_REMOTE: u32 = 0x200;
/// The W3C trace flag `sampled`.
const SAMPLED: u8 = 0x01;

/// When a call arrived: its span's start.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Arrived {
    wall: SystemTime,
    at: Instant,
}

impl Arrived {
    pub(crate) fn now() -> Self {
        Self {
            wall: SystemTime::now(),
            at: Instant::now(),
        }
    }
}

/// The spans on their way to the collector.
#[derive(Debug, Default)]
pub(crate) struct Spans {
    queue: Mutex<Queue>,
    /// Told when [`BATCH`] spans wait.
    pub(super) batch: Notify,
}

#[derive(Debug, Default)]
struct Queue {
    /// Each span with its number, oldest first.
    spans: VecDeque<(u64, Value)>,
    /// The next span's number.
    next: u64,
    /// Spans dropped since [`Spans::take_dropped`].
    dropped: u64,
}

impl Spans {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn push(&self, span: Value) {
        let mut queue = self.queue();
        if queue.spans.len() == QUEUE {
            queue.spans.pop_front();
            queue.dropped += 1;
        }
        let number = queue.next;
        queue.next += 1;
        queue.spans.push_back((number, span));
        if queue.spans.len() == BATCH {
            self.batch.notify_one();
        }
    }

    /// The oldest spans, at most [`BATCH`], and the last one's number for [`Self::sent`]; `None`
    /// when none waits. They stay queued until they are sent.
    pub(crate) fn oldest(&self) -> Option<(u64, Vec<Value>)> {
        let queue = self.queue();
        let batch: Vec<&(u64, Value)> = queue.spans.iter().take(BATCH).collect();
        let through = batch.last()?.0;
        Some((through, batch.into_iter().map(|(_, s)| s.clone()).collect()))
    }

    /// The collector has every span through number `through`.
    pub(super) fn sent(&self, through: u64) {
        let mut queue = self.queue();
        while queue.spans.front().is_some_and(|(n, _)| *n <= through) {
            queue.spans.pop_front();
        }
    }

    /// How many spans were dropped since this was last asked.
    pub(super) fn take_dropped(&self) -> u64 {
        std::mem::take(&mut self.queue().dropped)
    }

    /// The span of call `number` on `agent`'s session, whose `call` record is `head`'s; `None`
    /// when its caller's trace isn't sampled.
    pub(crate) fn open(self: &Arc<Self>, head: &Head, number: u64, agent: &Agent) -> Option<Open> {
        let session = agent.session_id();
        let (trace_id, parent, flags) = match head.traceparent.as_deref().and_then(trace_context) {
            Some((_, _, flags)) if flags & SAMPLED == 0 => return None,
            Some((trace, parent, flags)) => (
                trace.to_owned(),
                Some(parent.to_owned()),
                u32::from(flags) | HAS_IS_REMOTE | IS_REMOTE,
            ),
            None => {
                let of = if agent.run.is_empty() {
                    format!("salsa session\0{session}")
                } else {
                    format!("salsa run\0{}\0{}", agent.principal, agent.run)
                };
                (
                    salsa_ipc::hex(&Sha256::digest(of)[..16]),
                    None,
                    u32::from(SAMPLED) | HAS_IS_REMOTE,
                )
            }
        };
        let mut span_id = [0u8; 8];
        getrandom::fill(&mut span_id).expect("the OS random number generator works");
        let mcp = head.api == "mcp";
        let mut attributes = vec![
            attr("gen_ai.operation.name", "execute_tool"),
            attr("gen_ai.tool.name", head.tool),
            attr("salsa.api", head.api),
            attr("salsa.session.id", &session),
            json!({"key": "salsa.call", "value": {"intValue": number.to_string()}}),
            attr("salsa.target", &agent.target),
            attr("salsa.principal.id", &agent.principal),
        ];
        if !agent.run.is_empty() {
            attributes.push(attr("gen_ai.conversation.id", &agent.run));
        }
        if let Some(run_id) = &head.run_id {
            attributes.push(attr("salsa.run.id", run_id));
        }
        if mcp {
            attributes.push(attr("mcp.method.name", "tools/call"));
            // The id is the caller's own words: a long one stays in the recording alone.
            match &head.rpc_id {
                Value::String(id) if id.len() <= MAX_REQUEST_ID => {
                    attributes.push(attr("jsonrpc.request.id", id));
                }
                Value::Number(id) => attributes.push(attr("jsonrpc.request.id", &id.to_string())),
                _ => {}
            }
        }
        Some(Open {
            spans: self.clone(),
            trace_id,
            span_id: salsa_ipc::hex(&span_id),
            parent,
            flags,
            name: format!("execute_tool {}", head.tool),
            arrived: head.arrived,
            attributes,
            mcp,
            keep: mcp,
            reply: Vec::new(),
        })
    }
}

/// A W3C `traceparent`'s trace id, parent id and flags; `None` when `header` isn't one.
fn trace_context(header: &str) -> Option<(&str, &str, u8)> {
    let mut parts = header.split('-');
    let (version, trace, parent, flags) =
        (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let hex = |s: &str, len: usize| {
        s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    };
    let zero = |s: &str| s.bytes().all(|b| b == b'0');
    // Version 00 is these four fields alone; a later version may add more after them.
    let known = hex(version, 2) && version != "ff" && (version != "00" || parts.next().is_none());
    if !known
        || !hex(trace, 32)
        || zero(trace)
        || !hex(parent, 16)
        || zero(parent)
        || !hex(flags, 2)
    {
        return None;
    }
    Some((trace, parent, u8::from_str_radix(flags, 16).ok()?))
}

/// A call's span, from its `call` record to its `reply`.
pub(crate) struct Open {
    spans: Arc<Spans>,
    trace_id: String,
    span_id: String,
    /// The caller's span, when the call came with a trace context.
    parent: Option<String>,
    flags: u32,
    name: String,
    arrived: Arrived,
    attributes: Vec<Value>,
    mcp: bool,
    /// Whether the outcome needs the reply's bytes: an MCP call's always (its error is in its
    /// result), a REST call's when its status isn't a success.
    keep: bool,
    reply: Vec<u8>,
}

impl Open {
    /// The reply's status, known before its body.
    pub(crate) fn status(&mut self, status: u16) {
        self.keep |= !(200..300).contains(&status);
    }

    /// Bytes of the reply's body.
    pub(crate) fn data(&mut self, data: &[u8]) {
        if self.keep {
            self.reply.extend_from_slice(data);
        }
    }

    /// The call's `reply` record is made: the span ends, and waits for the collector.
    pub(crate) fn end(self, status: u16, content_type: Option<&str>, complete: bool) {
        let (outcome, code) = if complete {
            salsa_rec::outcome(self.mcp, status, content_type, &self.reply)
        } else {
            ("incomplete", Value::Null)
        };
        self.finish(Some(status), outcome, code);
    }

    /// The call ended before its reply began: `incomplete`, with no HTTP status.
    pub(crate) fn abandoned(self) {
        self.finish(None, "incomplete", Value::Null);
    }

    /// The span ends, with what came of the call, and waits for the collector.
    fn finish(mut self, status: Option<u16>, outcome: &str, code: Value) {
        self.attributes.push(attr("salsa.call.outcome", outcome));
        if let Some(status) = status.filter(|_| !self.mcp) {
            self.attributes.push(
                json!({"key": "http.response.status_code", "value": {"intValue": status.to_string()}}),
            );
        }
        let failed = !matches!(outcome, "complete" | "input_required");
        if failed {
            let error = match code {
                Value::String(code) => code,
                Value::Number(code) => code.to_string(),
                _ if outcome == "incomplete" => outcome.to_owned(),
                _ => "_OTHER".to_owned(),
            };
            self.attributes.push(attr("error.type", &error));
        }
        let nanos = |t: SystemTime| {
            t.duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
                .to_string()
        };
        let mut span = json!({
            "traceId": self.trace_id,
            "spanId": self.span_id,
            "flags": self.flags,
            "name": self.name,
            "kind": KIND_SERVER,
            "startTimeUnixNano": nanos(self.arrived.wall),
            "endTimeUnixNano": nanos(self.arrived.wall + self.arrived.at.elapsed()),
            "attributes": self.attributes,
        });
        if let Some(parent) = self.parent {
            span["parentSpanId"] = parent.into();
        }
        if failed {
            span["status"] = json!({"code": STATUS_ERROR});
        }
        self.spans.push(span);
    }
}
