//! The tools: their arguments, through the REST validators; what they do, on agent sessions; and
//! their results and errors.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use salsa_control::policy::Action;
use salsa_ipc::{FsRead, FsWrite, JobRequest, JobResult, JobStatus, RunJob, WriteJob};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use super::confirm::{ActHold, Retry, Stop, gate, gate_act};
use super::once::{Begin, Flight, Key};
use super::state::Mode;
use crate::AppState;
use crate::agent::Agent;
use crate::api::{self, ApiError, Code, OpenRequest, detached};
use crate::desktop::{ActArgs, ObserveArgs};
use crate::policy::Asked;

/// The tools, in `api/mcp-tools.json`'s order.
pub(crate) const NAMES: [&str; 11] = [
    "session_open",
    "session_close",
    "shell_run",
    "shell_write",
    "fs_read",
    "fs_write",
    "wait_event",
    "observe",
    "act",
    // A person is asked to take over.
    "request_human",
    // An agent's marks on the watch.
    "annotate",
];

/// The runners' own tools: an agent run's runner calls them through the edge,
/// and no MCP client knows them. `message_person` messages a person in their chat.
pub(crate) const RUN_NAMES: [&str; 1] = ["message_person"];

/// The tool named `name`, as a static name: a model-visible one, an app-only one,
/// which only a UI client may call, or a runner's own ([`RUN_NAMES`]), which only a run may.
pub(crate) fn tool(name: &str) -> Option<&'static str> {
    NAMES
        .iter()
        .chain(super::apps::APP_NAMES.iter())
        .chain(RUN_NAMES.iter())
        .copied()
        .find(|n| *n == name)
}

/// Whether the tool takes a `handle` (every one but `session_open`).
pub(crate) fn has_handle(tool: &str) -> bool {
    tool != "session_open"
}

/// The absolute cap on a wait.
pub(crate) const MAX_WAIT: Duration = Duration::from_millis(25_000);

/// `request_human`'s `timeout_ms`: 10,000 to 3,600,000, 600,000 by default.
pub(crate) const MIN_REQUEST_MS: u64 = 10_000;
pub(crate) const MAX_REQUEST_MS: u64 = 3_600_000;
pub(crate) const DEFAULT_REQUEST_MS: u64 = 600_000;

/// `request_human`'s `kind`, MCP's and REST's alike.
pub(crate) fn request_kind(kind: &str) -> Result<salsa_proto::control::RequestKind, ApiError> {
    salsa_proto::control::RequestKind::parse(kind).ok_or_else(|| {
        ApiError::invalid(format!(
            "kind is {kind:?}; it must be captcha, 2fa, login, approval or other"
        ))
    })
}

/// `request_human`'s `reason` and `timeout_ms`, MCP's and REST's alike,
/// checked after its kind ([`request_kind`]): the reason, and the timeout or its default.
pub(crate) fn request_reason(
    reason: String,
    timeout_ms: Option<Value>,
) -> Result<(String, u64), ApiError> {
    if !(1..=salsa_proto::control::MAX_REQUEST_REASON_BYTES).contains(&reason.len())
        || reason.chars().any(char::is_control)
    {
        return Err(ApiError::invalid(
            "reason must be 1 to 500 bytes of text, without control characters",
        ));
    }
    let timeout_ms = match timeout_ms {
        None => DEFAULT_REQUEST_MS,
        Some(v) => match v.as_u64() {
            Some(ms) if (MIN_REQUEST_MS..=MAX_REQUEST_MS).contains(&ms) => ms,
            _ => {
                return Err(ApiError::invalid(format!(
                    "timeout_ms is {v}; it must be an integer from {MIN_REQUEST_MS} to {MAX_REQUEST_MS}"
                )));
            }
        },
    };
    Ok((reason, timeout_ms))
}

/// `wait_event`'s `timeout_ms`: 0 to 300,000, 10,000 by default.
const MAX_TIMEOUT_MS: u64 = 300_000;
const DEFAULT_TIMEOUT_MS: u64 = 10_000;

// ---------------------------------------------------------------------------------------------
// Arguments

/// A tool call's validated arguments.
#[derive(Debug)]
pub(crate) struct Call {
    pub(crate) handle: Option<String>,
    pub(crate) run_id: Option<String>,
    pub(crate) request: Request,
    /// The SHA-256 of the canonical arguments, in hex: what a decision records and an approval
    /// binds.
    pub(crate) args: String,
}

/// What a call asks for, with REST's defaults applied. Acting calls carry their execute-once
/// key.
pub(crate) enum Request {
    /// With `ephemeral`'s object, checked when the server's `max_ttl_s` is
    /// known.
    Open(OpenRequest, Option<Map<String, Value>>),
    Close,
    Run(api::Run, Key),
    /// A `shell_write` that writes, sends EOF or signals.
    Write(WriteJob, Key),
    /// A `shell_write` that writes nothing.
    Poll(WriteJob),
    /// `wait_event`'s window: its `yield_ms` is its `timeout_ms`.
    Wait(WriteJob),
    /// `wait_event` for an approval, up to `timeout_ms`.
    WaitApproval {
        id: String,
        timeout_ms: u64,
    },
    /// `wait_event` for the session's lease, up to `timeout_ms`.
    WaitLease {
        timeout_ms: u64,
    },
    Read(FsRead),
    FsWrite(FsWrite, Key),
    /// A desktop's screen: no lane and no execute-once.
    Observe(ObserveArgs),
    /// A desktop act.
    Act(ActArgs, Key),
    /// The agent's marks over a watched desktop: no lease, no lane and
    /// no execute-once.
    Annotate(crate::marks::AnnotateArgs),
    /// The live view's ticket, for the app's key.
    LiveViewTicket(salsa_control::ticket::Jwk),
    /// The embed's `lease{pause | take_over}`: `true` for `take_over`.
    EmbedLease {
        take_over: bool,
    },
    /// `request_human`.
    AskPerson {
        kind: salsa_proto::control::RequestKind,
        reason: String,
        timeout_ms: u64,
    },
    /// A run's `message_person`: a Salsa user's email (or one `[teams]
    /// other_recipients` allows), the words, and a link.
    Message {
        to: String,
        text: String,
        link: Option<String>,
    },
}

/// Never shows `cmd`, `env`, `chars` or file content.
impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Open(..) => "Open",
            Self::Close => "Close",
            Self::Run(..) => "Run",
            Self::Write(..) => "Write",
            Self::Poll(_) => "Poll",
            Self::Wait(_) => "Wait",
            Self::WaitApproval { .. } => "WaitApproval",
            Self::WaitLease { .. } => "WaitLease",
            Self::Read(_) => "Read",
            Self::FsWrite(..) => "FsWrite",
            Self::Observe(_) => "Observe",
            Self::Act(..) => "Act",
            Self::Annotate(_) => "Annotate",
            Self::LiveViewTicket(_) => "LiveViewTicket",
            Self::EmbedLease { .. } => "EmbedLease",
            Self::AskPerson { .. } => "AskPerson",
            Self::Message { .. } => "Message",
        })
    }
}

/// The arguments, with null members taken out: a null argument is an absent one.
struct Args(Map<String, Value>);

impl Args {
    fn string(&mut self, name: &str) -> Result<Option<String>, ApiError> {
        match self.0.remove(name) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s)),
            Some(_) => Err(ApiError::invalid(format!("{name} must be a string"))),
        }
    }

    fn required(&mut self, name: &str) -> Result<String, ApiError> {
        self.string(name)?
            .ok_or_else(|| ApiError::invalid(format!("{name} is required")))
    }

    /// An optional string that `valid` accepts, else `rule` is the message.
    fn checked(
        &mut self,
        name: &str,
        valid: fn(&str) -> bool,
        rule: &str,
    ) -> Result<Option<String>, ApiError> {
        let value = self.string(name)?;
        if let Some(v) = &value
            && !valid(v)
        {
            return Err(ApiError::invalid(format!("{name} {rule}")));
        }
        Ok(value)
    }

    /// `LANE` or `RUN/LANE`.
    fn run_id(&mut self) -> Result<Option<String>, ApiError> {
        self.checked(
            "run_id",
            crate::agent::valid_run_id,
            "must be LANE or RUN/LANE, each 1 to 64 characters of A-Z, a-z, 0-9, '.', '_', ':' and '-'",
        )
    }

    /// `step` and `call_id`, which only the execute-once key holds.
    fn step_and_call_id(&mut self) -> Result<(), ApiError> {
        self.checked(
            "step",
            valid_step,
            "must be \"E.F.S\": three decimal integers of at most 10 digits, without leading zeros",
        )?;
        self.checked(
            "call_id",
            |s| api::token(s, 128),
            "must be 1 to 128 characters of A-Z, a-z, 0-9, '.', '_', ':' and '-'",
        )?;
        Ok(())
    }

    /// Refuses whatever is left, unless it is among `allowed`.
    fn only(&self, tool: &str, allowed: &[&str]) -> Result<(), ApiError> {
        match self.0.keys().find(|k| !allowed.contains(&k.as_str())) {
            Some(k) => Err(ApiError::invalid(format!("{tool} has no argument {k:?}"))),
            None => Ok(()),
        }
    }

    /// The rest, as a REST request body.
    fn body(&self) -> Vec<u8> {
        serde_json::to_vec(&self.0).expect("a JSON map serializes")
    }
}

/// `^(0|[1-9][0-9]{0,9})\.(0|[1-9][0-9]{0,9})\.(0|[1-9][0-9]{0,9})$`
fn valid_step(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|p| {
            (1..=10).contains(&p.len())
                && p.bytes().all(|b| b.is_ascii_digit())
                && (p.len() == 1 || !p.starts_with('0'))
        })
}

/// `^ap-[0-9a-f]{24}$`: an approval's id.
pub(crate) fn valid_approval_id(id: &str) -> bool {
    salsa_control::is_id(id, "ap-")
}

/// Validates a call's arguments: the MCP-only ones, then REST's, then a job id's format. The
/// handle is looked up later.
pub(crate) fn parse(tool: &'static str, arguments: Map<String, Value>) -> Result<Call, ApiError> {
    let key = Key::new(tool, &arguments);
    let hash = key.args_hex();
    let mut args = Args(
        arguments
            .into_iter()
            .filter(|(_, v)| !v.is_null())
            .collect(),
    );
    let handle = if has_handle(tool) {
        Some(args.required("handle")?)
    } else {
        None
    };
    // Each tool's MCP-only arguments, then REST's validator on the rest.
    let (run_id, request) = match tool {
        "session_open" => {
            let run_id = args.run_id()?;
            if !args.0.contains_key("open_key") {
                return Err(ApiError::invalid(
                    "open_key is required, so that a retry gets the same session",
                ));
            }
            // `target` or `ephemeral`, exactly one. REST's body has no
            // `ephemeral`: its sandboxes are registered first.
            let ephemeral = match (args.0.contains_key("target"), args.0.remove("ephemeral")) {
                (true, Some(_)) => {
                    return Err(ApiError::invalid("give target or ephemeral, not both"));
                }
                // Neither: refused with the names of the targets the caller may open.
                (false, None) => {
                    args.0.insert("target".into(), Value::String(String::new()));
                    None
                }
                (true, None) => None,
                (false, Some(Value::Object(e))) => {
                    // The sandbox's name stands in until it is registered.
                    args.0.insert("target".into(), Value::String(String::new()));
                    Some(e)
                }
                (false, Some(_)) => return Err(ApiError::invalid("ephemeral must be an object")),
            };
            (
                run_id,
                Request::Open(api::open_request(&args.body())?, ephemeral),
            )
        }
        "session_close" => {
            let run_id = args.run_id()?;
            args.only(tool, &[])?;
            (run_id, Request::Close)
        }
        "shell_run" => {
            let run_id = args.run_id()?;
            args.step_and_call_id()?;
            (run_id, Request::Run(api::run_request(&args.body())?, key))
        }
        "shell_write" => {
            let job = args.required("job")?;
            let run_id = args.run_id()?;
            args.step_and_call_id()?;
            let write = api::write_request(&job, &args.body())?;
            if write.acts() {
                (run_id, Request::Write(write, key))
            } else {
                (run_id, Request::Poll(write))
            }
        }
        "fs_read" => {
            let run_id = args.run_id()?;
            args.0
                .entry("limit")
                .or_insert(json!(api::MODEL_READ_LIMIT));
            (run_id, Request::Read(api::fs_read_request(&args.body())?))
        }
        "fs_write" => {
            let run_id = args.run_id()?;
            args.step_and_call_id()?;
            (
                run_id,
                Request::FsWrite(api::fs_write_request(&args.body())?, key),
            )
        }
        "wait_event" => {
            let job = args.string("job")?;
            let approval = args.checked(
                "approval_id",
                valid_approval_id,
                "must be ap- and 24 lowercase hex characters",
            )?;
            let run_id = args.run_id()?;
            let timeout_ms = match args.0.remove("timeout_ms") {
                None => DEFAULT_TIMEOUT_MS,
                Some(v) => match v.as_u64() {
                    Some(ms) if ms <= MAX_TIMEOUT_MS => ms,
                    _ => {
                        return Err(ApiError::invalid(format!(
                            "timeout_ms is {v}; it must be an integer from 0 to {MAX_TIMEOUT_MS}"
                        )));
                    }
                },
            };
            match (job, approval) {
                (Some(job), None) => {
                    args.only(tool, &["offset", "max_output_tokens", "view"])?;
                    let mut poll = api::write_request(&job, &args.body())?;
                    poll.yield_ms = timeout_ms;
                    (run_id, Request::Wait(poll))
                }
                (None, Some(id)) => {
                    args.only(tool, &[])?;
                    (run_id, Request::WaitApproval { id, timeout_ms })
                }
                // Neither: the lease's form.
                (None, None) => {
                    args.only(tool, &[])?;
                    (run_id, Request::WaitLease { timeout_ms })
                }
                (Some(_), Some(_)) => {
                    return Err(ApiError::invalid(
                        "wait_event takes at most one of job and approval_id",
                    ));
                }
            }
        }
        "observe" => {
            let run_id = args.run_id()?;
            (
                run_id,
                Request::Observe(crate::desktop::observe_request(&args.body())?),
            )
        }
        "act" => {
            let run_id = args.run_id()?;
            args.step_and_call_id()?;
            (
                run_id,
                Request::Act(crate::desktop::act_request(&args.body())?, key),
            )
        }
        "annotate" => {
            let run_id = args.run_id()?;
            (
                run_id,
                Request::Annotate(crate::marks::annotate_request(&args.body())?),
            )
        }
        "live_view_ticket" => {
            let run_id = args.run_id()?;
            let jwk = args
                .0
                .remove("jwk")
                .as_ref()
                .and_then(salsa_control::ticket::Jwk::from_value)
                .ok_or_else(|| {
                    ApiError::invalid(
                        "jwk must be a P-256 public key: exactly kty EC, crv P-256, and x and y of 32 bytes each",
                    )
                })?;
            args.only(tool, &[])?;
            (run_id, Request::LiveViewTicket(jwk))
        }
        "lease" => {
            let op = args.required("op")?;
            let run_id = args.run_id()?;
            args.only(tool, &[])?;
            let take_over = match op.as_str() {
                "pause" => false,
                "take_over" => true,
                _ => {
                    return Err(ApiError::invalid(format!(
                        "op is {op:?}; it must be pause or take_over"
                    )));
                }
            };
            (run_id, Request::EmbedLease { take_over })
        }
        "request_human" => {
            let run_id = args.run_id()?;
            let kind = request_kind(&args.required("kind")?)?;
            let reason = args.required("reason")?;
            let (reason, timeout_ms) = request_reason(reason, args.0.remove("timeout_ms"))?;
            args.only(tool, &[])?;
            (
                run_id,
                Request::AskPerson {
                    kind,
                    reason,
                    timeout_ms,
                },
            )
        }
        "message_person" => {
            let run_id = args.run_id()?;
            let to = args.required("to")?;
            if !(3..=320).contains(&to.len())
                || !to.contains('@')
                || to.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err(ApiError::invalid(
                    "to must be the person's email: 3 to 320 characters with an @",
                ));
            }
            let text = args.required("text")?;
            let max = crate::chat::MAX_MESSAGE;
            if !(1..=max).contains(&text.chars().count())
                || text
                    .chars()
                    .any(|c| c.is_control() && c != '\n' && c != '\t')
                || text.trim().is_empty()
            {
                return Err(ApiError::invalid(format!(
                    "text must be 1 to {max} characters of text: line breaks and tabs, no other control characters"
                )));
            }
            let link = args.string("link")?;
            if let Some(link) = &link {
                let https = url::Url::parse(link).is_ok_and(|u| {
                    u.scheme() == "https" && u.host().is_some() && u.username().is_empty()
                });
                if !https || link.len() > crate::chat::MAX_LINK {
                    return Err(ApiError::invalid(format!(
                        "link must be an https URL of at most {} bytes",
                        crate::chat::MAX_LINK
                    )));
                }
            }
            args.only(tool, &[])?;
            (run_id, Request::Message { to, text, link })
        }
        _ => unreachable!("an unknown tool: {tool}"),
    };
    Ok(Call {
        handle,
        run_id,
        request,
        args: hash,
    })
}

// ---------------------------------------------------------------------------------------------
// Calls

/// What a call in progress has got to, for progress notifications and the cancellation log.
#[derive(Debug, Default)]
pub(crate) struct Track {
    pub(crate) tool: &'static str,
    pub(crate) handle: Option<String>,
    pub(crate) run_id: Option<String>,
    /// Its job, and the job's latest status.
    pub(crate) job: Option<(String, String)>,
    /// Whether its action began.
    pub(crate) acted: bool,
    /// The approval it waits for.
    pub(crate) waiting: Option<String>,
    /// Whether it ended: answered or failed.
    pub(crate) ended: bool,
}

pub(crate) type Tracker = Arc<Mutex<Track>>;

pub(crate) fn track(tracker: &Tracker) -> std::sync::MutexGuard<'_, Track> {
    tracker.lock().unwrap_or_else(|e| e.into_inner())
}

/// Logs `mcp call cancelled` for a call whose client went before it ended.
pub(crate) struct CancelLog(pub(crate) Tracker);

impl Drop for CancelLog {
    fn drop(&mut self) {
        let t = track(&self.0);
        if !t.ended {
            tracing::info!(
                tool = t.tool,
                handle = t.handle.as_deref().unwrap_or(""),
                run_id = t.run_id.as_deref().unwrap_or(""),
                job = t.job.as_ref().map_or("", |(j, _)| j.as_str()),
                acted = t.acted,
                "mcp call cancelled"
            );
        }
    }
}

/// A call's context.
pub(crate) struct Ctx {
    pub(crate) state: AppState,
    /// Who the call acts for: its sessions are the only ones it finds.
    pub(crate) principal: salsa_control::Principal,
    /// Its wait cap: [`MAX_WAIT`], or less for a configured client.
    pub(crate) cap: Duration,
    pub(crate) tracker: Tracker,
    /// A recorded `session_open`'s slot for the session it opens.
    pub(crate) opened: Option<crate::calls::Opened>,
    /// The call's number in its session's recording, when it is recorded.
    pub(crate) call: Option<u64>,
    /// The elicitation its client declared, and its MRTR retry's parameters.
    pub(crate) elicit: Option<Mode>,
    pub(crate) retry: Retry,
    /// Where a live view's browser reaches the edge.
    pub(crate) authority: String,
    /// Whether the call is taken from its agent's calls a minute (`[limits] calls_per_minute`):
    /// every call but a waiting run's check, which Salsa makes and `[limits] run_checks_per_s`
    /// holds.
    pub(crate) metered: bool,
}

impl Ctx {
    /// Waits until `until` while approval `id` is pending, its progress `waiting for confirmation`
    /// meanwhile: the approval, or `None` once it is forgotten.
    pub(crate) async fn wait_for_approval(
        &self,
        id: &str,
        until: tokio::time::Instant,
    ) -> Option<crate::approvals::Approval> {
        track(&self.tracker).waiting = Some(id.to_owned());
        let approval = self.state.approvals.wait(id, until).await;
        track(&self.tracker).waiting = None;
        approval
    }
}

/// A call's answer: a result, an `input_required` result's members, or a JSON-RPC error -32602.
#[derive(Debug)]
pub(crate) enum Reply {
    Complete(Value),
    InputRequired(Map<String, Value>),
    Invalid(String),
}

/// Runs a validated call: its result, its tool error, or its hold. A killed agent's call is
/// `agent_killed` before anything else, and one in flight when the kill lands ends with that
/// refusal. A connector token's call of a tool outside its tools is
/// `forbidden` before its arguments are read.
///
/// Every tool's future is in this one, tens of KiB in a debug build, and so in each future that
/// awaits a call, with a slot of the stack for each await of one: a run's wait checks with a
/// call from under five async fns that each held it, and those frames took a resumed run past a
/// tokio worker's 2 MiB stack. On the heap, a call
/// costs its callers a pointer.
pub(crate) async fn call(ctx: &Ctx, tool: &'static str, arguments: Map<String, Value>) -> Reply {
    track(&ctx.tracker).tool = tool;
    let reply = Box::pin(crate::kills::admit_as(
        &ctx.state,
        ctx.principal.id(),
        ctx.metered,
        unkilled(ctx, tool, arguments),
        |e| Reply::Complete(error(&e)),
    ))
    .await;
    track(&ctx.tracker).ended = true;
    reply
}

/// [`call`] once the kill check passed.
async fn unkilled(ctx: &Ctx, tool: &'static str, arguments: Map<String, Value>) -> Reply {
    let outcome = if !ctx.principal.may_call(tool) {
        Err(Stop::Api(ApiError::new(
            Code::Forbidden,
            format!("this connector token may not call {tool}"),
        )))
    } else {
        match parse(tool, arguments) {
            Ok(call) => run(ctx, tool, call).await,
            Err(e) => Err(Stop::Api(e)),
        }
    };
    match outcome {
        Ok(mut sc) => {
            said_resumed(ctx, &mut sc);
            Reply::Complete(result(tool, sc))
        }
        Err(Stop::Api(e)) => Reply::Complete(error(&e)),
        Err(Stop::ApprovalRequired { message, approval }) => {
            let mut e = error(&ApiError::new(Code::ApprovalRequired, message));
            e["structuredContent"]["approval"] = approval;
            Reply::Complete(e)
        }
        Err(Stop::Stale(sc)) => Reply::Complete(stale_result(sc)),
        Err(Stop::Input(fields)) => Reply::InputRequired(fields),
        Err(Stop::Rpc(message)) => Reply::Invalid(message),
    }
}

/// The first successful result after a session resumed ends with `"resumed": true`, and its
/// line with ` resumed=true`: the session is the one the call named, or
/// the one it opened.
fn said_resumed(ctx: &Ctx, sc: &mut Sc) {
    let (handle, run_id) = {
        let t = track(&ctx.tracker);
        (t.handle.clone(), t.run_id.clone())
    };
    let Some(handle) =
        handle.or_else(|| sc.get("handle").and_then(Value::as_str).map(str::to_owned))
    else {
        return;
    };
    let run = crate::agent::run_of(run_id.as_deref());
    if ctx
        .state
        .agents
        .get(&ctx.principal, run, &handle)
        .is_some_and(|agent| agent.take_resumed())
    {
        sc.insert("resumed".into(), true.into());
    }
}

/// `structuredContent` as an object.
type Sc = Map<String, Value>;

fn object(value: Value) -> Sc {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

async fn run(ctx: &Ctx, tool: &'static str, call: Call) -> Result<Sc, Stop> {
    let Call {
        handle,
        run_id,
        request,
        args,
    } = call;
    {
        let mut t = track(&ctx.tracker);
        t.handle.clone_from(&handle);
        t.run_id.clone_from(&run_id);
    }
    // The cap on hosted MCP clients and connector tokens:
    // after the arguments validate, and before anything runs or is remembered.
    if let Request::Run(run, _) = &request
        && run.sudo_secret_ref.is_some()
        && ctx.principal.hosted()
    {
        return Err(ApiError::new(
            Code::Forbidden,
            "sudo_secret_ref isn't available to hosted MCP clients",
        )
        .into());
    }
    // So is type_secret (agent-surface §2's caps).
    if let Request::Act(act, _) = &request
        && act.actions.iter().any(crate::desktop::Action::types_secret)
        && ctx.principal.hosted()
    {
        return Err(ApiError::new(
            Code::Forbidden,
            "type_secret isn't available to hosted MCP clients",
        )
        .into());
    }
    let state = &ctx.state;
    // The call's run: the session it finds is the principal's in this run.
    let run = crate::agent::run_of(run_id.as_deref());
    if let Request::Open(mut open, ephemeral) = request {
        // An ephemeral sandbox: registered for this session, unless the
        // call is a retry of its open.
        let ephemeral = match ephemeral {
            // No target either: the names of those the caller may open.
            None if open.target.is_empty() => {
                let yours = api::targets_named(state, &ctx.principal).await?;
                return Err(ApiError::invalid(format!("give target or ephemeral. {yours}")).into());
            }
            None => None,
            Some(body) => {
                let e = Box::pin(crate::sandboxes::ephemeral(
                    state,
                    &ctx.principal,
                    run,
                    &open,
                    body,
                ))
                .await?;
                open.target = e.target.clone();
                Some(e)
            }
        };
        let opened = async {
            // The target, then the decision, then the open. A reuse of a
            // session a person has taken over is refused before the decision.
            let target = api::agent_target(state, &ctx.principal, &open).await?;
            api::reuse_admitted(state, &ctx.principal, run, open.open_key.as_deref())?;
            let place =
                api::open_place(state, &ctx.principal, run, open.open_key.as_deref()).await?;
            gate(ctx, &Asked::open(&open.target, args, run)).await?;
            Ok::<_, Stop>(
                api::open_session(state, &ctx.principal, run, &target, open, place, ctx.cap)
                    .await?,
            )
        }
        .await;
        let (agent, created, seen) = match (opened, &ephemeral) {
            (Ok(opened), _) => opened,
            // A new sandbox whose open failed goes (session_ended), and the call fails with the
            // open's error; an ssh login it refused says what its sshd must trust.
            (Err(refusal), Some(e)) => {
                return Err(Box::pin(crate::sandboxes::open_failed(state, e, refusal)).await);
            }
            (Err(refusal), None) => return Err(refusal),
        };
        if let Some(e) = &ephemeral {
            state.agents.mark_ephemeral(&agent.handle, e);
        }
        if let Some(opened) = &ctx.opened {
            let _ = opened.set(agent.clone());
        }
        let mut sc = object(api::session_json(&agent));
        // Its expiry, after its target.
        if let Some(e) = &ephemeral
            && let Some(i) = sc.keys().position(|k| k == "target")
        {
            let expires_at = json!(salsa_control::store::rfc3339(e.expires_at));
            sc.shift_insert(i + 1, "expires_at".into(), expires_at);
        }
        sc.insert("created".into(), Value::Bool(created));
        sc.insert("run_id".into(), json!(run_id));
        // A desktop's open returns the screen.
        if let Some(seen) = &seen {
            agent.mcp.saw(run_id.as_deref(), seen.base());
            if let Some(look) = seen.look() {
                agent.mcp.looked(run_id.as_deref(), look);
            }
        }
        sc.insert("step".into(), agent.mcp.step(run_id.as_deref()).into());
        if let Some(seen) = seen {
            sc.insert("observation".into(), seen.json(false));
            with_image(&mut sc, &seen);
        }
        return Ok(sc);
    }
    let handle = handle.unwrap_or_default();
    if let Request::Close = request {
        // The lease, after the session.
        api::agent(state, &ctx.principal, run, &handle)?
            .lease
            .admit(false)?;
        if !state.agents.close(&ctx.principal, run, &handle, ctx.call) {
            return Err(state.agents.gone(&ctx.principal, &handle).into());
        }
        Box::pin(crate::sandboxes::session_closed(state, &handle)).await;
        return Ok(object(json!({"handle": handle, "closed": true})));
    }
    // Every tool but session_close resumes a suspended session first, and holds it connected
    // until the call ends. A wait for a person to hand it back leaves it suspended until then
    // (`Session::wait_lease`), as they may be signed in to its desktop themselves.
    let waits = match &request {
        Request::WaitLease { .. } => {
            let agent = api::agent(state, &ctx.principal, run, &handle)?;
            (agent.suspended() && agent.lease.admit(true).is_err()).then_some(agent)
        }
        _ => None,
    };
    let (agent, _live) = match waits {
        Some(agent) => (agent, None),
        None => {
            let (agent, live) = api::live_agent(state, &ctx.principal, run, &handle).await?;
            (agent, Some(live))
        }
    };
    // The live view's tools: after the session; the lease never
    // refuses them, no policy decides them, and nothing is remembered.
    match request {
        Request::LiveViewTicket(jwk) => return Ok(live_view_ticket(ctx, &agent, &jwk)),
        Request::EmbedLease { take_over } => {
            // Only Salsa's page ends a pause: on a session no page shows, one
            // would never end.
            if !crate::agents_api::has_page(&ctx.principal) {
                return Err(ApiError::new(
                    Code::PreconditionFailed,
                    format!(
                        "session {} can't be paused or taken over from a live view: it is a service principal's, which Salsa's page doesn't show, so no one could hand it back",
                        agent.handle
                    ),
                )
                .into());
            }
            let view = agent.lease.stop_agent(ctx.principal.id()).await;
            tracing::info!(
                handle = %agent.handle,
                op = if take_over { "take_over" } else { "pause" },
                state = view.state.as_str(),
                "the live view's lease"
            );
            return Ok(object(json!({
                "handle": agent.handle,
                "lease": view.json(),
                "watch_url": watch_url(ctx, &agent),
            })));
        }
        // Any kind of session; while a person holds the lease, a person is
        // already there. No step, no memory and no policy: an open request makes a retry
        // idempotent.
        Request::AskPerson {
            kind,
            reason,
            timeout_ms,
        } => {
            let asked = agent
                .lease
                .request(ctx.principal.id(), kind, &reason, timeout_ms)
                .await?;
            return Ok(object(json!({
                "handle": agent.handle,
                "request": asked.request.json(),
                "created": asked.created,
                "lease": asked.view.json(),
                "run_id": run_id,
                "step": agent.mcp.step(run_id.as_deref()),
            })));
        }
        // A desktop's, while anyone holds the lease (a person who took
        // over is who the agent points for). No step, no lane and no memory: the decision, then
        // the marks, which go to the session's watchers.
        // Boxed, as an act is: every call's future would be as large.
        Request::Annotate(annotate) => {
            return Box::pin(annotate_call(ctx, tool, &agent, args, run_id, annotate)).await;
        }
        // On any kind of session, the session's target the policy's resource.
        // Who it goes to first (no one is asked to confirm a message that can't go), then the
        // decision (the built-in holds it for the run's person), then the message. No lane and
        // no execute-once: a confirmed approval is used once, so a call sent again is held again.
        Request::Message { to, text, link } => {
            agent.lease.admit(false)?;
            let recipient = crate::chat::recipient(state, &to).await?;
            gate(
                ctx,
                &Asked::new(tool, &agent, args).message(&to, &text, link.as_deref()),
            )
            .await?;
            let owner = match &ctx.principal {
                salsa_control::Principal::Run(r) => r.user.clone(),
                other => other.id().to_owned(),
            };
            crate::chat::message(
                state,
                &owner,
                ctx.principal.id(),
                &recipient,
                &text,
                link.as_deref(),
            )
            .await?;
            return Ok(object(json!({
                "handle": agent.handle,
                "to": to,
                "chat": recipient.chat().as_str(),
                "sent": true,
                "run_id": run_id,
                "step": agent.mcp.step(run_id.as_deref()),
            })));
        }
        _ => {}
    }
    // The session's kind, before the memory or the policy.
    match &request {
        Request::Observe(_) | Request::Act(..) => drop(api::desk_of(&agent)?),
        Request::WaitApproval { .. } | Request::WaitLease { .. } => {}
        _ => api::shell_session(&agent)?,
    }
    // The lease, then the step, before anything is remembered, decided or sent:
    // wait_event without a job is never refused.
    let key = match &request {
        Request::Run(_, key)
        | Request::Write(_, key)
        | Request::FsWrite(_, key)
        | Request::Act(_, key) => Some(key),
        _ => None,
    };
    if !matches!(
        request,
        Request::WaitApproval { .. } | Request::WaitLease { .. }
    ) {
        agent.lease.admit(key.is_some())?;
    }
    if let Some(key) = key {
        agent.lease.check_step(key.step.as_deref())?;
    }
    // An act on what the session showed before it resumed: another connection's screen, which
    // nothing may reach.
    if matches!(request, Request::Act(..)) && agent.mcp.observed_before_resume(run_id.as_deref()) {
        return Err(ApiError::new(
            Code::StaleObservation,
            format!(
                "session {} resumed since that observation: observe, then act",
                agent.handle
            ),
        )
        .into());
    }
    // A job's owner, run and target, before a lane, the memory or the adapter.
    if let Request::Write(WriteJob { job, .. }, _)
    | Request::Poll(WriteJob { job, .. })
    | Request::Wait(WriteJob { job, .. }) = &request
    {
        api::check_job(state, &agent, job).await?;
    }
    agent.touch();
    let session = Session {
        ctx,
        agent: &agent,
        run_id: run_id.as_deref(),
    };
    let asked = Asked::new(tool, &agent, args);
    match request {
        Request::Run(run, key) => session.shell_run(tool, key, asked.run(&run), run).await,
        Request::Write(write, key) => {
            let asked = asked.write(&write);
            session.shell_write(tool, key, asked, write).await
        }
        Request::Poll(poll) => {
            let result = session.poll(poll).await?;
            Ok(session.job_sc(&result, Some(false)))
        }
        Request::Wait(poll) => {
            let result = session.poll(poll).await?;
            let event = if matches!(result.status, JobStatus::Exited | JobStatus::Lost) {
                "job_ended"
            } else {
                "timeout"
            };
            let mut sc = session.job_sc(&result, None);
            sc.insert("event".into(), event.into());
            Ok(sc)
        }
        Request::WaitApproval { id, timeout_ms } => session.wait_approval(&id, timeout_ms).await,
        Request::WaitLease { timeout_ms } => session.wait_lease(timeout_ms).await,
        Request::Read(read) => {
            // No memory and no lane: the decision, then the read.
            gate(ctx, &asked.file(Action::FileRead, &read.path)).await?;
            let mut sc = object(api::read_file(&agent, read).await?);
            session.add(&mut sc);
            Ok(sc)
        }
        Request::FsWrite(write, key) => {
            let asked = asked.write_file(&write);
            session.fs_write(tool, key, asked, write).await
        }
        Request::Observe(observe) => {
            // No memory and no lane: the decision, then the observation.
            let desk = api::desk_of(&agent)?;
            gate(ctx, &asked.observe()).await?;
            let seen = desk.observe(&observe, ctx.cap).await?;
            let mut sc = object(seen.json(false));
            session.saw(&mut sc, &seen);
            Ok(sc)
        }
        // Boxed: an act's future is the largest, and every call's would be as large.
        Request::Act(act, key) => Box::pin(session.act(tool, key, asked, act)).await,
        Request::Open(..)
        | Request::Close
        | Request::LiveViewTicket(_)
        | Request::EmbedLease { .. }
        | Request::AskPerson { .. }
        | Request::Annotate(_)
        | Request::Message { .. } => unreachable!("{tool} is answered above"),
    }
}

/// `annotate` on `agent`'s desktop: its marks placed on the screen, the decision, then the marks.
async fn annotate_call(
    ctx: &Ctx,
    tool: &'static str,
    agent: &Arc<Agent>,
    args: String,
    run_id: Option<String>,
    annotate: crate::marks::AnnotateArgs,
) -> Result<Sc, Stop> {
    let desk = api::desk_of(agent)?;
    let placed = crate::marks::placed(&desk, &annotate)?;
    gate(ctx, &Asked::new(tool, agent, args).annotate(&placed)).await?;
    agent.touch();
    let mut sc = object(crate::marks::put(agent, placed, ctx.principal.id(), ctx.call).await);
    sc.insert("run_id".into(), json!(run_id));
    sc.insert("step".into(), agent.mcp.step(run_id.as_deref()).into());
    Ok(sc)
}

/// Salsa's page for the session, at the live view's AUTHORITY: a desktop's
/// watching tab in the app (`/app/sessions/HANDLE?kind=desktop`, the Inbox's Watch link), or the
/// app's Inbox for an ssh session, which lists it with who is in control, its request, and Pause
/// and Hand back. None for a session no page shows (a service
/// principal's): the view then offers no Pause and no Take over.
fn watch_url(ctx: &Ctx, agent: &Agent) -> Option<String> {
    crate::agents_api::has_page(&ctx.principal).then(|| {
        let scheme = ctx.state.http_scheme();
        if agent.is_desktop() {
            format!(
                "{scheme}://{}/app/sessions/{}?kind=desktop",
                ctx.authority, agent.handle
            )
        } else {
            format!("{scheme}://{}/app/inbox", ctx.authority)
        }
    })
}

/// `live_view_ticket`: on a desktop, a view ticket of the calling
/// principal's, bound to `jwk`, and where to use it; on an ssh session, nothing to use.
fn live_view_ticket(ctx: &Ctx, agent: &Agent, jwk: &salsa_control::ticket::Jwk) -> Sc {
    let watch_url = watch_url(ctx, agent);
    if !agent.is_desktop() {
        return object(json!({
            "handle": agent.handle, "kind": agent.kind, "ticket": null, "url": null,
            "edge": null, "expires_at": null, "watch_url": watch_url,
        }));
    }
    let tickets = &ctx.state.tickets;
    let minted = tickets.mint(
        &ctx.principal,
        &salsa_control::ticket::Attachment::View {
            session: agent.handle.clone(),
        },
        jwk,
    );
    tracing::info!(
        principal = ctx.principal.id(),
        handle = %agent.handle,
        jti = %minted.jti,
        jkt = %minted.jkt,
        "live view ticket issued"
    );
    object(json!({
        "handle": agent.handle,
        "kind": agent.kind,
        "ticket": minted.ticket.to_string(),
        "url": format!("{}://{}/swp/live", ctx.state.ws_scheme(), ctx.authority),
        "edge": tickets.edge(),
        "expires_at": salsa_control::store::rfc3339(minted.expires_at),
        "watch_url": watch_url,
    }))
}

/// A call begun: its flight, what it holds, and the approval it runs under with its decision.
type Begun<P> = (
    Flight,
    P,
    Option<(crate::approvals::Approval, crate::policy::Decided)>,
);

/// A call on an open session.
struct Session<'a> {
    ctx: &'a Ctx,
    agent: &'a Arc<Agent>,
    run_id: Option<&'a str>,
}

impl Session<'_> {
    /// Adds `handle`, `run_id` and the lane's current `step` to a result.
    fn add(&self, sc: &mut Sc) {
        sc.insert("handle".into(), self.agent.handle.clone().into());
        sc.insert("run_id".into(), json!(self.run_id));
        sc.insert("step".into(), self.agent.mcp.step(self.run_id).into());
    }

    /// A job result's `structuredContent`, with `replayed` when it is given.
    fn job_sc(&self, result: &JobResult, replayed: Option<bool>) -> Sc {
        self.note(result);
        let mut sc = object(api::result_json(result));
        if let Some(replayed) = replayed {
            sc.insert("replayed".into(), replayed.into());
        }
        self.add(&mut sc);
        sc
    }

    fn note(&self, result: &JobResult) {
        track(&self.ctx.tracker).job =
            Some((result.job.clone(), result.status.as_str().to_owned()));
    }

    fn capped(&self, mut poll: WriteJob) -> WriteJob {
        poll.yield_ms = poll.yield_ms.min(self.ctx.cap.as_millis() as u64);
        poll
    }

    /// A poll: reads the job's window, waiting up to its `yield_ms`, capped, for the job to end.
    async fn poll(&self, poll: WriteJob) -> Result<JobResult, ApiError> {
        let result = self
            .agent
            .call(JobRequest::Write(self.capped(poll)))
            .await?;
        crate::kills::job_answer(&self.ctx.state, &self.agent.principal, result).await
    }

    /// A replay's result: the earlier call's, with `replayed` and the lane's current step.
    fn replay(&self, tool: &str, earlier: Value) -> Sc {
        let mut sc = object(earlier);
        let job = sc.get("job").and_then(Value::as_str).map(str::to_owned);
        if let (Some(job), Some(status)) = (&job, sc.get("status").and_then(Value::as_str)) {
            track(&self.ctx.tracker).job = Some((job.clone(), status.to_owned()));
        }
        tracing::info!(
            tool,
            handle = %self.agent.handle,
            run_id = self.run_id.unwrap_or(""),
            job = job.as_deref().unwrap_or(""),
            "mcp call replayed"
        );
        sc.insert("replayed".into(), true.into());
        self.add(&mut sc);
        sc
    }

    /// Begins an acting call: the earlier call's result to replay (`Err`), or its flight once it
    /// is decided (after the memory, so a replay decides nothing) and holds the lane,
    /// unless salsa serve is shutting down first. Counts the action. A held call's flight ends
    /// without `keep`: never remembered, so its retry decides again. `hold` takes what the call
    /// holds, such as a run's place in the agent's jobs budget: after the memory, so a replay
    /// costs nothing, and before the decision.
    async fn begin<P>(
        &self,
        tool: &str,
        key: Key,
        asked: &Asked,
        hold: impl FnOnce() -> Result<P, ApiError>,
    ) -> Result<Result<(Flight, P), Sc>, Stop> {
        Ok(self
            .begin_act(tool, key, asked, hold, None)
            .await?
            .map(|(flight, held, _)| (flight, held)))
    }

    /// [`Session::begin`], for an act with `act`: also the approval it runs under, when
    /// it was confirmed, and its decision.
    async fn begin_act<P>(
        &self,
        tool: &str,
        key: Key,
        asked: &Asked,
        hold: impl FnOnce() -> Result<P, ApiError>,
        act: Option<&ActHold<'_>>,
    ) -> Result<Result<Begun<P>, Sc>, Stop> {
        let mut flight = match self.agent.mcp.begin(key).await {
            Begin::Replay(earlier) => return Ok(Err(self.replay(tool, earlier))),
            Begin::Run(flight) => flight,
        };
        let held = hold()?;
        // Boxed: an act's hold takes a screen, and its future is large.
        let confirmed = Box::pin(gate_act(self.ctx, asked, act)).await?;
        let shutdown: &CancellationToken = &self.ctx.state.shutdown;
        tokio::select! {
            _ = flight.act() => {}
            () = shutdown.cancelled() => {
                return Err(ApiError::new(
                    Code::TargetUnavailable,
                    "salsa serve is shutting down",
                )
                .into());
            }
        }
        track(&self.ctx.tracker).acted = true;
        Ok(Ok((flight, held, confirmed)))
    }

    /// The stored form of a result: without the fields a replay sets again, and without an
    /// image.
    fn stored(sc: &Sc) -> Value {
        Value::Object(
            sc.iter()
                .filter(|(k, _)| !matches!(k.as_str(), "replayed" | "step" | IMAGE))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        )
    }

    async fn shell_run(
        &self,
        tool: &'static str,
        key: Key,
        asked: Asked,
        mut request: api::Run,
    ) -> Result<Sc, Stop> {
        let state = &self.ctx.state;
        let run_place = || state.limits.run(&state.agents, self.ctx.principal.id());
        let (flight, place) = match self.begin(tool, key, &asked, run_place).await? {
            Ok(begun) => begun,
            Err(replayed) => return Ok(replayed),
        };
        // The vault after the decision: a refused call never reads it.
        api::resolve_secret(&self.ctx.state, self.agent, &mut request).await?;
        let (run, justification): (RunJob, Option<String>) = (request.job, request.justification);
        let wait = self.capped(WriteJob {
            job: String::new(),
            chars: String::new(),
            eof: false,
            signal: None,
            offset: 0,
            yield_ms: run.yield_ms,
            max_output_tokens: run.max_output_tokens,
            view: run.view,
            withheld: Vec::new(),
        });
        let start = RunJob { yield_ms: 0, ..run };
        let (agent, state) = (self.agent.clone(), self.ctx.state.clone());
        let started = detached("starting the job", async move {
            api::start_job(&state, &agent, start, justification.as_deref(), place).await
        })
        .await?;
        let sc = self.job_sc(&started, Some(false));
        flight.keep(Self::stored(&sc));
        self.wait(flight, sc, started, wait).await
    }

    async fn shell_write(
        &self,
        tool: &'static str,
        key: Key,
        asked: Asked,
        write: WriteJob,
    ) -> Result<Sc, Stop> {
        let (flight, _) = match self.begin(tool, key, &asked, || Ok(())).await? {
            Ok(begun) => begun,
            Err(replayed) => return Ok(replayed),
        };
        let wait = self.capped(WriteJob {
            chars: String::new(),
            eof: false,
            signal: None,
            ..write.clone()
        });
        let action = WriteJob {
            yield_ms: 0,
            ..write
        };
        let agent = self.agent.clone();
        let written = detached("writing", async move {
            agent.call(JobRequest::Write(action)).await
        })
        .await?;
        let written =
            crate::kills::job_answer(&self.ctx.state, &self.agent.principal, written).await?;
        let sc = self.job_sc(&written, Some(false));
        flight.keep(Self::stored(&sc));
        self.wait(flight, sc, written, wait).await
    }

    /// After an action that succeeded: waits for its job, holding the lane, unless it has
    /// already ended or the wait is 0. The result of the wait becomes the call's latest.
    async fn wait(
        &self,
        flight: Flight,
        sc: Sc,
        acted: JobResult,
        mut poll: WriteJob,
    ) -> Result<Sc, Stop> {
        let done = matches!(acted.status, JobStatus::Exited | JobStatus::Lost);
        if done || poll.yield_ms == 0 {
            return Ok(sc);
        }
        poll.job = acted.job;
        let result = self.poll(poll).await?;
        let sc = self.job_sc(&result, Some(false));
        flight.keep(Self::stored(&sc));
        Ok(sc)
    }

    /// `wait_event` for an approval: waits up to `timeout_ms`, capped as
    /// job waits are, while the approval is pending, and returns at once when it isn't. The
    /// approval must bind the caller's principal, run and handle; otherwise `not_found`, the same
    /// whether it exists or not. It decides nothing.
    async fn wait_approval(&self, id: &str, timeout_ms: u64) -> Result<Sc, Stop> {
        let approvals = &self.ctx.state.approvals;
        let not_found = || {
            ApiError::new(
                Code::NotFound,
                format!("no approval {id} waits on this session"),
            )
        };
        let bound = approvals.get(id).is_some_and(|a| {
            a.binding.principal == self.ctx.principal.id()
                && a.binding.run == self.agent.run
                && a.binding.handle == self.agent.handle
        });
        if !bound {
            return Err(not_found().into());
        }
        let window = Duration::from_millis(timeout_ms).min(self.ctx.cap);
        let approval = self
            .ctx
            .wait_for_approval(id, tokio::time::Instant::now() + window)
            .await
            .ok_or_else(not_found)?;
        let event = if approval.status == crate::approvals::Status::Pending {
            "timeout"
        } else {
            "approval_decided"
        };
        let mut sc = Sc::new();
        sc.insert("event".into(), event.into());
        sc.insert(
            "approval".into(),
            json!({"id": approval.id, "status": approval.status.as_str(),
                   "expires_at": approval.expires_at()}),
        );
        self.add(&mut sc);
        Ok(sc)
    }

    /// `wait_event`'s lease form: waits up to `timeout_ms`, capped as job
    /// waits are, while the lease isn't the agent's. Once the agent holds it: `lease_returned`,
    /// the latest hand-back's summary, and on a desktop a new observation, which sets the lane's
    /// F. Otherwise `timeout`. It is read-only.
    async fn wait_lease(&self, timeout_ms: u64) -> Result<Sc, Stop> {
        let window = Duration::from_millis(timeout_ms).min(self.ctx.cap);
        let (view, summary) = self
            .agent
            .lease
            .wait_returned(tokio::time::Instant::now() + window)
            .await;
        let returned = view.state == salsa_proto::control::LeaseState::Agent;
        let mut sc = Sc::new();
        sc.insert(
            "event".into(),
            if returned {
                "lease_returned"
            } else {
                "timeout"
            }
            .into(),
        );
        sc.insert("lease".into(), view.json());
        sc.insert("human_activity".into(), summary.unwrap_or(Value::Null));
        // The session's newest request for a person, its state now.
        sc.insert(
            "request".into(),
            self.agent
                .lease
                .newest_request()
                .map_or(Value::Null, |r| r.brief()),
        );
        let seen = if returned && self.agent.is_desktop() {
            // Handed back while it was suspended, it reconnects, with a desk of its own.
            let _live = self.agent.live().await?;
            let desk = api::desk_of(self.agent)?;
            Some(desk.observe(&ObserveArgs::default(), self.ctx.cap).await?)
        } else {
            None
        };
        sc.insert(
            "observation".into(),
            seen.as_ref().map_or(Value::Null, |s| s.json(false)),
        );
        if self.agent.is_desktop() {
            sc.insert(DESKTOP.into(), true.into());
        }
        match &seen {
            Some(seen) => self.saw(&mut sc, seen),
            None => self.add(&mut sc),
        }
        Ok(sc)
    }

    /// Notes an observation returned in the lane (its frame is the step's F, and it is the
    /// lane's base), then adds the session's members and the image.
    fn saw(&self, sc: &mut Sc, seen: &crate::desktop::Seen) {
        self.agent.mcp.saw(self.run_id, seen.base());
        if let Some(look) = seen.look() {
            self.agent.mcp.looked(self.run_id, look);
        }
        self.add(sc);
        with_image(sc, seen);
    }

    /// `act`: each action's meaning against the session, then the
    /// memory, the decision and the lane, then the act. A replay runs nothing, and takes the
    /// screen anew when it returns one. The call is remembered from the moment its inputs may go,
    /// so an act is never run twice, even when its call went away or its screen failed.
    async fn act(
        &self,
        tool: &'static str,
        key: Key,
        asked: Asked,
        act: ActArgs,
    ) -> Result<Sc, Stop> {
        let desk = api::desk_of(self.agent)?;
        let plan = desk.compile(&act, self.ctx.cap)?;
        // Asked for again after nobody confirmed it: on a screen that changed since, it isn't
        // held for a person, who would confirm what then can't run; the agent sees the screen.
        if self.agent.mcp.take_asked_again(self.run_id)
            && let Some(base) = self.agent.mcp.base(self.run_id)
        {
            let blinks = self.agent.mcp.blinks(self.run_id, base.screen);
            match desk.stale_check(&base, &blinks, &plan).await {
                Err(e) if e.code == Code::StaleObservation => {
                    return Err(self.stale(&desk, e).await?);
                }
                checked => checked?,
            }
        }
        let window = crate::xwindow::of_agent(&self.ctx.state, self.agent, plan.start).await;
        // A type_secret's field template: the target's that holds its field and whose tiles the
        // screen shows as it is decided.
        let template = match &plan.secret {
            Some(field) => {
                let templates =
                    crate::field_templates::of_target(&self.ctx.state, &self.agent.target).await;
                desk.template_of(&templates, field.region).await?.cloned()
            }
            None => None,
        };
        let asked = asked
            .act(&plan, act.justification.as_deref())
            .window(window)
            .template(template.as_ref().map_or("", |t| t.name.as_str()))
            .safety(act.model_safety.as_deref());
        let targets = plan.targets.clone();
        let hold = ActHold {
            desk: &desk,
            targets: &targets,
            field: plan.secret.as_ref().map(|f| f.region),
            secret: plan.secret.as_ref().map(|f| f.name.as_str()),
            memory: &self.agent.mcp,
            run_id: self.run_id,
        };
        let begun = self
            .begin_act(tool, key, &asked, || Ok(()), Some(&hold))
            .await?;
        let (flight, (), confirmed) = match begun {
            Ok(begun) => begun,
            Err(mut replayed) => {
                // The memory keeps no image: a replay's screen is the screen as it is now.
                let seen = desk.returned(act.ret).await?;
                replayed.insert(
                    "observation".into(),
                    seen.as_ref().map_or(Value::Null, |s| s.json(false)),
                );
                if let Some(seen) = &seen {
                    self.saw(&mut replayed, seen);
                }
                return Ok(replayed);
            }
        };
        // A vault secret is typed only under a person's confirmation, which bound the field's
        // tiles, or under a field template of the target that
        // matched, checked again at the act's turn.
        // A policy that allows secret.type with no hold where no template matched types nothing.
        let template = match (&plan.secret, &confirmed) {
            (Some(_), None) if template.is_none() => {
                tracing::info!(
                    principal = %self.ctx.principal.id(),
                    target = %asked.target,
                    "type_secret allowed without a confirmation or a field template: refused"
                );
                return Err(ApiError::new(
                    Code::PolicyDenied,
                    "type_secret types a vault secret only once a person confirms it, or into a \
                     field template of the target that matches the field and the screen; none \
                     matched, and Salsa's policy allows this one without a confirmation: an \
                     administrator's policy must hold secret.type (@hold(\"confirm\")) where \
                     context.template is \"\"",
                )
                .into());
            }
            (Some(_), None) => template,
            _ => None,
        };
        // Remembered once its inputs may go, before the quiet wait and the screen: a
        // retry after the call went away mid-act, or after its screen failed, is a replay.
        // A confirmed act acknowledges its safety checks.
        let acknowledged = confirmed.as_ref().and_then(|_| act.model_safety.clone());
        let begun = {
            let (actions, method) = (plan.actions, plan.method);
            let mut sc = object(
                crate::desktop::Acted {
                    actions,
                    method,
                    seen: None,
                    acknowledged: acknowledged.clone(),
                    stopped: None,
                }
                .json(false),
            );
            sc.insert("replayed".into(), false.into());
            self.add(&mut sc);
            Self::stored(&sc)
        };
        // Checked against the lane's base at its turn, and a confirmed act
        // against its approval's binding; the act that runs disarms the
        // lane, and is recorded with what it was based on.
        let base = self.agent.mcp.base(self.run_id);
        let looks = self.agent.mcp.looks(self.run_id);
        let approval = confirmed.as_ref().map(|(a, _)| a);
        let screen = approval.and_then(|a| a.screen.as_ref());
        // What the lane saw blink, and what the hold's watch did: the base's target tiles and the
        // bound ones may have changed only between those states.
        let mut blinks = base
            .as_ref()
            .map(|b| self.agent.mcp.blinks(self.run_id, b.screen))
            .unwrap_or_default();
        for (i, states) in screen.iter().flat_map(|s| &s.bound.blinks) {
            blinks.entry(*i).or_default().extend(states);
        }
        let step =
            |now: crate::desktop::Now<'_>| self.agent.mcp.bound_step_before_act(self.run_id, now);
        let bound = screen.map(|s| crate::desktop::Confirmed {
            bound: &s.bound,
            step: &step,
            blinks: &blinks,
        });
        let redecide = crate::policy::ActRest::new(
            &self.ctx.state,
            self.agent,
            &self.ctx.principal,
            &asked,
            &plan,
        )
        .map(crate::policy::ActRest::boxed);
        // The secret's value, which the vault releases (and marks typed) only when the act's
        // turn has come and its checks passed; and the field, marked in the recording once its
        // inputs may go.
        let field = plan.secret.clone();
        let reveal = field
            .as_ref()
            .map(|f| -> crate::desktop::Reveal<'_> { Box::pin(self.reveal(f.name.clone())) });
        let ran = desk
            .act_with(
                plan,
                act.ret,
                base.as_ref().map(|base| crate::desktop::Sight {
                    base,
                    blinks: &blinks,
                    looks: &looks,
                }),
                bound,
                template.as_ref(),
                redecide,
                reveal,
                || {
                    self.evidence(approval);
                    if let Some(field) = &field {
                        self.secret_typed(field, template.as_ref());
                    }
                    flight.keep(begun);
                    self.agent.mcp.disarm(self.run_id);
                },
            )
            .await;
        let acted = match ran {
            Ok(acted) => acted,
            Err(mut e) if e.code == Code::StaleObservation => {
                // Nothing ran: not remembered (the flight ends without a result), not counted,
                // and the fresh screen is the lane's new base. Its approval is
                // stale; a grace hold's says it was held for its grace.
                flight.ran_nothing();
                drop(flight);
                if let Some((a, decided)) = &confirmed {
                    self.stale_approval(a, decided, &asked, &e.message);
                    if a.grace_ms.is_some() {
                        e.message = if e.message == crate::desktop::STALE_STEP {
                            crate::desktop::STALE_STEP_GRACE
                        } else {
                            crate::desktop::STALE_SCREEN_GRACE
                        }
                        .into();
                    }
                }
                return Err(self.stale(&desk, e).await?);
            }
            Err(e) => return Err(e.into()),
        };
        let acted = crate::desktop::Acted {
            acknowledged,
            ..acted
        };
        let mut sc = object(acted.json(false));
        sc.insert("replayed".into(), false.into());
        match &acted.seen {
            Some(seen) => self.saw(&mut sc, seen),
            None => self.add(&mut sc),
        }
        flight.keep(Self::stored(&sc));
        Ok(sc)
    }

    /// Records, as an act's inputs may go, its `evidence` (its call, the
    /// lane's step before it, its base and the approval it runs under) and that approval's `used`.
    fn evidence(&self, approval: Option<&crate::approvals::Approval>) {
        let Some(call) = self.ctx.call else {
            return;
        };
        let base = self.agent.mcp.base(self.run_id);
        let event = json!({
            "event": "evidence",
            "call": call,
            "step": self.agent.mcp.step_before_act(self.run_id),
            "based_on": base.as_ref().map(crate::desktop::Base::based_on),
            "approval": approval.map(|a| a.id.as_str()),
        });
        self.agent.record(crate::calls::Rec {
            kind: salsa_rec::kind::EVENT,
            payload: event.to_string().into_bytes(),
            reply_of: None,
        });
        if let Some(a) = approval {
            crate::approvals::record(&self.ctx.state, a, Some(call), None);
        }
    }

    /// A `type_secret`'s value from the vault, for this session's target: a refusal (no such
    /// secret there, not typeable, typed already) is `not_found` or `policy_denied` with the
    /// vault's reason, which never holds a value.
    async fn reveal(&self, name: String) -> Result<salsa_ipc::Secret, ApiError> {
        let target = &self.agent.target;
        match self.ctx.state.keys.type_secret(target, &name).await {
            Ok(Ok(value)) => {
                tracing::info!(target = %target, secret = %name, "secret typed");
                Ok(value)
            }
            Ok(Err(reason)) => {
                tracing::info!(target = %target, secret = %name, %reason, "secret not typed");
                Err(typing_refused(reason))
            }
            Err(e) => {
                tracing::warn!(target = %target, secret = %name, error = %e, "the vault didn't answer");
                Err(ApiError::new(
                    Code::Internal,
                    "the vault didn't answer: nothing was typed",
                ))
            }
        }
    }

    /// Marks in the recording a field a `type_secret` types into, as its inputs may go: the
    /// secret's name and the field in screen pixels, from which the desktop's player blanks it,
    /// and the field template it was typed under, when no person confirmed it.
    fn secret_typed(
        &self,
        field: &crate::desktop::SecretField,
        template: Option<&crate::field_templates::FieldTemplate>,
    ) {
        let r = field.region;
        let mut event = json!({
            "event": salsa_rec::blanks::SECRET_TYPED,
            "call": self.ctx.call,
            "secret_ref": field.name,
            "region": {"x": r.x, "y": r.y, "width": r.width, "height": r.height},
        });
        if let Some(t) = template {
            event["template"] = t.name.as_str().into();
        }
        self.agent.record(crate::calls::Rec {
            kind: salsa_rec::kind::EVENT,
            payload: event.to_string().into_bytes(),
            reply_of: None,
        });
    }

    /// A confirmed act that ran nothing because it was stale: its approval is `stale`, audited
    /// (`policy.decided` `stale`), logged and recorded.
    fn stale_approval(
        &self,
        approval: &crate::approvals::Approval,
        decided: &crate::policy::Decided,
        asked: &Asked,
        message: &str,
    ) {
        let state = &self.ctx.state;
        let Some(a) = state.approvals.stale(&approval.id) else {
            return;
        };
        crate::policy::record(
            state,
            asked,
            decided,
            crate::policy::Outcome::Stale,
            Some(&a.id),
        );
        let reason = if message == crate::desktop::STALE_STEP {
            "step"
        } else {
            "screen"
        };
        tracing::info!(approval = %a.id, reason, "approval stale");
        crate::approvals::record(state, &a, self.ctx.call, None);
    }

    /// A stale act's refusal: the fresh observation of the whole screen,
    /// which becomes the lane's base and arms it, in `stale_observation`'s members.
    async fn stale(&self, desk: &crate::desktop::Desk, e: ApiError) -> Result<Stop, ApiError> {
        let seen = desk.observe(&ObserveArgs::default(), self.ctx.cap).await?;
        let mut sc = Sc::new();
        sc.insert("code".into(), e.code.as_str().into());
        let retryable = e.retryable();
        sc.insert("message".into(), e.message.into());
        sc.insert("retryable".into(), retryable.into());
        self.saw(&mut sc, &seen);
        sc.insert("observation".into(), seen.json(false));
        Ok(Stop::Stale(sc))
    }

    async fn fs_write(
        &self,
        tool: &'static str,
        key: Key,
        asked: Asked,
        write: FsWrite,
    ) -> Result<Sc, Stop> {
        let (flight, _) = match self.begin(tool, key, &asked, || Ok(())).await? {
            Ok(begun) => begun,
            Err(replayed) => return Ok(replayed),
        };
        let agent = self.agent.clone();
        let written = detached(
            "writing",
            async move { api::write_file(&agent, write).await },
        )
        .await?;
        let mut sc = object(written);
        sc.insert("replayed".into(), false.into());
        self.add(&mut sc);
        flight.keep(Self::stored(&sc));
        Ok(sc)
    }
}

// ---------------------------------------------------------------------------------------------
// Results

/// Where a result carries its image, in base64 with its media type, until [`result`] makes it the
/// content's image item: a member no JSON a client sends or gets can have.
const IMAGE: &str = "\u{0}image";

/// Marks a `wait_event` lease result on a desktop session, whose line has an observation's part,
/// until [`result`] takes it out.
const DESKTOP: &str = "\u{0}desktop";

/// Puts an observation's image beside a result's members, for [`result`].
fn with_image(sc: &mut Sc, seen: &crate::desktop::Seen) {
    if let Some((data, mime_type)) = seen.image_base64() {
        sc.insert(IMAGE.into(), json!({"data": data, "mimeType": mime_type}));
    }
}

/// The most of an observation's `active_regions` in the summary line.
const MOST_ACTIVE: usize = 4;

/// An observation's part of the summary line: each
/// `null` when absent, all eight without an observation.
fn observation_line(o: Option<&Sc>) -> String {
    let size = |v: Option<&Value>| match v {
        Some(v) if v.is_object() => {
            format!("{}x{}", token_of(v.get("width")), token_of(v.get("height")))
        }
        _ => "null".into(),
    };
    let region = match o.and_then(|o| o.get("region")) {
        Some(r) if r.is_object() => format!(
            "{},{},{}x{}",
            token_of(r.get("x")),
            token_of(r.get("y")),
            token_of(r.get("width")),
            token_of(r.get("height"))
        ),
        _ => "null".into(),
    };
    let cursor = match o.and_then(|o| o.get("cursor")) {
        Some(c) if c.is_object() => {
            format!("{},{}", token_of(c.get("x")), token_of(c.get("y")))
        }
        _ => "null".into(),
    };
    // Whether it settled, after how long where it waited, and its events' types.
    let settle = o.and_then(|o| o.get("settle"));
    let settled = token_of(settle.and_then(|s| s.get("settled")));
    let waited = match settle.and_then(|s| s.get("waited_ms")) {
        Some(ms) if ms.is_u64() => format!(" waited_ms={ms}"),
        _ => String::new(),
    };
    let events = match o.and_then(|o| o.get("events")).and_then(Value::as_array) {
        Some(events) if !events.is_empty() => events
            .iter()
            .map(|e| token_of(e.get("type")))
            .collect::<Vec<_>>()
            .join(","),
        _ => "null".into(),
    };
    // What animates, where something does.
    let active = match o
        .and_then(|o| o.get("active_regions"))
        .and_then(Value::as_array)
    {
        Some(regions) if !regions.is_empty() => format!(
            " active_regions={}{}",
            regions
                .iter()
                .take(MOST_ACTIVE)
                .map(|r| {
                    let at = |k: &str| token_of(r.get(k));
                    format!("{},{},{}x{}", at("x"), at("y"), at("width"), at("height"))
                })
                .collect::<Vec<_>>()
                .join(";"),
            match regions.len().saturating_sub(MOST_ACTIVE) {
                0 => String::new(),
                more => format!(" and {more} more"),
            }
        ),
        _ => String::new(),
    };
    let silent = match o.and_then(|o| o.get("silent_ms")) {
        Some(ms) if ms.is_u64() => format!(" silent_ms={ms}"),
        _ => String::new(),
    };
    format!(
        "frame={} image={} screen={} region={region} cursor={cursor} omitted={} settled={settled}{waited} \
         events={events}{active}{silent}",
        token_of(o.and_then(|o| o.get("frame"))),
        size(o.and_then(|o| o.get("image"))),
        size(o.and_then(|o| o.get("screen"))),
        token_of(o.and_then(|o| o.get("omitted"))),
    )
}

/// The summary line's keys, per tool.
fn line_keys(tool: &str) -> &'static [&'static str] {
    match tool {
        "session_open" => &["handle", "target", "created", "run_id", "step"],
        "session_close" => &["handle", "closed"],
        "shell_run" | "shell_write" => &[
            "job",
            "status",
            "exit_code",
            "timed_out",
            "offset",
            "next_offset",
            "replayed",
            "step",
        ],
        "wait_event" => &[
            "event",
            "job",
            "status",
            "exit_code",
            "timed_out",
            "offset",
            "next_offset",
            "step",
        ],
        "fs_read" => &[
            "size",
            "sha256",
            "offset",
            "next_offset",
            "truncated",
            "encoding",
            "step",
        ],
        "fs_write" => &[
            "size",
            "sha256",
            "created",
            "replacements",
            "replayed",
            "step",
        ],
        "act" => &["actions", "method_used", "replayed"],
        "annotate" => &["handle", "ids", "count", "step"],
        "live_view_ticket" => &["handle", "kind", "url", "expires_at"],
        _ => &[],
    }
}

/// A value in the summary line: integers in decimal, `true`, `false`, `null`, and strings as
/// they are.
fn token_of(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => "null".into(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// The summary line.
pub(crate) fn line(tool: &str, sc: &Sc) -> String {
    // wait_event for the lease.
    if let Some(lease) = sc.get("lease").filter(|_| tool == "wait_event") {
        let activity = |k: &str| token_of(sc.get("human_activity").and_then(|h| h.get(k)));
        let mut line = format!(
            "event={} lease={} epoch={} by={} took_control={} key_presses={} pointer_presses={} pastes={} job={}",
            token_of(sc.get("event")),
            token_of(lease.get("state")),
            token_of(lease.get("epoch")),
            activity("by"),
            activity("took_control"),
            activity("key_presses"),
            activity("pointer_presses"),
            activity("pastes"),
            activity("job"),
        );
        if sc.contains_key(DESKTOP) {
            line.push(' ');
            line.push_str(&observation_line(
                sc.get("observation").and_then(Value::as_object),
            ));
        }
        line.push_str(&format!(" step={}", token_of(sc.get("step"))));
        return line;
    }
    // wait_event for an approval.
    if let Some(approval) = sc.get("approval").filter(|_| tool == "wait_event") {
        return format!(
            "event={} approval={} status={} expires_at={} step={}",
            token_of(sc.get("event")),
            token_of(approval.get("id")),
            token_of(approval.get("status")),
            token_of(approval.get("expires_at")),
            token_of(sc.get("step")),
        );
    }
    // request_human.
    if let Some(request) = sc.get("request").filter(|_| tool == "request_human") {
        let lease = sc.get("lease");
        return format!(
            "request={} kind={} state={} created={} lease={} epoch={} step={}",
            token_of(request.get("id")),
            token_of(request.get("kind")),
            token_of(request.get("state")),
            token_of(sc.get("created")),
            token_of(lease.and_then(|l| l.get("state"))),
            token_of(lease.and_then(|l| l.get("epoch"))),
            token_of(sc.get("step")),
        );
    }
    // The embed's lease.
    if let Some(lease) = sc.get("lease").filter(|_| tool == "lease") {
        return format!(
            "handle={} lease={} epoch={}",
            token_of(sc.get("handle")),
            token_of(lease.get("state")),
            token_of(lease.get("epoch")),
        );
    }
    let keys = line_keys(tool)
        .iter()
        // An ephemeral open's expiry follows its target.
        .flat_map(|k| {
            let expiry =
                (tool == "session_open" && *k == "target" && sc.contains_key("expires_at"))
                    .then_some("expires_at");
            std::iter::once(*k).chain(expiry)
        })
        .map(|k| format!("{k}={}", token_of(sc.get(k))))
        .collect::<Vec<_>>()
        .join(" ");
    let step = format!("step={}", token_of(sc.get("step")));
    match tool {
        // A desktop's open adds the screen it returns.
        "session_open" if sc.contains_key("observation") => {
            format!(
                "{keys} {}",
                observation_line(sc.get("observation").and_then(Value::as_object))
            )
        }
        "observe" => format!("{} {step}", observation_line(Some(sc))),
        "act" => {
            let acknowledged = match sc.get("acknowledged").and_then(Value::as_array) {
                Some(checks) if !checks.is_empty() => format!(
                    " acknowledged={}",
                    checks
                        .iter()
                        .map(|c| token_of(c.get("id")))
                        .collect::<Vec<_>>()
                        .join(",")
                ),
                _ => String::new(),
            };
            format!(
                "{keys} {}{acknowledged} {step}",
                observation_line(sc.get("observation").and_then(Value::as_object))
            )
        }
        _ => keys,
    }
}

/// The body: a job's output or screen, or a file's content; empty for the rest.
pub(crate) fn body(tool: &str, sc: &Sc) -> String {
    let text = |k: &str| sc.get(k).and_then(Value::as_str).unwrap_or("");
    match tool {
        "shell_run" | "shell_write" | "wait_event" => {
            if let Some(lines) = sc
                .get("screen")
                .and_then(|s| s.get("lines"))
                .and_then(Value::as_array)
            {
                let used = lines
                    .iter()
                    .rposition(|l| l.as_str().is_some_and(|l| !l.is_empty()))
                    .map_or(0, |i| i + 1);
                let mut out: String = lines[..used]
                    .iter()
                    .map(|l| format!("{}\n", l.as_str().unwrap_or("")))
                    .collect();
                for (from, to) in withheld(sc) {
                    out.push_str(&format!(
                        "[salsa: this screen leaves out the output bytes {from} to {to}, which came while a person held this job for your login or 2fa request]\n"
                    ));
                }
                return out;
            }
            let mut out = text("head").to_owned();
            if let Some(omitted) = sc.get("omitted").filter(|o| !o.is_null()) {
                let from = omitted["from"].as_u64().unwrap_or(0);
                let to = omitted["to"].as_u64().unwrap_or(0);
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(&format!(
                    "[salsa: {} bytes omitted, offsets {from} to {to}; read them with offset {from}]\n",
                    to.saturating_sub(from)
                ));
            }
            out.push_str(text("tail"));
            for (from, to) in withheld(sc) {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(&format!(
                    "[salsa: the output bytes {from} to {to} came while a person held this job for your login or 2fa request: each shows as *]\n"
                ));
            }
            out
        }
        "fs_read" => {
            let mut out = text("content").to_owned();
            let at = |k: &str| sc.get(k).and_then(Value::as_u64).unwrap_or(0);
            let (next, size) = (at("next_offset"), at("size"));
            // Not after a read of nothing (`limit` 0), which asks for the size or the sha256.
            if next < size && !out.is_empty() {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(&format!(
                    "[salsa: the file goes on for {} bytes; read them with offset {next}]\n",
                    size - next
                ));
            }
            out
        }
        // An act that stopped part-way: how far it went, and why; and a repeat, that nothing ran.
        "act" => {
            let mut said = Vec::new();
            if !text("stopped").is_empty() {
                said.push(format!(
                    "Only the first {} actions ran: {}.",
                    token_of(sc.get("actions")),
                    text("stopped")
                ));
            }
            if sc.get("replayed") == Some(&Value::Bool(true)) {
                said.push(REPLAYED.to_owned());
            }
            said.join(" ")
        }
        _ => String::new(),
    }
}

/// A job result's `withheld` ranges.
fn withheld(sc: &Sc) -> Vec<(u64, u64)> {
    let ranges = sc.get("withheld").and_then(Value::as_array);
    ranges
        .into_iter()
        .flatten()
        .map(|r| {
            let at = |k: &str| r.get(k).and_then(Value::as_u64).unwrap_or(0);
            (at("from"), at("to"))
        })
        .collect()
}

fn text_item(text: String) -> Value {
    let mut item = json!({"type": "text"});
    item["text"] = Value::String(text);
    item
}

/// A desktop's image, taken out of `sc`, as the content's first item: its
/// bytes are only there.
fn take_image(sc: &mut Sc) -> Vec<Value> {
    let mut content = Vec::with_capacity(3);
    if let Some(Value::Object(mut image)) = sc.remove(IMAGE) {
        image.insert("type".into(), "image".into());
        content.push(Value::Object(image));
    }
    content
}

/// What a repeated act's result says before its line. A model may have meant it twice, and
/// `replayed=true` alone doesn't tell it that nothing was done.
const REPLAYED: &str = "Nothing ran: this repeats a call of the last 2 s, or one with its \
     call_id, and has its result. To do it again, make the call with this step.";

/// A tool's result: the body when there is one, then the summary line; `structuredContent`.
pub(crate) fn result(tool: &str, mut sc: Sc) -> Value {
    let mut content = take_image(&mut sc);
    let body = body(tool, &sc);
    if !body.is_empty() {
        content.push(text_item(body));
    }
    let mut line = line(tool, &sc);
    // A resume's first result.
    if sc.get("resumed") == Some(&Value::Bool(true)) {
        line.push_str(" resumed=true");
    }
    content.push(text_item(line));
    sc.shift_remove(DESKTOP);
    let mut result = Map::new();
    result.insert("content".into(), content.into());
    result.insert("structuredContent".into(), sc.into());
    result.insert("isError".into(), false.into());
    Value::Object(result)
}

/// `stale_observation`'s result: the fresh image, then one line: the error,
/// the observation's part and the step. `structuredContent` is `sc`, its image taken out.
pub(crate) fn stale_result(mut sc: Sc) -> Value {
    let mut content = take_image(&mut sc);
    let message = token_of(sc.get("message")).replace(['\r', '\n'], " ");
    content.push(text_item(format!(
        "error code={} retryable={}: {message} {} step={}",
        token_of(sc.get("code")),
        token_of(sc.get("retryable")),
        observation_line(sc.get("observation").and_then(Value::as_object)),
        token_of(sc.get("step")),
    )));
    json!({
        "content": content,
        "structuredContent": sc,
        "isError": true,
    })
}

/// A tool error.
pub(crate) fn error(e: &ApiError) -> Value {
    let code = e.code.as_str();
    let retryable = e.retryable();
    let message = e.message.replace(['\r', '\n'], " ");
    let mut sc = json!({"code": code, "message": message, "retryable": retryable});
    // A limit's refusal says when to retry, and which limit.
    if let Some(limited) = e.limited {
        sc["retry_after"] = limited.retry_after.into();
        sc["limit"] = limited.limit.into();
    }
    json!({
        "content": [text_item(format!("error code={code} retryable={retryable}: {message}"))],
        "structuredContent": sc,
        "isError": true,
    })
}

/// The vault's refusal of a `type_secret`: `not_found` when no
/// such secret is bound to the target, else `policy_denied`, with its reason, which never holds a
/// value.
fn typing_refused(reason: String) -> ApiError {
    let code = if reason.starts_with(salsa_ipc::keys::NOT_BOUND) {
        Code::NotFound
    } else {
        Code::PolicyDenied
    };
    ApiError::new(code, reason)
}

/// Whether `type_secret` may type the secret `name` on `target`, as far as the vault's listing
/// says: checked before a person is asked to confirm it, so that no one confirms a typing the
/// vault then refuses.
pub(crate) async fn may_type(state: &AppState, target: &str, name: &str) -> Result<(), ApiError> {
    match state.keys.typeable(target, name).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(reason)) => {
            tracing::info!(target = %target, secret = %name, %reason, "secret not typeable here: not held");
            Err(typing_refused(reason))
        }
        Err(e) => {
            tracing::warn!(target = %target, secret = %name, error = %e, "the vault didn't answer");
            Err(ApiError::new(
                Code::Internal,
                "the vault didn't answer: nothing was held or typed",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Request {
        /// The execute-once key of an acting call.
        fn key(&self) -> Option<&Key> {
            match self {
                Self::Run(.., key)
                | Self::Write(_, key)
                | Self::FsWrite(_, key)
                | Self::Act(_, key) => Some(key),
                _ => None,
            }
        }
    }

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn message(r: Result<Call, ApiError>) -> ApiError {
        r.expect_err("invalid")
    }

    const H: &str = "sh-000000000000000000000000";
    const J: &str = "j-000000000000000000000000";

    #[test]
    fn mcp_tool_arguments_match_rest() {
        // Valid arguments pass, nulls as absent.
        for (name, a) in [
            (
                "session_open",
                json!({"target": "dev-ssh", "open_key": "k", "run_id": "r", "idle_ttl_ms": 1000}),
            ),
            ("session_close", json!({"handle": H})),
            (
                "shell_run",
                json!({"handle": H, "cmd": "true", "step": "0.0.1", "call_id": "c", "run_id": "r",
                                 "env": {"A": "1"}, "tty": true, "cols": 20, "view": "screen", "workdir": null}),
            ),
            (
                "shell_write",
                json!({"handle": H, "job": J, "chars": "x", "signal": "INT", "step": null}),
            ),
            (
                "fs_read",
                json!({"handle": H, "path": "/etc/hosts", "limit": 0, "run_id": "r"}),
            ),
            (
                "fs_write",
                json!({"handle": H, "path": "/tmp/x", "if_match": "absent", "content": "x", "call_id": "c"}),
            ),
            (
                "wait_event",
                json!({"handle": H, "job": J, "timeout_ms": 300000, "view": "stream", "offset": 3}),
            ),
            // A desktop's image profile, observe and act.
            (
                "session_open",
                json!({"target": "dev-vnc", "open_key": "k", "image": {"width": 800, "height": 600}}),
            ),
            (
                "observe",
                json!({"handle": H, "region": {"x": 0, "y": 0, "width": 1, "height": 1},
                    "space": "norm1000", "if_changed_since": 5, "max_bytes": 16384,
                    "draw_cursor": true, "run_id": "r"}),
            ),
            ("observe", json!({"handle": H, "space": null})),
            (
                "act",
                json!({"handle": H, "actions": [{"type": "click", "x": 1, "y": 2, "button": "right",
                    "count": 2}, {"type": "type", "text": "hi"}], "space": "screen",
                    "return": "crop", "justification": "why", "step": "0.5.1", "call_id": "c",
                    "run_id": "r"}),
            ),
        ] {
            let t = tool(name).unwrap();
            let call = parse(t, args(a.clone())).unwrap_or_else(|e| panic!("{name} {a}: {e:?}"));
            assert_eq!(call.handle.is_some(), has_handle(t));
        }
        let call = parse("wait_event", args(json!({"handle": H, "job": J}))).unwrap();
        let Request::Wait(poll) = call.request else {
            panic!()
        };
        assert_eq!((poll.yield_ms, poll.offset), (10_000, 0));
        // A model that names no limit gets a file in parts of about 5,000 tokens.
        for (given, want) in [
            (json!({}), 20_000),
            (json!({"limit": 1_048_576}), 1_048_576),
        ] {
            let mut a = args(json!({"handle": H, "path": "/x"}));
            a.extend(args(given));
            let Request::Read(read) = parse("fs_read", a).unwrap().request else {
                panic!()
            };
            assert_eq!(read.limit, want);
        }
        // Acting calls have a key; polls and reads don't.
        assert!(
            parse(
                "shell_write",
                args(json!({"handle": H, "job": J, "chars": "x"}))
            )
            .unwrap()
            .request
            .key()
            .is_some()
        );
        assert!(
            parse(
                "shell_write",
                args(json!({"handle": H, "job": J, "eof": true}))
            )
            .unwrap()
            .request
            .key()
            .is_some()
        );
        assert!(
            parse(
                "shell_write",
                args(json!({"handle": H, "job": J, "chars": "", "step": "0.0.0"}))
            )
            .unwrap()
            .request
            .key()
            .is_none()
        );
        assert!(
            parse(
                "fs_write",
                args(json!({"handle": H, "path": "/x", "if_match": "absent", "content": ""}))
            )
            .unwrap()
            .request
            .key()
            .is_some()
        );
        // act acts; observe only reads.
        let act = json!({"handle": H, "actions": [{"type": "wait", "ms": 0}]});
        assert!(parse("act", args(act)).unwrap().request.key().is_some());
        let observe = json!({"handle": H});
        assert!(
            parse("observe", args(observe))
                .unwrap()
                .request
                .key()
                .is_none()
        );

        // Each REST rule fails with the REST validator's own message.
        type Validator = fn(&[u8]) -> Result<(), ApiError>;
        let open: Validator = |b| api::open_request(b).map(drop);
        let run: Validator = |b| api::run_request(b).map(drop);
        let write: Validator = |b| api::write_request(J, b).map(drop);
        let read: Validator = |b| api::fs_read_request(b).map(drop);
        let fs_write: Validator = |b| api::fs_write_request(b).map(drop);
        let observe: Validator = |b| crate::desktop::observe_request(b).map(drop);
        let act: Validator = |b| crate::desktop::act_request(b).map(drop);
        let rest_cases: Vec<(&str, Value, Validator)> = vec![
            (
                "session_open",
                json!({"target": "dev-ssh", "open_key": "has space"}),
                open,
            ),
            (
                "session_open",
                json!({"target": "dev-ssh", "open_key": "k", "idle_ttl_ms": 999}),
                open,
            ),
            ("session_open", json!({"target": 5, "open_key": "k"}), open),
            ("shell_run", json!({"cmd": ""}), run),
            ("shell_run", json!({"cmd": 5}), run),
            ("shell_run", json!({"cmd": "x", "cols": 80}), run),
            ("shell_run", json!({"cmd": "x", "yield_ms": 300001}), run),
            ("shell_run", json!({"cmd": "x", "env": {"1X": "y"}}), run),
            (
                "shell_run",
                json!({"cmd": "x", "sudo_secret_ref": "s"}),
                run,
            ),
            ("shell_run", json!({"cmd": "x", "bogus": 1}), run),
            ("shell_run", json!({}), run),
            ("shell_write", json!({"signal": "BOGUS"}), write),
            ("shell_write", json!({"view": "screen", "offset": 1}), write),
            ("shell_write", json!({"max_output_tokens": 0}), write),
            ("fs_read", json!({"path": "relative"}), read),
            ("fs_read", json!({"path": "/x", "limit": 1048577}), read),
            (
                "fs_write",
                json!({"path": "/x", "if_match": "absent"}),
                fs_write,
            ),
            (
                "fs_write",
                json!({"path": "/x", "if_match": "absent", "edit": {"old_string": "a", "new_string": "b"}}),
                fs_write,
            ),
            (
                "fs_write",
                json!({"path": "/x", "if_match": "nope", "content": "x"}),
                fs_write,
            ),
            ("wait_event", json!({"view": "screen", "offset": 1}), write),
            (
                "session_open",
                json!({"target": "dev-vnc", "open_key": "k", "image": {"width": 199, "height": 600}}),
                open,
            ),
            (
                "session_open",
                json!({"target": "dev-vnc", "open_key": "k", "image": {"width": 800}}),
                open,
            ),
            ("observe", json!({"max_bytes": 16383}), observe),
            ("observe", json!({"space": "world"}), observe),
            (
                "observe",
                json!({"region": {"x": 0, "y": 0, "width": 0, "height": 1}}),
                observe,
            ),
            ("act", json!({"actions": []}), act),
            ("act", json!({"actions": [{"type": "fly"}]}), act),
            (
                "act",
                json!({"actions": [{"type": "move", "x": 8192, "y": 0}]}),
                act,
            ),
            (
                "act",
                json!({"actions": [{"type": "wait", "ms": 1}], "return": "all"}),
                act,
            ),
            // settle, alike on both tools.
            (
                "observe",
                json!({"settle": {"min_ms": 3000, "timeout_ms": 2000}}),
                observe,
            ),
            ("observe", json!({"settle": {"until": "never"}}), observe),
            ("observe", json!({"settle": {"quiet_ms": 49}}), observe),
            ("observe", json!({"settle": {"bogus": 1}}), observe),
            (
                "act",
                json!({"actions": [{"type": "wait", "ms": 1}], "settle": {"timeout_ms": 25001}}),
                act,
            ),
            (
                "act",
                json!({"actions": [{"type": "wait", "ms": 1}], "settle": {"min_ms": 10001}}),
                act,
            ),
            (
                "act",
                json!({"actions": [{"type": "wait", "ms": 1}],
                    "settle": {"ignore": [{"x": 0, "y": 0, "width": 0, "height": 1}]}}),
                act,
            ),
            (
                "act",
                json!({"actions": [{"type": "wait", "ms": 1}],
                    "settle": {"ignore": vec![json!({"x": 0, "y": 0, "width": 1, "height": 1}); 17]}}),
                act,
            ),
        ];
        // model_safety: 1 to 8 closed items, each bound, named as other act
        // arguments are, alike on both.
        let wait = json!([{"type": "wait", "ms": 1}]);
        let good = json!({"id": "x", "message": "m"});
        let mut rest_cases = rest_cases;
        for bad in [
            json!([]),
            json!(vec![good.clone(); 9]),
            json!([{"message": "no id"}]),
            json!([{"id": "x"}]),
            json!([{"id": "x", "message": "m", "extra": 1}]),
            json!([good.clone(), {"id": "x".repeat(129), "message": "m"}]),
            json!([{"id": "x", "message": "m".repeat(1001)}]),
            json!([{"id": "x", "message": ""}]),
            json!([{"id": "x", "code": "", "message": "m"}]),
            json!([{"id": "x", "code": "c".repeat(65), "message": "m"}]),
            json!([{"id": 7, "message": "m"}]),
            json!(["a check"]),
            json!("a check"),
        ] {
            rest_cases.push(("act", json!({"actions": wait, "model_safety": bad}), act));
        }
        assert_eq!(
            act(&serde_json::to_vec(
                &json!({"actions": wait, "model_safety": [good.clone(), {"id": "x".repeat(129), "message": "m"}]})
            )
            .unwrap())
            .unwrap_err()
            .message,
            "model_safety[1].id has 129 characters; it must have 1 to 128"
        );
        let ok_safety = json!({"handle": H, "actions": wait, "model_safety": vec![
            json!({"id": "i".repeat(128), "code": "c".repeat(64), "message": "m".repeat(1000)}); 8]});
        let Request::Act(parsed, _) = parse("act", args(ok_safety)).unwrap().request else {
            panic!()
        };
        assert_eq!(parsed.model_safety.unwrap().len(), 8);
        for (tool, rest, validator) in rest_cases {
            let want = validator(&serde_json::to_vec(&rest).unwrap()).expect_err("REST refuses it");
            let mut a = args(rest.clone());
            if has_handle(tool) {
                a.insert("handle".into(), H.into());
            }
            if matches!(tool, "shell_write" | "wait_event") {
                a.insert("job".into(), J.into());
            }
            let got = message(parse(tool, a));
            assert_eq!(got, want, "{tool} {rest}");
            assert_eq!(got.code, Code::InvalidRequest);
        }

        // MCP's own rules: invalid_request.
        for (name, a) in [
            ("session_open", json!({"target": "dev-ssh"})),
            (
                "session_open",
                json!({"target": "dev-ssh", "open_key": "k", "run_id": ""}),
            ),
            ("session_close", json!({})),
            ("session_close", json!({"handle": 5})),
            ("session_close", json!({"handle": H, "bogus": 1})),
            ("shell_run", json!({"cmd": "x"})),
            ("shell_run", json!({"handle": H, "cmd": "x", "step": "1.2"})),
            (
                "shell_run",
                json!({"handle": H, "cmd": "x", "step": "01.0.0"}),
            ),
            (
                "shell_run",
                json!({"handle": H, "cmd": "x", "step": "12345678901.0.0"}),
            ),
            ("shell_run", json!({"handle": H, "cmd": "x", "step": 1})),
            (
                "shell_run",
                json!({"handle": H, "cmd": "x", "call_id": "has space"}),
            ),
            (
                "shell_run",
                json!({"handle": H, "cmd": "x", "call_id": "c".repeat(129)}),
            ),
            (
                "shell_run",
                json!({"handle": H, "cmd": "x", "run_id": "r".repeat(65)}),
            ),
            ("shell_write", json!({"handle": H})),
            ("shell_write", json!({"handle": H, "job": 5})),
            ("observe", json!({})),
            ("observe", json!({"handle": H, "step": "0.0.0"})),
            ("observe", json!({"handle": H, "call_id": "c"})),
            (
                "act",
                json!({"handle": H, "actions": [{"type": "wait", "ms": 0}], "step": "1.2"}),
            ),
            (
                "fs_read",
                json!({"handle": H, "path": "/x", "step": "0.0.0"}),
            ),
            (
                "fs_read",
                json!({"handle": H, "path": "/x", "call_id": "c"}),
            ),
            (
                "wait_event",
                json!({"handle": H, "job": J, "timeout_ms": 300001}),
            ),
            (
                "wait_event",
                json!({"handle": H, "job": J, "timeout_ms": -1}),
            ),
            (
                "wait_event",
                json!({"handle": H, "job": J, "timeout_ms": "5"}),
            ),
            ("wait_event", json!({"handle": H, "job": J, "chars": "x"})),
            ("wait_event", json!({"handle": H, "job": J, "yield_ms": 5})),
            (
                "wait_event",
                json!({"handle": H, "job": J, "step": "0.0.0"}),
            ),
        ] {
            let e = message(parse(tool(name).unwrap(), args(a.clone())));
            assert_eq!(e.code, Code::InvalidRequest, "{name} {a}: {e:?}");
        }
        // The largest values pass.
        parse(
            "shell_run",
            args(
                json!({"handle": H, "cmd": "x", "step": "4294967295.0.9999999999",
            "call_id": "c".repeat(128), "run_id": "r".repeat(64)}),
            ),
        )
        .unwrap();
        // A job id's format, after the arguments: not_found, as REST.
        for tool in ["shell_write", "wait_event"] {
            let e = message(parse(tool, args(json!({"handle": H, "job": "j-x"}))));
            assert_eq!(e.code, Code::NotFound, "{tool}");
            let e = message(parse(
                tool,
                args(json!({"handle": H, "job": "j-x", "view": "x"})),
            ));
            assert_eq!(e.code, Code::InvalidRequest, "{tool}: arguments first");
        }
    }

    fn job(extra: Value) -> Sc {
        let mut sc = args(
            json!({"job": J, "status": "exited", "exit_code": 0, "timed_out": false,
            "offset": 0, "next_offset": 6, "head": "hello\n", "tail": "", "omitted": null, "screen": null,
            "handle": H, "run_id": null, "step": "0.0.1", "replayed": false}),
        );
        sc.extend(args(extra));
        sc
    }

    fn texts(v: &Value) -> Vec<String> {
        v["content"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["text"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn mcp_results_render_lines_and_bodies() {
        // Lines: keys, order and values, mirroring structuredContent.
        let r = result("shell_run", job(json!({})));
        assert_eq!(
            texts(&r),
            [
                "hello\n".to_owned(),
                format!(
                    "job={J} status=exited exit_code=0 timed_out=false offset=0 next_offset=6 replayed=false step=0.0.1"
                )
            ]
        );
        assert_eq!(r["isError"], false);
        assert_eq!(r["structuredContent"]["head"], "hello\n");
        let mut w = job(json!({"event": "timeout", "status": "running", "exit_code": null}));
        w.remove("replayed");
        assert_eq!(
            line("wait_event", &w),
            format!(
                "event=timeout job={J} status=running exit_code=null timed_out=false offset=0 next_offset=6 step=0.0.1"
            )
        );
        let open = args(
            json!({"handle": H, "target": "dev-ssh", "open_key": "k", "idle_ttl_ms": 600000,
            "created": true, "run_id": "r1", "step": "0.0.0"}),
        );
        assert_eq!(
            texts(&result("session_open", open)),
            [format!(
                "handle={H} target=dev-ssh created=true run_id=r1 step=0.0.0"
            )]
        );
        let close = args(json!({"handle": H, "closed": true}));
        assert_eq!(
            texts(&result("session_close", close)),
            [format!("handle={H} closed=true")]
        );
        let sha = "a".repeat(64);
        let written = args(
            json!({"path": "/x", "size": 3, "sha256": sha, "created": false, "replacements": 2,
            "handle": H, "run_id": null, "step": "0.0.4", "replayed": true}),
        );
        assert_eq!(
            texts(&result("fs_write", written)),
            [format!(
                "size=3 sha256={sha} created=false replacements=2 replayed=true step=0.0.4"
            )]
        );

        // Stream bodies: the omission line, after a head with and without its newline, and an
        // empty head.
        let omitted = |head: &str| {
            body(
                "shell_run",
                &job(json!({"head": head, "tail": "end\n", "omitted": {"from": 10, "to": 110}})),
            )
        };
        let note = "[salsa: 100 bytes omitted, offsets 10 to 110; read them with offset 10]\n";
        assert_eq!(omitted("abc\n"), format!("abc\n{note}end\n"));
        assert_eq!(omitted("abc"), format!("abc\n{note}end\n"));
        assert_eq!(omitted(""), format!("{note}end\n"));
        assert_eq!(
            body("shell_run", &job(json!({"head": "a", "tail": "b"}))),
            "ab"
        );
        // A screen: its lines up to the last non-empty one.
        let screen =
            job(json!({"screen": {"cols": 20, "rows": 5, "lines": ["$ top", "", "x", "", ""]}}));
        assert_eq!(body("shell_run", &screen), "$ top\n\nx\n");
        let blank = job(json!({"head": "", "screen": {"lines": ["", ""]}}));
        assert_eq!(
            texts(&result("shell_write", blank)).len(),
            1,
            "no body when it's empty"
        );
        // Files: text and base64, as they are.
        for (encoding, content) in [("utf-8", "one\ntwo\n"), ("base64", "AAEC")] {
            let sc = args(
                json!({"path": "/x", "size": 8, "sha256": sha, "offset": 0, "next_offset": 8,
                "truncated": false, "encoding": encoding, "content": content, "handle": H, "run_id": null, "step": "0.0.0"}),
            );
            let r = result("fs_read", sc);
            assert_eq!(
                texts(&r),
                [
                    content.to_owned(),
                    format!(
                        "size=8 sha256={sha} offset=0 next_offset=8 truncated=false encoding={encoding} step=0.0.0"
                    )
                ]
            );
        }
        let empty = args(
            json!({"path": "/x", "size": 0, "sha256": sha, "offset": 0, "next_offset": 0,
            "truncated": false, "encoding": "utf-8", "content": "", "handle": H, "run_id": null, "step": "0.0.0"}),
        );
        assert_eq!(texts(&result("fs_read", empty)).len(), 1);
        // A file that goes on says so, and where to read on; a read of nothing (`limit` 0) doesn't.
        let part = |next: u64, content: &str| {
            args(
                json!({"path": "/x", "size": 100, "sha256": sha, "offset": 0, "next_offset": next,
                "truncated": true, "encoding": "utf-8", "content": content, "step": "0.0.0"}),
            )
        };
        assert_eq!(
            body("fs_read", &part(7, "one\ntwo")),
            "one\ntwo\n[salsa: the file goes on for 93 bytes; read them with offset 7]\n"
        );
        assert_eq!(body("fs_read", &part(0, "")), "");

        // Errors: one line, CR and LF as spaces in the line and in structuredContent.
        let e = error(&ApiError::new(
            Code::TargetUnavailable,
            "the target\r\nwent away\n",
        ));
        assert_eq!(e["isError"], true);
        assert_eq!(
            texts(&e),
            ["error code=target_unavailable retryable=true: the target  went away "]
        );
        assert_eq!(
            e["structuredContent"],
            json!({"code": "target_unavailable", "message": "the target  went away ", "retryable": true})
        );
        let e = error(&ApiError::new(Code::TooLarge, "big"));
        assert_eq!(
            texts(&e),
            ["error code=invalid_request retryable=false: big"]
        );
    }
}
