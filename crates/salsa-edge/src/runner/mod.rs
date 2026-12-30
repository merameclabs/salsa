//! `salsa agent-run` (Agents in the app): an agent run's runner. It holds the conversation with the run's
//! model and turns the model's tool calls into the agent surface's (`session_open`, `act`,
//! `observe`, `shell_run`, `fs_read`, `fs_write`, `wait_event`, `request_human`), which the edge runs as the run's
//! principal: policy, confirmations, the lease, kills and limits, and the session's recording,
//! apply to it as to any agent.
//!
//! - **What it reaches:** nothing but the edge. It is the supervisor's child, under the
//!   strictest profile ([`salsa_sandbox::contained`]): no network namespace's sockets, seccomp's
//!   tripwires on `socket` and `connect`, and no filesystem. Its requests to the provider go to the
//!   edge, which sends them through the dialer to the provider an admin set up, adding the key:
//!   the runner never holds it.
//! - **The protocol:** `salsa_ipc::runner`. It answers the edge's `Start` with requests, one at a
//!   time, then `Finished`, and exits; and exits too when the edge closes the channel (a stop).
//! - **The vendors:** one loop, [`anthropic`]'s (Claude's computer toolset on a desktop; shell
//!   and file tools on a terminal), whose conversation is in the Messages API's shape; and a
//!   [`Wire`] for each kind of provider, which carries its requests and answers: the Messages
//!   API's as they are, [`openai`]'s translated to the Responses API and back, [`gemini`]'s to the
//!   Interactions API and back. A new vendor is a file of its own, a member of `Wire` and of
//!   `salsa_control::providers::KINDS`.

pub(crate) mod anthropic;
pub(crate) mod cache;
pub(crate) mod gemini;
pub(crate) mod guide;
pub(crate) mod keys;
pub(crate) mod openai;
pub(crate) mod screens;
pub(crate) mod terminal;

use std::process::ExitCode;

use salsa_ipc::runner::{FromRunner, Head, Outcome, Start, ToRunner, parts};
use salsa_ipc::{Channel, IpcSocket};
use serde_json::{Map, Value};

/// The channel to the edge.
const CHANNEL_FD: i32 = 3;

/// `salsa agent-run`'s arguments.
#[derive(Debug, Clone)]
pub struct Options {
    /// The supervisor's pid.
    pub parent: u32,
    /// The run's id, for the log.
    pub run: String,
}

/// Runs the runner. `init_logging` sets up logging, once fd 3 is claimed.
pub fn main(options: Options, init_logging: impl FnOnce()) -> ExitCode {
    use salsa_ipc::inherit;
    let failed = |message: String| {
        eprintln!("salsa agent-run: {message}");
        ExitCode::FAILURE
    };
    if let Err(e) = inherit::start(options.parent, &[CHANNEL_FD]) {
        return failed(e);
    }
    let channel = match inherit::claim(&[CHANNEL_FD]) {
        Ok(mut fds) => fds.remove(0),
        Err(e) => return failed(format!("taking the inherited fd: {e}")),
    };
    init_logging();
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => return failed(format!("starting the runtime: {e}")),
    };
    // While this is the only thread, before anything the edge sends is read.
    let applied = match profile().and_then(|p| p.apply()) {
        Ok(applied) => applied,
        Err(e) => return failed(format!("the sandbox: {e}")),
    };
    applied.log(None);
    let run = options.run;
    let served = runtime.block_on(async move {
        let socket = IpcSocket::from_owned(channel).map_err(|e| e.to_string())?;
        serve(socket).await
    });
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::warn!(run, "runner ended: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The runner's sandbox: the adapter's, under its own name. It opens no file and no socket:
/// seccomp kills `socket` and `connect`, in new user and network namespaces.
pub fn profile() -> Result<salsa_sandbox::Profile, String> {
    salsa_sandbox::contained(salsa_sandbox::Process::Runner)
}

/// Serves the channel: the hellos, the edge's `Start`, the run, then `Finished`. `Ok` once the run
/// ended or the edge closed the channel.
pub async fn serve(socket: IpcSocket) -> Result<(), String> {
    socket
        .hello(Channel::Runner)
        .await
        .map_err(|e| format!("the hello: {e}"))?;
    let start = match socket.recv::<ToRunner>().await {
        Ok(Some(ToRunner::Start(start))) => start,
        Ok(Some(other)) => return Err(format!("the edge sent {other:?} before Start")),
        Ok(None) => return Ok(()),
        Err(e) => return Err(e.to_string()),
    };
    let mut link = Link::new(socket);
    let (outcome, text) = match run(&mut link, &start).await {
        Ok(ended) => ended,
        // The edge closed the channel: a stop. Nothing more to say.
        Err(Broken::Closed) => return Ok(()),
        Err(Broken::Failed(why)) => (Outcome::Failed, why),
    };
    link.socket
        .send(&FromRunner::Finished { outcome, text })
        .await
        .map_err(|e| e.to_string())
}

async fn run(link: &mut Link, start: &Start) -> Result<(Outcome, String), Broken> {
    match Wire::of(&start.kind) {
        Some(wire) if start.guide.is_some() => guide::run(link, start, wire).await,
        Some(wire) => anthropic::run(link, start, wire).await,
        None => Ok((
            Outcome::Failed,
            format!("this runner speaks no provider of kind {}", start.kind),
        )),
    }
}

/// How a run's requests reach its provider's API: the loop's Messages API requests as they are
/// (`anthropic`), or translated (`openai`: the Responses API; `gemini`: the Interactions API).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wire {
    Messages,
    Responses,
    Interactions,
}

impl Wire {
    /// The wire of a provider's kind, if this runner speaks it.
    pub(crate) fn of(kind: &str) -> Option<Self> {
        match kind {
            "anthropic" => Some(Self::Messages),
            "openai" => Some(Self::Responses),
            "gemini" => Some(Self::Interactions),
            _ => None,
        }
    }

    /// Sends the Messages API request `body` of the run `run` to the provider, at its wire's path
    /// and with no beta: its status and its answer as the Messages API's, or why none came. Every
    /// wire leaves the run's old screenshots out in batches ([`screens`]). The Messages API's own
    /// request first sends the screen of a call that didn't run after the turn's results, since
    /// the API takes no image in an errored result ([`screens::out_of_errors`]), and is then
    /// marked for the provider's prompt cache ([`cache::mark`]); the other vendors' are
    /// translated from the body as the loop wrote it, and OpenAI's names the run's cache.
    pub(crate) async fn ask(
        self,
        link: &mut Link,
        run: &str,
        mut body: Value,
    ) -> Result<Result<(u16, Value), String>, Broken> {
        match self {
            Self::Messages => {
                screens::out_of_errors(&mut body);
                screens::leave_old_out(&mut body);
                cache::mark(&mut body);
                link.ask(anthropic::PATH, &[], &body).await
            }
            Self::Responses => {
                let mut sent = match openai::request(&body) {
                    Ok(sent) => sent,
                    Err(why) => return Ok(Err(why)),
                };
                sent["prompt_cache_key"] = openai::cache_key(run).into();
                Ok(match link.ask(openai::PATH, &[], &sent).await? {
                    Ok((200, answer)) => openai::answer(&answer).map(|a| (200, a)),
                    other => other,
                })
            }
            Self::Interactions => {
                let sent = match gemini::request(&body) {
                    Ok(sent) => sent,
                    Err(why) => return Ok(Err(why)),
                };
                Ok(match link.ask(gemini::PATH, &[], &sent).await? {
                    Ok((200, answer)) => gemini::answer(&answer).map(|a| (200, a)),
                    other => other,
                })
            }
        }
    }
}

/// Why a request got no answer.
#[derive(Debug)]
pub(crate) enum Broken {
    /// The edge closed the channel.
    Closed,
    /// The channel broke, or the edge's answer wasn't one.
    Failed(String),
}

/// An image's media type, read from its base64: `image/jpeg` for a JPEG (an observation whose PNG
/// was over `max_bytes`), else `image/png`. Each vendor's request names it beside the bytes.
pub(crate) fn media_type(b64: &str) -> &'static str {
    salsa_ipc::frame::ImageFormat::of_base64(b64)
        .unwrap_or(salsa_ipc::frame::ImageFormat::Png)
        .media_type()
}

/// An agent-surface tool's result, as the runner reads it.
#[derive(Debug, Clone, Default)]
pub(crate) struct ToolOut {
    pub(crate) sc: Map<String, Value>,
    pub(crate) is_error: bool,
    /// The result's image, in base64: a PNG, or a JPEG ([`media_type`]).
    pub(crate) png: Option<String>,
    /// Its text items, joined by newlines.
    pub(crate) text: String,
}

impl ToolOut {
    pub(crate) fn of(result: &Value) -> Self {
        let mut out = Self {
            sc: result
                .get("structuredContent")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
            is_error: result.get("isError").and_then(Value::as_bool) == Some(true),
            ..Self::default()
        };
        let mut texts = Vec::new();
        for item in result
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            match item.get("type").and_then(Value::as_str) {
                Some("image") => {
                    if let Some(data) = item.get("data").and_then(Value::as_str) {
                        out.png = Some(data.to_owned());
                    }
                }
                Some("text") => {
                    if let Some(t) = item.get("text").and_then(Value::as_str) {
                        texts.push(t.to_owned());
                    }
                }
                _ => {}
            }
        }
        out.text = texts.join("\n");
        out
    }

    /// An error's code, or `""`.
    pub(crate) fn code(&self) -> &str {
        if !self.is_error {
            return "";
        }
        self.sc.get("code").and_then(Value::as_str).unwrap_or("")
    }

    /// An error's message, or `""`.
    pub(crate) fn message(&self) -> &str {
        self.sc.get("message").and_then(Value::as_str).unwrap_or("")
    }
}

/// Beside a kept conversation's `messages`: the ids of the model's calls that wait for a person's
/// confirmation, which haven't run ([`Link::hold`]).
pub(crate) const HELD: &str = "held";
/// The member the edge adds to a conversation a runner resumes from, true: the person declined
/// what [`HELD`] names after the restart.
pub(crate) const DECLINED: &str = "declined";

/// What a request got.
enum Answer {
    /// The edge's answer.
    Data(Vec<u8>),
    /// A tool call that another edge took the runner on during: it may or may not have run.
    Interrupted,
}

/// What a tool call cut by an edge's death answers, in the shape of the edge's refusals: the
/// model hears [`anthropic::INTERRUPTED`], as for each call of a turn a restart cut.
fn interrupted() -> Value {
    let message = anthropic::INTERRUPTED;
    serde_json::json!({
        "content": [{"type": "text", "text": message}],
        "structuredContent": {"code": "interrupted", "message": message, "retryable": false},
        "isError": true,
    })
}

/// The runner's end of the channel: one request at a time.
pub(crate) struct Link {
    socket: IpcSocket,
    next: u64,
    /// The handles a call found ended (`session_expired`) since the loop last asked: the session
    /// ended under the run, which opens it again.
    expired: Vec<String>,
    /// The conversation as [`Link::save`] kept it last.
    kept: Value,
}

impl Link {
    pub(crate) fn new(socket: IpcSocket) -> Self {
        Self {
            socket,
            next: 1,
            expired: Vec::new(),
            kept: Value::Null,
        }
    }

    /// Whether a call on `handle` found its session ended since the last ask: forgotten once
    /// asked.
    pub(crate) fn take_expired(&mut self, handle: &str) -> bool {
        let before = self.expired.len();
        self.expired.retain(|h| h != handle);
        self.expired.len() != before
    }

    /// Sends a request and reads its answer. When another edge takes the runner on meanwhile
    /// ([`ToRunner::Again`]), the request is sent to it again in full, under a new id, but for a
    /// tool call, which may have run: [`Answer::Interrupted`] for that one.
    async fn request(&mut self, head: Head, data: &[u8]) -> Result<Answer, Broken> {
        let broken = |e: salsa_ipc::IpcError| match e {
            salsa_ipc::IpcError::Closed => Broken::Closed,
            e => Broken::Failed(format!("the edge's channel: {e}")),
        };
        'sent: loop {
            let id = self.next;
            self.next += 1;
            let mut first = Some(head.clone());
            for (part, last) in parts(data) {
                self.socket
                    .send(&FromRunner::Part {
                        id,
                        head: first.take(),
                        data: part.to_vec(),
                        last,
                    })
                    .await
                    .map_err(broken)?;
            }
            let mut answer = Vec::new();
            loop {
                match self.socket.recv::<ToRunner>().await.map_err(broken)? {
                    Some(ToRunner::Part {
                        id: got,
                        data,
                        last,
                    }) if got == id => {
                        answer.extend_from_slice(&data);
                        if last {
                            return Ok(Answer::Data(answer));
                        }
                    }
                    Some(ToRunner::Again) => {
                        tracing::info!(request = id, "another edge answers the runner");
                        self.socket.send(&FromRunner::Again).await.map_err(broken)?;
                        if matches!(head, Head::Call { .. }) {
                            return Ok(Answer::Interrupted);
                        }
                        continue 'sent;
                    }
                    Some(other) => {
                        return Err(Broken::Failed(format!(
                            "the edge answered request {id} with {other:?}"
                        )));
                    }
                    None => return Err(Broken::Closed),
                }
            }
        }
    }

    /// [`Link::request`] of anything but a tool call, which another edge answers as this one.
    async fn ask_edge(&mut self, head: Head, data: &[u8]) -> Result<Vec<u8>, Broken> {
        match self.request(head, data).await? {
            Answer::Data(answer) => Ok(answer),
            Answer::Interrupted => Err(Broken::Failed(
                "a request other than a tool call was interrupted".into(),
            )),
        }
    }

    /// Calls the agent-surface tool `tool` with `args`.
    pub(crate) async fn call(&mut self, tool: &str, args: Value) -> Result<ToolOut, Broken> {
        let data = serde_json::to_vec(&args).map_err(|e| Broken::Failed(e.to_string()))?;
        let handle = args
            .get("handle")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let answer = self
            .request(
                Head::Call {
                    tool: tool.to_owned(),
                },
                &data,
            )
            .await?;
        let value: Value = match answer {
            Answer::Data(answer) => serde_json::from_slice(&answer)
                .map_err(|e| Broken::Failed(format!("the edge's answer to {tool}: {e}")))?,
            Answer::Interrupted => interrupted(),
        };
        let out = ToolOut::of(&value);
        if let Some(handle) = handle.filter(|h| !h.is_empty())
            && out.code() == "session_expired"
            && !self.expired.contains(&handle)
        {
            self.expired.push(handle);
        }
        Ok(out)
    }

    /// The person's messages the model hasn't had yet, oldest first: with `wait`, once at least
    /// one has come (the run waits for the person meanwhile).
    pub(crate) async fn hear(&mut self, wait: bool) -> Result<Vec<String>, Broken> {
        let answer = self.ask_edge(Head::Hear { wait }, &[]).await?;
        let value: Value = serde_json::from_slice(&answer)
            .map_err(|e| Broken::Failed(format!("the edge's answer to hear: {e}")))?;
        Ok(value
            .get("messages")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect())
    }

    /// An Ask's guide run's [`Link::hear`]: each message's words, and the
    /// picture of the screen the person sent with them, in base64.
    pub(crate) async fn heard(&mut self, wait: bool) -> Result<Vec<guide::Heard>, Broken> {
        let answer = self.ask_edge(Head::Hear { wait }, &[]).await?;
        let value: Value = serde_json::from_slice(&answer)
            .map_err(|e| Broken::Failed(format!("the edge's answer to hear: {e}")))?;
        Ok(value
            .get("messages")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|m| guide::Heard {
                text: m
                    .get("text")
                    .or(Some(m))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                picture: m.get("picture").and_then(Value::as_str).map(str::to_owned),
            })
            .collect())
    }

    /// Keeps `conversation` with the run, for a runner that resumes it.
    pub(crate) async fn save(&mut self, conversation: Value) -> Result<(), Broken> {
        self.kept = conversation;
        self.keep().await
    }

    async fn keep(&mut self) -> Result<(), Broken> {
        let data = serde_json::to_vec(&self.kept).map_err(|e| Broken::Failed(e.to_string()))?;
        self.ask_edge(Head::Save, &data).await.map(|_| ())
    }

    /// Keeps with the conversation that the model's calls `ids` wait for a person's confirmation
    /// ([`HELD`]): while that is kept, none of them has run. Taken away (no ids) before they are
    /// sent again, which may run them, so that a restart then finds nothing that says they didn't.
    pub(crate) async fn hold(&mut self, ids: &[&str]) -> Result<(), Broken> {
        let Some(kept) = self.kept.as_object_mut() else {
            return Ok(());
        };
        if ids.is_empty() {
            if kept.remove(HELD).is_none() {
                return Ok(());
            }
        } else {
            kept.insert(HELD.into(), ids.into());
        }
        self.keep().await
    }

    /// The conversation kept last, if one was.
    pub(crate) async fn load(&mut self) -> Result<Option<Value>, Broken> {
        let answer = self.ask_edge(Head::Load, &[]).await?;
        if answer.is_empty() {
            return Ok(None);
        }
        serde_json::from_slice(&answer)
            .map(Some)
            .map_err(|e| Broken::Failed(format!("the edge's saved conversation: {e}")))
    }

    /// The model's `wait_for`, held by the edge: its end, once there is something for the model.
    pub(crate) async fn wait(&mut self, args: &Value) -> Result<Map<String, Value>, Broken> {
        let data = serde_json::to_vec(args).map_err(|e| Broken::Failed(e.to_string()))?;
        let answer = self.ask_edge(Head::Wait, &data).await?;
        match serde_json::from_slice(&answer) {
            Ok(Value::Object(map)) => Ok(map),
            _ => Err(Broken::Failed(
                "the edge's answer to wait isn't an object".into(),
            )),
        }
    }

    /// The model's `use_skill`, answered by the edge: the text the model gets
    /// (the skill's instructions and inputs, or why it can't use it) and whether it is an error.
    pub(crate) async fn skill(&mut self, args: &Value) -> Result<(String, bool), Broken> {
        let data = serde_json::to_vec(args).map_err(|e| Broken::Failed(e.to_string()))?;
        let answer = self.ask_edge(Head::Skill, &data).await?;
        let value: Value = serde_json::from_slice(&answer)
            .map_err(|e| Broken::Failed(format!("the edge's answer to use_skill: {e}")))?;
        let text = value
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default();
        Ok((
            text.to_owned(),
            value.get("error") == Some(&Value::Bool(true)),
        ))
    }

    /// Sends `body` to the provider's `path`: its status and JSON body, or why none came.
    pub(crate) async fn ask(
        &mut self,
        path: &str,
        betas: &[&str],
        body: &Value,
    ) -> Result<Result<(u16, Value), String>, Broken> {
        let data = serde_json::to_vec(body).map_err(|e| Broken::Failed(e.to_string()))?;
        let answer = self
            .ask_edge(
                Head::Ask {
                    path: path.to_owned(),
                    betas: betas.iter().map(|b| (*b).to_owned()).collect(),
                },
                &data,
            )
            .await?;
        let value: Value = serde_json::from_slice(&answer)
            .map_err(|e| Broken::Failed(format!("the edge's answer from the provider: {e}")))?;
        if let Some(error) = value.get("error").and_then(Value::as_str) {
            return Ok(Err(error.to_owned()));
        }
        let status = value
            .get("status")
            .and_then(Value::as_u64)
            .and_then(|s| u16::try_from(s).ok())
            .ok_or_else(|| Broken::Failed("the provider's answer had no status".into()))?;
        Ok(Ok((
            status,
            value.get("body").cloned().unwrap_or(Value::Null),
        )))
    }
}

#[cfg(test)]
#[path = "again_tests.rs"]
mod again_tests;
