//! The edge ⇄ runner channel ([`Channel::Runner`](crate::Channel::Runner); Agents in the app): an agent
//! run's `salsa agent-run`, which holds the conversation with the model and turns its tool calls
//! into the agent surface's. The runner opens no socket: it asks the edge for everything.
//!
//! - **Start:** after the hellos, the edge sends [`ToRunner::Start`] once.
//! - **Requests:** the runner sends one request at a time, as [`FromRunner::Part`]s with the same
//!   `id`, the first naming what it is ([`Head`]), the last `last: true`; the edge answers with
//!   [`ToRunner::Part`]s of that `id`. A part holds at most [`MAX_PART`] bytes, so that a
//!   conversation's screenshots fit under the channel's message limit, and a request at most
//!   [`MAX_REQUEST`] in all.
//!   - [`Head::Call`]: an agent-surface tool's call; the data is its arguments, a JSON object,
//!     and the answer its MCP result (`{content, structuredContent, isError}`).
//!   - [`Head::Ask`]: a request to the run's LLM provider; the data is the request's JSON body,
//!     and the answer `{"status": N, "body": JSON}`, or `{"error": "…"}` when no answer came. The
//!     edge adds the key: the runner never holds it.
//!   - [`Head::Hear`]: the person's messages to the run that the model hasn't had yet; the data
//!     is empty, and the answer `{"messages": ["…"]}`, oldest first (a guide run's, each
//!     `{"text": "…", "picture": BASE64 | null}`: [`Start::guide`]). With `wait`, the run waits
//!     for the person (its state says so) until at least one comes.
//!   - [`Head::Save`]: the data is the runner's conversation so far, its own
//!     bytes, which the edge keeps with the run; the answer is empty. A runner saves after each of
//!     the model's answers.
//!   - [`Head::Load`]: the data is empty, and the answer the conversation saved last, or empty
//!     when none was. A runner [`Start`]ed with `resume` loads it first, and goes on from there.
//!   - [`Head::Wait`]: the model's `wait_for`; the data is its JSON (`{what, check_every,
//!     until, command}`), and the answer, once there is something for the model, the wait's end
//!     (`{why, checks, waited_s, …}`). The edge holds the wait: the run's sessions close, and it
//!     checks at each `check_every` itself, waking the runner when the change came, when the
//!     wait ran out, or when the person woke or messaged it.
//!   - [`Head::Skill`]: the model's `use_skill`, a skill of the run's owner
//!     picked in a chat; the data is its JSON (`{name, inputs}`), and the answer
//!     `{"text": "…", "error": bool}`: the skill's instructions and inputs for the model, or why
//!     it can't use it (a missing input, which it asks the person for). The edge reads the skill
//!     as the owner sees it then, and the run's events name it and its version.
//! - **Another edge** (an agent run's runner survives an edge restart): the supervisor keeps a
//!   runner, and its channel, for the edge started in a dead one's place, which adopts it with no
//!   hellos and no `Start`, and sends [`ToRunner::Again`] first. The runner answers
//!   [`FromRunner::Again`], and then its request in flight again, in full, under a new `id`: the
//!   dead edge may have read a part of it, or sent a part of its answer, and the new edge drops
//!   whatever comes before the runner's `Again`. A tool call ([`Head::Call`]) isn't sent again,
//!   since it may have run: the runner answers it itself, as interrupted. A runner that is between
//!   requests answers `Again` when it next reads, after sending its next one: that one is sent
//!   again too.
//! - **The end:** [`FromRunner::Finished`], then the runner exits. The edge may close the channel
//!   at any time (a stop), and the runner exits then.

use serde::{Deserialize, Serialize};

use crate::Message;

/// The channel's version. Version 2 added [`Head::Hear`]; version 3
/// [`Start::resume`], [`Start::max_wait_s`], [`Head::Save`], [`Head::Load`]
/// and [`Head::Wait`]; version 4 [`Start::about`] and [`Start::also`];
/// version 5 [`Start::skills`] and [`Head::Skill`]; version 6
/// [`Outcome::Target`] and [`Outcome::Model`]; version
/// 7 (an agent run's runner survives an edge restart) [`ToRunner::Again`] and
/// [`FromRunner::Again`]; version 8 [`Start::guide`].
pub const RUNNER_IPC_VERSION: u32 = 8;
/// The most data bytes in one part.
pub const MAX_PART: usize = 1024 * 1024;
/// The most data bytes in one request of the runner's, all its parts together: the edge holds
/// them until the last, and ends a run that sends more. A conversation with its screenshots is
/// the largest, and the Messages API takes no request over 32 MB.
pub const MAX_REQUEST: usize = 32 * 1024 * 1024;

/// What a run is to do: once, first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Start {
    /// The run's `ru-…` id: the sessions' `open_key` and `run_id` come from it.
    pub run: String,
    /// The person's task, as they typed it.
    pub task: String,
    /// The target's name.
    pub target: String,
    /// Whether the target is a desktop (vnc or rdp); else an ssh terminal.
    pub desktop: bool,
    /// What the target is, in words for the model (its kind and tags).
    pub about: String,
    /// The run's other targets, in the person's order: the runner
    /// opens a session on each, and its tools name the one they act on.
    pub also: Vec<Target>,
    /// The provider's kind (`anthropic`) and model.
    pub kind: String,
    pub model: String,
    /// The most model turns before the run ends: of each waking, since a wait's end starts the
    /// count again.
    pub max_turns: u32,
    /// Whether the run went on before this runner (a restart of the edge): the runner loads its
    /// conversation ([`Head::Load`]) and goes on from there.
    pub resume: bool,
    /// The longest wait an admin allows, in seconds.
    pub max_wait_s: u64,
    /// The skills its owner may use on its targets, which the model is told
    /// of and may pick with `use_skill`: none for a run started from a skill.
    pub skills: Vec<SkillBrief>,
    /// An Ask's guide run: the handle of the person's own desktop
    /// session it answers on. It opens no session, sees only the pictures the person sends with
    /// their words (the answer to [`Head::Hear`] then has `{"text", "picture"}` objects), and
    /// marks that session; the edge refuses it every other tool. `None` for every other run.
    pub guide: Option<String>,
}

/// A skill as the model is told of it, before it picks one: what it is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillBrief {
    pub name: String,
    pub description: String,
    /// Its inputs' names, in its order: each one the model fills from what the person said.
    pub inputs: Vec<String>,
}

/// One of a run's targets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub name: String,
    /// Whether it is a desktop (vnc or rdp); else an ssh terminal.
    pub desktop: bool,
    /// What it is, in words for the model.
    pub about: String,
}

/// Edge → runner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToRunner {
    Start(Start),
    /// A part of the answer to the request `id`.
    Part {
        id: u64,
        data: Vec<u8>,
        last: bool,
    },
    /// The edge that answers the runner is another one now (the one before died): the runner
    /// answers [`FromRunner::Again`], then sends its request in flight again, in full.
    Again,
}

/// What a request is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Head {
    /// Call the agent-surface tool `tool`.
    Call { tool: String },
    /// Send a request to the provider: `path` after its base URL (such as `/v1/messages`), with
    /// the beta features `betas`.
    Ask { path: String, betas: Vec<String> },
    /// Take the person's messages the model hasn't had yet: with `wait`, wait for one (the model
    /// answered in words, and waits for the person's reply).
    Hear { wait: bool },
    /// Keep the conversation so far (the data) with the run.
    Save,
    /// Give back the conversation kept last.
    Load,
    /// Wait for a change, as the model's `wait_for` asks (the data).
    Wait,
    /// Use one of the owner's skills, as the model's `use_skill` asks (the data).
    Skill,
}

/// How a run ended, in the runner's words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    /// The model said the task is done (its `task_done` tool, or an answer with no words and no
    /// tool call).
    Done,
    /// Something failed: the text says what.
    Failed,
    /// It reached `max_turns`.
    Turns,
    /// A target refused it: its session wouldn't open (the target's to mend). The text says how.
    Target,
    /// The model gave up: it declined, its answer was cut off at its limit or the task outgrew its
    /// context window (try again, another way). The text says which.
    Model,
}

/// Runner → edge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromRunner {
    /// A part of the request `id`; the first carries its `head`.
    Part {
        id: u64,
        head: Option<Head>,
        data: Vec<u8>,
        last: bool,
    },
    /// The run ended: the model's last words, or what failed.
    Finished { outcome: Outcome, text: String },
    /// The answer to [`ToRunner::Again`]: what the runner sent before it was for the edge before.
    Again,
}

impl Message for ToRunner {}
impl Message for FromRunner {}

/// `data` as parts of at most [`MAX_PART`] bytes, at least one: each part's data and whether it
/// is the last.
pub fn parts(data: &[u8]) -> impl Iterator<Item = (&[u8], bool)> {
    let n = data.len().div_ceil(MAX_PART).max(1);
    (0..n).map(move |i| {
        let end = ((i + 1) * MAX_PART).min(data.len());
        (&data[(i * MAX_PART).min(data.len())..end], i + 1 == n)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_cover_the_data_once() {
        assert_eq!(parts(b"").collect::<Vec<_>>(), vec![(&b""[..], true)]);
        let big = vec![7u8; MAX_PART * 2 + 5];
        let got: Vec<_> = parts(&big).map(|(d, last)| (d.len(), last)).collect();
        assert_eq!(got, vec![(MAX_PART, false), (MAX_PART, false), (5, true)]);
        let exact = vec![1u8; MAX_PART];
        assert_eq!(parts(&exact).count(), 1);
    }
}
