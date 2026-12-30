//! Recording the calls made on agent sessions. The edge captures each call
//! and its reply; the session's adapter writes them into the recording.
//!
//! - **A call on a session** ([`Call`]): its `call` record, then its request body as `request`
//!   records, go to the session's task as soon as the call is known to name the session, so they
//!   reach the adapter before anything the call does there. Calls are numbered from 1 in each
//!   session, in the order their `call` records are made.
//! - **Its reply** ([`tee`]): the response body is wrapped, so the bytes the HTTP layer is handed
//!   are recorded as they go, a JSON body or an SSE stream's alike, then the `reply` record once
//!   the body ends or the client goes. Status, headers and bytes don't change.
//! - **An MCP `session_open`** names its session only once it has opened it, so its records wait
//!   for that ([`Pending`]); one that fails records nothing.
//! - **Never recorded:** request headers but `traceparent`, response headers but `Content-Type`.
//!   Recorded content never reaches a log line.
//! - **Its span** ([`crate::telemetry::spans`]): with `[telemetry]`, each call recorded is also an
//!   `execute_tool` span for the collector, from the request's arrival to its `reply` record, or
//!   to the call's drop when there is none (its caller went before the reply began).

use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::task::{Context, Poll};

use axum::body::{Body, Bytes};
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderMap, Method, Uri};
use axum::response::Response;
use hyper::body::{Body as HttpBody, Frame, SizeHint};
use salsa_rec::{CallHead, MAX_AGENT_DATA, ReplyEnd, kind};
use serde_json::Value;

use crate::agent::Agent;
use crate::telemetry::spans::{Arrived, Open};

/// The longest `traceparent` recorded.
const MAX_TRACEPARENT: usize = 128;

/// A record on its way to the session's adapter.
#[derive(Debug)]
pub(crate) struct Rec {
    pub(crate) kind: u8,
    pub(crate) payload: Vec<u8>,
    /// For a `reply` record: its call's number, which a closing session waits for.
    pub(crate) reply_of: Option<u64>,
}

/// What a call's `call` record says, but its number and size.
#[derive(Debug, Clone)]
pub(crate) struct Head {
    pub(crate) api: &'static str,
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) tool: &'static str,
    pub(crate) rpc_id: Value,
    pub(crate) run_id: Option<String>,
    pub(crate) traceparent: Option<String>,
    /// When the request arrived: not recorded, its span's start.
    pub(crate) arrived: Arrived,
}

impl Head {
    /// A REST call's head: `tool` is the operation.
    pub(crate) fn rest(
        method: &Method,
        uri: &Uri,
        headers: &HeaderMap,
        tool: &'static str,
    ) -> Self {
        Self::new("rest", method, uri, headers, tool)
    }

    /// An MCP `tools/call`'s head, with its JSON-RPC id, its `run_id` argument, and its
    /// `params._meta.traceparent`: where MCP carries a caller's trace context, which is the
    /// call's when it has one, whatever the HTTP request's header says.
    pub(crate) fn mcp(
        method: &Method,
        uri: &Uri,
        headers: &HeaderMap,
        tool: &'static str,
        rpc_id: &Value,
        run_id: Option<&Value>,
        traceparent: Option<&Value>,
    ) -> Self {
        let head = Self::new("mcp", method, uri, headers, tool);
        Self {
            rpc_id: rpc_id.clone(),
            run_id: run_id.and_then(Value::as_str).map(str::to_owned),
            traceparent: traceparent
                .and_then(Value::as_str)
                .and_then(|v| recordable(v.as_bytes()))
                .or(head.traceparent),
            ..head
        }
    }

    fn new(
        api: &'static str,
        method: &Method,
        uri: &Uri,
        headers: &HeaderMap,
        tool: &'static str,
    ) -> Self {
        let traceparent = headers
            .get("traceparent")
            .and_then(|v| recordable(v.as_bytes()));
        Self {
            api,
            method: method.as_str().to_owned(),
            path: uri
                .path_and_query()
                .map_or_else(|| uri.path().to_owned(), |p| p.as_str().to_owned()),
            tool,
            rpc_id: Value::Null,
            run_id: None,
            traceparent,
            arrived: Arrived::now(),
        }
    }
}

/// A `traceparent` as it is recorded: 1 to [`MAX_TRACEPARENT`] bytes of visible ASCII, or none.
fn recordable(traceparent: &[u8]) -> Option<String> {
    ((1..=MAX_TRACEPARENT).contains(&traceparent.len())
        && traceparent.iter().all(|b| (0x21..=0x7e).contains(b)))
    .then(|| String::from_utf8_lossy(traceparent).into_owned())
}

/// A call recorded in its session's recording.
pub(crate) struct Call {
    agent: Arc<Agent>,
    number: u64,
    /// Its span, when `[telemetry]` names a collector and its caller's trace is sampled.
    span: Option<Box<Open>>,
}

impl Call {
    /// Records a call on `agent`'s session: its `call` record and its request body (`None` when
    /// it wasn't kept: refused for its size).
    pub(crate) fn start(agent: &Arc<Agent>, head: Head, body: Option<&[u8]>) -> Self {
        let mut span = None;
        let number = agent.record_call(|number| {
            span = agent
                .spans
                .as_ref()
                .and_then(|spans| spans.open(&head, number, agent))
                .map(Box::new);
            let head = CallHead {
                call: number,
                api: head.api,
                method: head.method,
                path: head.path,
                tool: head.tool,
                rpc_id: head.rpc_id,
                run_id: head.run_id,
                traceparent: head.traceparent,
                bytes: body.map(|b| b.len() as u64),
            };
            let mut recs = vec![Rec {
                kind: kind::CALL,
                payload: head.to_payload(),
                reply_of: None,
            }];
            for piece in body.unwrap_or_default().chunks(MAX_AGENT_DATA) {
                recs.push(Rec {
                    kind: kind::REQUEST,
                    payload: salsa_rec::data_payload(number, piece),
                    reply_of: None,
                });
            }
            recs
        });
        Self {
            agent: agent.clone(),
            number,
            span,
        }
    }

    pub(crate) fn number(&self) -> u64 {
        self.number
    }

    /// Records a whole JSON reply given in-process (Agents in the app: a run's calls): its data, then its
    /// end, as an MCP call's `200` answer.
    pub(crate) fn replied(mut self, reply: &[u8]) {
        self.reply_data(reply);
        self.reply(
            200,
            Some("application/json".to_owned()),
            reply.len() as u64,
            true,
        );
    }

    /// The reply's status, known before its body: what the span keeps of the body turns on it.
    fn answering(mut self, status: u16) -> Self {
        if let Some(span) = &mut self.span {
            span.status(status);
        }
        self
    }

    fn reply_data(&mut self, data: &[u8]) {
        if let Some(span) = &mut self.span {
            span.data(data);
        }
        for piece in data.chunks(MAX_AGENT_DATA) {
            self.agent.record(Rec {
                kind: kind::REPLY_DATA,
                payload: salsa_rec::data_payload(self.number, piece),
                reply_of: None,
            });
        }
    }

    fn reply(mut self, status: u16, content_type: Option<String>, bytes: u64, complete: bool) {
        if let Some(span) = self.span.take() {
            span.end(status, content_type.as_deref(), complete);
        }
        let end = ReplyEnd {
            call: self.number,
            status,
            content_type,
            bytes,
            complete,
        };
        self.agent.record(Rec {
            kind: kind::REPLY,
            payload: end.to_payload(),
            reply_of: Some(self.number),
        });
    }
}

impl Drop for Call {
    /// A call dropped before its reply began: its caller went while it ran (the request's task
    /// was dropped), or its run stopped. The recording has its `call` alone, which the trajectory
    /// says is `incomplete`, and so does its span.
    fn drop(&mut self) {
        if let Some(span) = self.span.take() {
            span.abandoned();
        }
    }
}

/// Where an MCP `session_open` puts the session it opened or reused.
pub(crate) type Opened = Arc<OnceLock<Arc<Agent>>>;

/// An MCP `session_open` whose session isn't known yet: its head and request body, kept until it
/// is.
pub(crate) struct Pending {
    pub(crate) opened: Opened,
    pub(crate) head: Head,
    pub(crate) body: Bytes,
}

/// What a reply is recorded for.
pub(crate) enum For {
    Call(Call),
    Pending(Box<Pending>),
}

/// A reply with what its client isn't sent (an MCP result's `structuredContent`), which the record
/// holds in the place of the bytes that went.
#[derive(Clone, Default)]
pub(crate) struct Whole(Arc<Mutex<Option<Bytes>>>);

impl Whole {
    /// Keeps `bytes` for the record, before the body's frame they stand for is sent.
    pub(crate) fn keep(&self, bytes: Bytes) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(bytes);
    }

    fn take(&self) -> Option<Bytes> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// The response, its body recorded as it is sent, or as `whole` has it (`reply_data`), then its
/// `reply`.
pub(crate) fn tee(response: Response, call: For, whole: Option<Whole>) -> Response {
    let (parts, body) = response.into_parts();
    let content_type = parts
        .headers
        .get(CONTENT_TYPE)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());
    let status = parts.status.as_u16();
    let tee = Tee {
        inner: body,
        state: match call {
            For::Call(call) => State::Call(call.answering(status)),
            For::Pending(p) => State::Pending(p, Vec::new()),
        },
        status,
        content_type,
        sent: 0,
        whole,
    };
    Response::from_parts(parts, Body::new(tee))
}

enum State {
    Call(Call),
    /// The session isn't known yet: the reply's bytes so far.
    Pending(Box<Pending>, Vec<u8>),
    /// Nothing to record: the open failed, or the reply is recorded.
    Done,
}

struct Tee {
    inner: Body,
    state: State,
    status: u16,
    content_type: Option<String>,
    /// Body bytes recorded.
    sent: u64,
    whole: Option<Whole>,
}

impl Tee {
    /// Once a pending open's session is known, records its call and the reply so far.
    fn settle(&mut self) {
        if let State::Pending(p, _) = &self.state
            && let Some(agent) = p.opened.get().cloned()
        {
            let State::Pending(p, buffered) = std::mem::replace(&mut self.state, State::Done)
            else {
                unreachable!("matched as Pending")
            };
            let mut call = Call::start(&agent, p.head, Some(&p.body)).answering(self.status);
            call.reply_data(&buffered);
            self.state = State::Call(call);
        }
    }

    fn data(&mut self, data: &[u8]) {
        let whole = self.whole.as_ref().and_then(Whole::take);
        let data = whole.as_deref().unwrap_or(data);
        self.sent += data.len() as u64;
        self.settle();
        match &mut self.state {
            State::Call(call) => call.reply_data(data),
            State::Pending(_, buffered) => buffered.extend_from_slice(data),
            State::Done => {}
        }
    }

    /// Records the `reply` once: afterwards the state is `Done`.
    fn end(&mut self, complete: bool) {
        self.settle();
        if let State::Call(call) = std::mem::replace(&mut self.state, State::Done) {
            call.reply(self.status, self.content_type.take(), self.sent, complete);
        }
    }
}

impl HttpBody for Tee {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let this = &mut *self;
        match Pin::new(&mut this.inner).poll_frame(cx) {
            Poll::Ready(Some(Ok(frame))) => {
                if let Some(data) = frame.data_ref() {
                    this.data(data);
                }
                Poll::Ready(Some(Ok(frame)))
            }
            Poll::Ready(Some(Err(e))) => {
                this.end(false);
                Poll::Ready(Some(Err(e)))
            }
            Poll::Ready(None) => {
                this.end(true);
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl Drop for Tee {
    fn drop(&mut self) {
        // A body that was already at its end (an empty one) is whole even if never polled.
        let whole = self.inner.is_end_stream();
        self.end(whole);
    }
}
