//! Agent runs (Agents in the app): a person's task, carried out by an agent Salsa starts on an LLM provider
//! an admin set up, on one target or several, watched and stoppable.
//!
//! - **A run** is the edge's: its id (`ru-…`), its person, its task, target and provider, its
//!   state and its events, kept in the store as they change ([`keep`]), with its
//!   runner's conversation as the runner saves it ([`Head::Save`]). A restart leaves it going: the
//!   edge reads the runs that hadn't ended ([`restore`]) and starts a runner for each, which loads
//!   its conversation and goes on (a `resumed` event). Its sessions' recordings stay.
//! - **Its runner outlives its edge** (an agent run's runner survives an edge restart): the edge
//!   asks the supervisor to keep each runner it starts, by its run's id. An edge started in a dead
//!   one's place adopts the kept runners before it serves ([`Runs::adopt`]), and [`restore`]
//!   drives a run whose runner it holds on that runner's channel: no new runner, no `Start` and no
//!   `resumed` event. It tells the runner first that another edge answers it
//!   ([`ToRunner::Again`]), drops what the runner sent before its answer, and answers its request
//!   in flight, which the runner sends again in full; a tool call the dead edge may have run, the
//!   runner answers itself as interrupted. A runner the store has no going run of is killed.
//! - **A wait** (the model's `wait_for`, [`Head::Wait`]) is the edge's to hold:
//!   the run's sessions close and it is `sleeping`, holding no model call and no session of the
//!   runner's; at each `check_every` the edge looks as the run (a terminal's command, a desktop's
//!   screen) on a session of the check's own, and sleeps again until the change comes, the wait
//!   runs out (`until`, at most `[limits] run_wait_s`), or the person wakes it ([`Run::wake`]) or
//!   writes to it. Its checks show no step: a `sleeping` event when it starts, and a `woke` one
//!   when it ends.
//! - **A check's cost**: the checks share one session,
//!   kept open between them while they come at most [`KEEP_SESSION_S`] apart (one opened and
//!   closed at each cost the store about 45 Postgres transactions); a check isn't taken from the
//!   agent's calls a minute, and the run's row is written for its checks at most once a
//!   [`KEEP_CHECKS_EVERY`] (and as the edge stops, [`flush`]). The instance's checks a second are
//!   bounded (`[limits] run_checks_per_s`, each node its share, [`Turns`]): a check due while they
//!   are taken waits its turn, and its run says how long (`turn_waited_s`).
//! - **Its principal** is a `Principal::Run` (`ru-…/for:u-…`): the person's roles on the run's
//!   targets, every tool of the agent surface, the person as the approver of what policy holds.
//! - **A run over several targets**: its spec's `also`, after its
//!   first. The runner opens a session on each (`session_open` naming one of them, its `open_key`
//!   the run's id for the first and `ID:N` for the others), and each call acts on the session its
//!   handle names, under that target's policy. Each `session` and `lease` event names its target
//!   and handle, an action's text says where (`… on dev-vnc`), and the RUN lists every session it
//!   opened with its recording. The person's messages are recorded on its first target's session.
//!   Kills, limits, policy, the lease and recordings apply to it unchanged. Its wait
//!   names the target its check is on ([`Wait::target`]):
//!   every session of the run closes while it sleeps, the check opens that target's (its own
//!   `open_key`), and the runner opens them all again at its end.
//! - **Its runner** is `salsa agent-run`, the supervisor's child ([`crate::runner`]). The driver
//!   here answers its requests in turn: a tool call through `mcp::tools::call` as the run's
//!   principal, recorded in its session's recording as an MCP call is; a provider request through
//!   the dialer ([`provider`]), the key added here, the tokens it used counted against the run's
//!   budget.
//! - **Its events**, which the panel and the API follow: what the model said, what it did and
//!   what came back, a confirmation waiting and its decision, the tokens used, and its end. They
//!   are made here from what the edge sees, never from the runner's words about itself.
//! - **The person's messages** wait in the run until the runner hears
//!   them, at the model's next turn ([`Head::Hear`]): each is a `message` event, audited
//!   (`run.message`, its length, never its words) and recorded in the run's session's recording as
//!   a call of `run_message`'s. A model that answers in words, with no tool call, waits for one
//!   (`asking`).
//! - **A stop** ends the driver at once, wherever it is: the run's approvals are withdrawn, its
//!   runner killed, and its sessions closed. An act in progress stops and releases what it held,
//!   and a command the run started on an SSH target is stopped by process group, as a kill stops
//!   an agent's jobs. Every other end does the same. A kill of its principal
//!   ends it at once, `killed`: the driver waits for one beside the runner.
//! - **Its person's rights** are read again at each provider request and tool call: a run whose
//!   person may no longer use its provider or one of its targets ends `failed` ([`may_go_on`]).

mod again;
mod looks;
pub(crate) mod provider;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use salsa_control::runs::{Claimed, Keyed, StartKey};
use salsa_control::{Principal, RunPrincipal};
use salsa_ipc::runner::{FromRunner, Head, MAX_REQUEST, Outcome, Start, ToRunner, parts};
use salsa_ipc::{Channel, IpcSocket};
use serde_json::{Map, Value, json};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::AppState;
use crate::mcp::tools;
use crate::oauth::cimd::Egress;

/// The tools a runner may call: the agent surface's, and its own (`message_person`).
pub(crate) const TOOLS: [&str; 12] = [
    "session_open",
    "session_close",
    "observe",
    "act",
    "shell_run",
    "shell_write",
    "fs_read",
    "fs_write",
    "wait_event",
    "request_human",
    "message_person",
    "annotate",
];
/// The most model turns of a run between two waits: a wait's end starts the count again.
pub(crate) const MAX_TURNS: u32 = 50;
/// The longest task, in characters.
pub(crate) const MAX_TASK: usize = 4000;
/// The most runs the edge holds in memory: the oldest ended ones go first. The store keeps every
/// one, where a list or a follower reads those that aren't here.
pub(crate) const KEEP_RUNS: usize = 500;
/// The most events a run keeps: the oldest go first, and `after` still counts them.
pub(crate) const KEEP_EVENTS: usize = 2000;
/// The longest text an event carries, in characters.
pub(crate) const MAX_EVENT_TEXT: usize = 4000;
/// The longest message of the person's to a run, in characters.
pub(crate) const MAX_MESSAGE: usize = 4000;
/// The most messages a run holds that the model hasn't had yet.
pub(crate) const MAX_UNREAD: usize = 16;
/// How long one check of a terminal's wait may run its command.
pub(crate) const CHECK_TIMEOUT_MS: u64 = 60_000;
/// The longest `check_every` whose checks share one session:
/// one kept open from a check to the next costs the store a look's transactions alone, where one
/// opened and closed at each check cost its open's and close's (about 45 on Postgres). A longer
/// wait holds no session between its checks: one held for hours would hold a desktop's place.
const KEEP_SESSION_S: u64 = 60;
/// How often a waiting run's row is written for its checks alone: their count and the next one's
/// time, which the node that drives it says as they are, and another node as of that write.
const KEEP_CHECKS_EVERY: Duration = Duration::from_secs(60);
/// The most characters of a check's output the model hears.
const MAX_CHECK_OUTPUT: usize = 4000;

/// Where a run is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    Starting,
    Running,
    /// A confirmation waits for the person.
    Waiting,
    /// The model answered in words, with no tool call: it waits for the person's reply.
    Asking,
    /// It waits for a change (the model's `wait_for`), holding no session and no model call.
    Sleeping,
    /// Its provider couldn't answer (a rate limit, an overload, a connection that failed): it
    /// asks again after a pause.
    Retrying,
    Done,
    Failed,
    Stopped,
    /// Its tokens reached its budget.
    Budget,
    /// Its principal was killed.
    Killed,
}

impl State {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Asking => "asking",
            Self::Sleeping => "sleeping",
            Self::Retrying => "retrying",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
            Self::Budget => "budget",
            Self::Killed => "killed",
        }
    }

    /// Whether it has ended: not one of the store's [`GOING`](salsa_control::runs::GOING), which
    /// a person's runs going are counted by on every node.
    pub(crate) fn ended(self) -> bool {
        !salsa_control::runs::GOING.contains(&self.as_str())
    }

    /// The state a kept row names.
    fn of(name: &str) -> Option<Self> {
        [
            Self::Starting,
            Self::Running,
            Self::Waiting,
            Self::Asking,
            Self::Sleeping,
            Self::Retrying,
            Self::Done,
            Self::Failed,
            Self::Stopped,
            Self::Budget,
            Self::Killed,
        ]
        .into_iter()
        .find(|s| s.as_str() == name)
    }
}

/// What a run is to do, as its person started it.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Spec {
    pub(crate) task: String,
    pub(crate) target: String,
    pub(crate) desktop: bool,
    /// What its target is, in words for the model ([`about`]).
    #[serde(default)]
    pub(crate) about: String,
    /// Its other targets, in the person's order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) also: Vec<salsa_ipc::runner::Target>,
    pub(crate) provider: String,
    pub(crate) kind: String,
    pub(crate) model: String,
    pub(crate) budget: u64,
    /// The skill it was started from: that version's instructions, and its inputs
    /// as the person filled them in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) skill: Option<SkillUse>,
    /// An Ask's guide run: the person's own desktop session it answers on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) guide: Option<Guide>,
}

/// An Ask's guide run: a person's question about their own desktop's
/// screen, answered in words and in marks on that session.
///
/// - **Its grants**, the edge's and not its instructions': it opens no session, and its only
///   tool is `annotate` on the session it was asked on ([`guide_call`]); every other call (`act`,
///   `observe`, `session_open`, `shell_run`…) is refused, whatever the model asks, and so is a
///   mark on any other session.
/// - **What it sees:** only the pictures the person sent with their words ([`Picture`]), one at
///   a time: the model's marks are in the newest one's pixels, mapped on the session's view.
///   Nothing of the screen goes that the person didn't send.
/// - **Its end:** the person closes it (a stop), or leaves the session: its end ends the run.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Guide {
    /// The person's session's id: its hub's in the registry, and the handle the runner names.
    pub(crate) session: String,
}

/// The largest picture of an Ask, in bytes of PNG.
pub(crate) const MAX_PICTURE: usize = 3 * 1024 * 1024;
/// A picture's longest side, in pixels.
pub(crate) const MAX_PICTURE_SIDE: u32 = 4096;

/// A picture of the person's screen they sent with their words to an Ask's guide run:
/// a PNG, in base64 as the provider takes it, and its size. Only the
/// provider gets it: the run's events say its size and digest, and the session's recording has
/// the screen it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Picture {
    pub(crate) png: String,
    pub(crate) size: (u32, u32),
    /// Its SHA-256, in hex.
    pub(crate) sha256: String,
}

impl Picture {
    /// The picture `b64` holds, as a person sent it: a PNG of at most [`MAX_PICTURE`] bytes and
    /// [`MAX_PICTURE_SIDE`] pixels a side. Else why not.
    pub(crate) fn of(b64: &str) -> Result<Self, String> {
        use base64::Engine;
        let why = || {
            format!(
                "must be a PNG in base64, of at most {} MiB and {MAX_PICTURE_SIDE} pixels a side",
                MAX_PICTURE / (1024 * 1024)
            )
        };
        if b64.len() > MAX_PICTURE.div_ceil(3) * 4 {
            return Err(why());
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|_| why())?;
        // The signature, then IHDR first, whose width and height are big-endian.
        const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
        if bytes.len() < 33 || !bytes.starts_with(SIGNATURE) || &bytes[12..16] != b"IHDR" {
            return Err(why());
        }
        let side = |at: usize| {
            u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let size = (side(16), side(20));
        if !(1..=MAX_PICTURE_SIDE).contains(&size.0) || !(1..=MAX_PICTURE_SIDE).contains(&size.1) {
            return Err(why());
        }
        Ok(Self {
            png: b64.to_owned(),
            size,
            sha256: salsa_control::policy::sha256_hex(&bytes),
        })
    }

    /// What the run's events say of it: its size and digest.
    pub(crate) fn json(&self) -> Value {
        json!({"width": self.size.0, "height": self.size.1, "sha256": self.sha256})
    }
}

/// A message of the person's the model hasn't had: their words, and an Ask's picture
/// ([`Picture`]), which the store doesn't keep (a guide run ends with its session, which a
/// restart ends).
#[derive(Debug, Clone)]
struct Heard {
    text: String,
    picture: Option<Arc<Picture>>,
}

/// A skill, as a run was started from it: kept with the run, so that a change to the skill
/// changes no run already started.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SkillUse {
    pub(crate) name: String,
    pub(crate) version: u64,
    pub(crate) instructions: String,
    /// Each input's name and value, in the skill's order.
    pub(crate) inputs: Vec<(String, String)>,
    /// Whether the person wrote a task of their own: else the run's task is the skill's
    /// description, which the model isn't told again.
    pub(crate) asked: bool,
}

/// What the model is told of every skill's instructions, whoever wrote them: what was so when they
/// were written (a file's name, a row's place) may not be so now, and a model follows them before
/// what it sees.
const FROM_BEFORE: &str = "It was written from an earlier time: where the screen differs from it, \
     the screen is right. Before you submit or send anything, check on the screen that each thing \
     you attached or named is this time's, not one left from before.";

impl SkillUse {
    /// `{name, version, inputs}`: the RUN's `skill`, and its `started` event's.
    pub(crate) fn json(&self) -> Value {
        let inputs: serde_json::Map<String, Value> = self
            .inputs
            .iter()
            .map(|(k, v)| (k.clone(), Value::String(v.clone())))
            .collect();
        json!({"name": self.name, "version": self.version, "inputs": inputs})
    }

    /// What the model is told of it: its name and version, its instructions, that they are from an
    /// earlier time ([`FROM_BEFORE`]), and its inputs.
    pub(crate) fn told(&self) -> String {
        let mut text = format!(
            "Carry out the skill \"{}\" (version {}), which a person wrote to teach you this \
             task. Its instructions, in Markdown:\n\n<instructions>\n{}\n</instructions>\n\n{FROM_BEFORE}",
            self.name,
            self.version,
            self.instructions.trim_end()
        );
        if !self.inputs.is_empty() {
            text.push_str("\n\nIts inputs, as the person filled them in:");
            for (name, value) in &self.inputs {
                text.push_str(&format!("\n- {name}: {value}"));
            }
        }
        text
    }
}

impl Spec {
    /// What the model is told to do: the person's task, or with a skill, the skill's
    /// instructions, its inputs and the person's words, if any.
    pub(crate) fn model_task(&self) -> String {
        let Some(skill) = &self.skill else {
            return self.task.clone();
        };
        let mut text = skill.told();
        if skill.asked {
            text.push_str(&format!("\n\nThe person adds: {}", self.task));
        }
        text
    }

    /// Whether it is an Ask's guide run on the person's session `id`.
    pub(crate) fn guides(&self, id: &str) -> bool {
        self.guide.as_ref().is_some_and(|g| g.session == id)
    }

    /// Its targets' names, the first the one it was started on.
    pub(crate) fn targets(&self) -> Vec<String> {
        std::iter::once(self.target.clone())
            .chain(self.also.iter().map(|t| t.name.clone()))
            .collect()
    }

    /// Whether `name` is one of its targets, and whether that one is a desktop.
    pub(crate) fn desktop_of(&self, name: &str) -> Option<bool> {
        if name == self.target {
            return Some(self.desktop);
        }
        self.also.iter().find(|t| t.name == name).map(|t| t.desktop)
    }

    /// The `open_key` of its session on `name`: the run's id for its first target, as before
    /// there were several, and `ID:N` for the Nth of the others.
    pub(crate) fn open_key(&self, run: &str, name: &str) -> String {
        match self.also.iter().position(|t| t.name == name) {
            Some(n) if name != self.target => format!("{run}:{}", n + 1),
            _ => run.to_owned(),
        }
    }
}

/// What a target is, in words for the model: its kind, and its tags when it has some.
pub(crate) fn about(kind: salsa_control::inventory::TargetKind, tags: &[String]) -> String {
    use salsa_control::inventory::TargetKind;
    let what = match kind {
        TargetKind::Ssh => "a shell on an SSH host",
        TargetKind::Vnc => "a desktop, over VNC",
        TargetKind::Rdp => "a Windows desktop, over RDP",
    };
    if tags.is_empty() {
        what.to_owned()
    } else {
        format!("{what} (tags: {})", tags.join(", "))
    }
}

/// One session a run opened, as its RUN lists it.
#[derive(Debug, Clone)]
struct Opened {
    target: String,
    desktop: bool,
    handle: String,
    /// Its recording's id: the session's id.
    recording: String,
}

/// The most sessions a RUN lists: the oldest go first.
const KEEP_SESSIONS: usize = 64;

/// How far the store has a run once a write of its snapshot ([`Run::row`]) commits: the next event
/// to keep, and its changes ([`Run::notify_changed`]) counted so far.
#[derive(Clone, Copy)]
struct Upto {
    next: u64,
    changes: u64,
}

struct Inner {
    state: State,
    /// Every event kept, oldest first; `first` is the oldest's sequence number.
    events: VecDeque<Value>,
    first: u64,
    tokens: u64,
    /// Of `tokens`, those its provider read from its prompt cache:
    /// what its `usage` events say as `cached`.
    cached: u64,
    handle: Option<String>,
    /// Every session it opened, oldest first (at most [`KEEP_SESSIONS`]).
    sessions: Vec<Opened>,
    /// The approval that waits for the person.
    waiting: Option<String>,
    /// The held call, as its `action` event said it: sent again once decided, it isn't said twice.
    held: Option<(&'static str, String)>,
    /// The held action that nobody confirmed in time, while the run stays put on it; and what the
    /// person answered, until its driver hears it.
    lapse: Option<Lapse>,
    lapse_answer: Option<LapseAnswer>,
    /// The person declined what was held when the server restarted: said to the resumed runner.
    declined: bool,
    /// Its newest act's answers, when each was the one before ([`again`]).
    again: Option<again::Again>,
    ended_at: Option<i64>,
    /// Who stopped it.
    stopped_by: Option<String>,
    /// Its person ended it done (`run_done`): its summary, the answer it waited with.
    finished: Option<String>,
    /// The person's messages the model hasn't had yet, oldest first.
    unread: VecDeque<Heard>,
    /// A guide run's newest picture the model has had: its size, which its marks are in.
    picture: Option<(u32, u32)>,
    /// The bodies of the `run_message` calls made while it had no session (before its first
    /// opened, or once that one was gone): recorded once one opens.
    unrecorded: Vec<(Vec<u8>, Vec<u8>)>,
    /// The wait it sleeps in, or the one whose end the runner hasn't saved past yet.
    wait: Option<Wait>,
    /// The state the events stream last said it is in.
    said: Option<State>,
    /// The sequence number of the first event the store doesn't have yet.
    kept: u64,
    /// Its changes so far ([`Run::notify_changed`]), and how many of them the store has
    /// ([`Run::write`]): [`keep`] writes only when it lacks some.
    changes: u64,
    /// The ended run's RUN, and its changes and next event when it was made ([`Run::json`]).
    shown: Option<((u64, u64), Value)>,
    written: u64,
    /// Its row as this node last wrote it to the store, its card aside: a write while it is
    /// the same writes only the run's head and events ([`salsa_control::Store::write_run`]).
    kept_row: Option<salsa_control::runs::RunRow>,
    /// What it waits for its person for, and since when, as its events have said it (the
    /// notifications' memory): a wait a restart broke and the
    /// resumed run took up again counts from before the restart.
    told: crate::notify::Told,
    /// Since when it has taken no step: said with its newest one.
    still: Still,
    /// Why it would end failed, as the edge saw it last:
    /// its provider refused its newest request or couldn't be reached ([`WHY_PROVIDER`]), or the
    /// model used its turns ([`WHY_TURNS`]), a target refused it ([`WHY_TARGET`]) or the model gave
    /// up ([`WHY_MODEL`]). Said in its `ended` event's `why` when it ends failed.
    why: Option<&'static str>,
    /// The store's count of changes to who may use what when its rights last held ([`rights`]).
    rights: Option<i64>,
    /// Its provider as read when the store's count of changes to who may use what was the one
    /// here, or later ([`provider_of`]).
    provider: Option<(i64, salsa_control::providers::Provider)>,
}

/// A failed run's reason: its LLM provider refused it or couldn't be reached, which an admin
/// mends (Agents, LLM providers).
pub(crate) const WHY_PROVIDER: &str = "provider";
/// A failed run's reason: the model used its [`MAX_TURNS`] before it finished.
pub(crate) const WHY_TURNS: &str = "turns";
/// A failed run's reason: a target refused it, its
/// session wouldn't open, which whoever looks after the target mends. The runner says it.
pub(crate) const WHY_TARGET: &str = "target";
/// A failed run's reason: the model gave up (it declined, its answer was cut off, the task outgrew
/// its context window), which another try, put another way, may not meet. The runner says it.
pub(crate) const WHY_MODEL: &str = "model";
/// A failed run's reason: nobody answered for an action it held, in the time an admin lets a run
/// stay put on one (`[limits] run_unanswered_s`).
pub(crate) const WHY_UNANSWERED: &str = "unanswered";

/// A held action that nobody confirmed in time, on which the run stays put: it asks its model
/// nothing until the person answers ([`Run::answer_lapse`]) or writes to it, or its time is over.
/// Its approval is expired for good. Read back from the run's events, so that a restart or another
/// node finds it ([`Lapse::of`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Lapse {
    pub(crate) approval: String,
    /// The action, as its `confirmation` event said it.
    text: String,
    /// When its approval ran out, and when the run stops waiting (RFC 3339, UTC).
    at: String,
    until: String,
}

impl Lapse {
    /// The lapse that `events` end in, for a run that waits.
    fn of(events: &VecDeque<Value>) -> Option<Self> {
        let of = |e: &Value, k: &str| e["detail"][k].as_str().map(str::to_owned);
        let mut last = events
            .iter()
            .rev()
            .filter(|e| e["kind"] == "decided" || e["kind"] == "confirmation");
        let decided = last.next().filter(|e| e["kind"] == "decided")?;
        Some(Self {
            approval: of(decided, "approval")?,
            text: last.next()?["text"].as_str()?.to_owned(),
            at: decided["at"].as_str()?.to_owned(),
            // A `decided` event has it only when the run stays put.
            until: of(decided, "until")?,
        })
    }

    /// How long the run still waits.
    fn left(&self) -> Duration {
        let until = salsa_ipc::time::parse_rfc3339(&self.until).unwrap_or(0);
        Duration::from_secs(until.saturating_sub(salsa_control::store::now()).max(0) as u64)
    }
}

/// What the person answered to a [`Lapse`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LapseAnswer {
    /// The call is sent again: policy decides it afresh, under an approval of its own.
    AskAgain,
    Decline,
}

impl LapseAnswer {
    /// Its word, in the audit and for the runner.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::AskAgain => "ask_again",
            Self::Decline => "decline",
        }
    }
}

/// A run's wait (the model's `wait_for`), as the edge holds it and keeps it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Wait {
    pub(crate) what: String,
    /// The target its check is on, in a run over several targets (none: the run's own).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) target: Option<String>,
    /// A terminal's check: the command that exits 0 once it has come.
    pub(crate) command: Option<String>,
    /// A desktop's check: the part of the screen it looks at (`observe`'s `region` and `space`);
    /// none for the whole screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) region: Option<Value>,
    /// Keys a desktop's check presses before it looks (F5, for a page that doesn't change by
    /// itself).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) press: Option<String>,
    pub(crate) every_s: u64,
    /// When it began, and when it runs out: Unix seconds.
    pub(crate) started: i64,
    pub(crate) deadline: i64,
    /// The next check, Unix seconds.
    pub(crate) next: i64,
    pub(crate) checks: u64,
    /// How long its last check waited its turn, in whole seconds, when that was a second or more:
    /// the instance's checks a second (`[limits] run_checks_per_s`) were taken when it came due.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) turn_waited_s: Option<u64>,
    /// When its last check ended, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last: Option<i64>,
    /// How many checks saw nothing, one after another up to now, as something failed, and what
    /// failed in the last.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) failed: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) failure: Option<String>,
    /// When the first of them ended, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) failing: Option<i64>,
    /// How many waits before it, one after another, ended with nothing seen (`unchanged` or
    /// `blind`): each makes the next more patient ([`patience`]).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) calm: u64,
    /// What a desktop's change differs from: the SHA-256 of what the runner saw there just before
    /// the wait (`saw`), or, where it didn't say, of the first look. With `press`, that is taken
    /// before any key.
    pub(crate) first: Option<String>,
    /// Its end, as the runner was answered: given again to a runner that resumes before saving.
    pub(crate) answer: Option<Value>,
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde's signature")]
fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Wait {
    /// The part of the screen that a desktop's checks look at, and the space it is in: `{x, y,
    /// width, height, space}`.
    fn watched(&self) -> Option<Value> {
        let region = self.region.as_ref()?;
        let mut watched = region.get("region")?.clone();
        watched["space"] = region.get("space").cloned().unwrap_or_default();
        Some(watched)
    }

    /// Takes in what a check that ended at `now` saw: whether its checks began to fail with it,
    /// fail for another reason, or see again.
    fn looked(&mut self, look: &Look, now: i64) -> bool {
        self.last = Some(now);
        if look.failed.is_some() {
            self.failed += 1;
            self.failing.get_or_insert(now);
        } else {
            self.failed = 0;
            self.failing = None;
        }
        std::mem::replace(&mut self.failure, look.failed.clone()) != look.failed
    }

    /// Whether the wait ends at `now` though nothing came, its last check taken in: `blind`, as
    /// Salsa hasn't been able to look for a while, or `unchanged`, as nothing changed for so long
    /// that the model should see whether it waits in the right place (a desktop's: a terminal's
    /// command says what it looks for).
    fn gives_up(&self, now: i64) -> Option<&'static str> {
        if let Some(failing) = self.failing {
            let blind = self.failed >= BLIND_CHECKS
                && now.saturating_sub(failing) >= patience(BLIND_AFTER_S, self.calm);
            return blind.then_some("blind");
        }
        (self.command.is_none() && now >= self.shown_at()).then_some("unchanged")
    }

    /// When a desktop's wait shows its model the screen though nothing changed, Unix seconds.
    fn shown_at(&self) -> i64 {
        self.started
            .saturating_add(patience(UNCHANGED_AFTER_S, self.calm))
    }

    /// When it checks next, its last check ended at `now`: in `check_every`, or sooner once one
    /// failed, and in time for its ends.
    fn next_check(&self, now: i64) -> i64 {
        let every = self.every_s as i64;
        let next = if self.failing.is_some() {
            now.saturating_add(every.min(FAILED_AGAIN_S))
        } else if self.command.is_none() {
            now.saturating_add(every).min(self.shown_at())
        } else {
            now.saturating_add(every)
        };
        next.min(self.deadline).max(now)
    }
}

/// How soon a wait checks again after a check that failed, in seconds, at the latest.
const FAILED_AGAIN_S: i64 = 60;
/// A wait ends once this many checks failed one after another, and for this long: Salsa can't
/// see whether what it waits for has come, which its model hears.
const BLIND_CHECKS: u64 = 3;
const BLIND_AFTER_S: i64 = 180;
/// How long nothing changes before a desktop's wait shows its model the whole screen.
const UNCHANGED_AFTER_S: i64 = 15 * 60;
/// The longest either grows to.
const MOST_PATIENCE_S: i64 = 24 * 3600;
/// How long one check of a desktop's wait may take before it counts as failed; a terminal's has
/// its command's time ([`CHECK_TIMEOUT_MS`]) besides.
const CHECK_TAKES: Duration = Duration::from_secs(60);

/// How long a desktop leaves Salsa's question unanswered before a wait's check of it counts as
/// failed: a busy one may take a while.
const SILENT_MS: u64 = 10_000;

/// `first` seconds, doubled for each of the `calm` waits before this one that saw nothing: a week
/// of a wait asked again each time is some 12 turns.
fn patience(first: i64, calm: u64) -> i64 {
    let doubled = 1_i64 << calm.min(20);
    first.saturating_mul(doubled).min(MOST_PATIENCE_S)
}

/// How many of a run's newest waits, one after another, ended with nothing seen.
fn calm_waits(events: &VecDeque<Value>) -> u64 {
    let ends = events.iter().rev().filter(|e| e["kind"] == "woke");
    ends.take_while(|e| e["detail"]["why"] == "unchanged" || e["detail"]["why"] == "blind")
        .count() as u64
}

/// One run.
pub(crate) struct Run {
    pub(crate) id: String,
    /// The owner's principal id: a person's `u-…`, a service principal's `sp-…` (an embedder's
    /// backend), or `dev`.
    pub(crate) owner: String,
    pub(crate) principal: Principal,
    pub(crate) spec: Spec,
    pub(crate) created_at: i64,
    inner: Mutex<Inner>,
    /// The newest event's sequence number + 1, for followers.
    changed: watch::Sender<u64>,
    stop: CancellationToken,
    /// Cancelled once the run ends, before its sessions close: what their close does to a lease
    /// (a person's control released) is the run's end, not a `lease` event.
    ending: CancellationToken,
    /// Its tool calls so far: each one's JSON-RPC id in its recording.
    calls: std::sync::atomic::AtomicU64,
    /// A person's wake of its wait.
    woken: tokio::sync::Notify,
    /// Where its states go, once the edge keeps it, for its owner to follow.
    stream: std::sync::OnceLock<Arc<crate::events::Events>>,
    /// Its turn to write to the store ([`Run::write`]).
    writes: Arc<tokio::sync::Mutex<()>>,
    /// What its next write does before it writes, for tests that hold a write back.
    #[cfg(test)]
    stall: Mutex<Option<Stall>>,
}

/// What a test does in a run's write, after its snapshot and before it goes to the store; what it
/// gives back is dropped once the write has committed.
#[cfg(test)]
type Stall = Box<dyn FnOnce() -> tokio::sync::oneshot::Sender<()> + Send>;

impl Run {
    /// A new run of `owner`'s, not yet driven.
    pub(crate) fn new(owner: &str, spec: Spec) -> Self {
        let id = salsa_ipc::random_id::<12>("ru-");
        let principal = Principal::Run(Box::new(RunPrincipal::new(&id, owner, &spec.targets())));
        let (changed, _) = watch::channel(0);
        Self {
            id,
            owner: owner.to_owned(),
            principal,
            spec,
            created_at: salsa_control::store::now(),
            inner: Mutex::new(Inner {
                state: State::Starting,
                events: VecDeque::new(),
                first: 0,
                tokens: 0,
                cached: 0,
                handle: None,
                sessions: Vec::new(),
                waiting: None,
                held: None,
                lapse: None,
                lapse_answer: None,
                declined: false,
                again: None,
                ended_at: None,
                stopped_by: None,
                finished: None,
                unread: VecDeque::new(),
                picture: None,
                unrecorded: Vec::new(),
                wait: None,
                said: None,
                kept: 0,
                changes: 0,
                shown: None,
                written: 0,
                kept_row: None,
                told: crate::notify::Told::default(),
                still: Still::default(),
                why: None,
                rights: None,
                provider: None,
            }),
            changed,
            stop: CancellationToken::new(),
            ending: CancellationToken::new(),
            calls: std::sync::atomic::AtomicU64::new(0),
            woken: tokio::sync::Notify::new(),
            stream: std::sync::OnceLock::new(),
            writes: Arc::new(tokio::sync::Mutex::new(())),
            #[cfg(test)]
            stall: Mutex::new(None),
        }
    }

    /// A run the store kept, as it was: `None` for a row the edge can't read.
    fn from_kept(kept: salsa_control::runs::KeptRun) -> Option<Self> {
        let row = kept.row;
        let spec: Spec = serde_json::from_str(&row.spec).ok()?;
        let state = State::of(&row.state)?;
        let principal = Principal::Run(Box::new(RunPrincipal::new(
            &row.id,
            &row.owner,
            &spec.targets(),
        )));
        let events: VecDeque<Value> = kept
            .events
            .iter()
            .filter_map(|(_, e)| serde_json::from_str(e).ok())
            .collect();
        let first = kept.events.first().map_or(0, |(seq, _)| *seq);
        let next = first + events.len() as u64;
        let mut sessions = Vec::new();
        for event in events.iter().filter(|e| e["kind"] == "session") {
            opened(&mut sessions, &spec, &event["detail"]);
        }
        let mut told = crate::notify::Told::default();
        let mut still = Still::default();
        for event in &events {
            told.hears(event);
            still.hears(event);
        }
        let lapse = (state == State::Waiting)
            .then(|| Lapse::of(&events))
            .flatten();
        let (changed, _) = watch::channel(next);
        let unread: VecDeque<Heard> = serde_json::from_str::<Vec<String>>(&row.unread)
            .unwrap_or_default()
            .into_iter()
            .map(|text| Heard {
                text,
                picture: None,
            })
            .collect();
        // What it read from its provider's cache so far is its newest `usage` event's.
        let cached = events
            .iter()
            .rev()
            .find(|e| e["kind"] == "usage")
            .and_then(|e| e["detail"]["cached"].as_u64())
            .unwrap_or_default();
        let wait = row
            .wait
            .as_deref()
            .and_then(|w| serde_json::from_str(w).ok());
        Some(Self {
            id: row.id,
            owner: row.owner,
            principal,
            spec,
            created_at: row.created_at,
            inner: Mutex::new(Inner {
                state,
                events,
                first,
                tokens: row.tokens,
                cached,
                handle: None,
                sessions,
                waiting: None,
                held: None,
                lapse,
                lapse_answer: None,
                declined: false,
                again: None,
                ended_at: row.ended_at,
                stopped_by: row.stopped_by,
                finished: None,
                unread,
                picture: None,
                unrecorded: Vec::new(),
                wait,
                said: None,
                kept: next,
                changes: 0,
                shown: None,
                written: 0,
                kept_row: None,
                told,
                still,
                why: None,
                rights: None,
                provider: None,
            }),
            changed,
            stop: CancellationToken::new(),
            ending: CancellationToken::new(),
            calls: std::sync::atomic::AtomicU64::new(0),
            woken: tokio::sync::Notify::new(),
            stream: std::sync::OnceLock::new(),
            writes: Arc::new(tokio::sync::Mutex::new(())),
            #[cfg(test)]
            stall: Mutex::new(None),
        })
    }

    /// Its row as the store keeps it, and the events the store doesn't have yet: the row, the
    /// events, the oldest kept event's sequence number, and how far the store has it once they
    /// are written.
    fn row(&self) -> (salsa_control::runs::RunRow, Vec<(u64, String)>, u64, Upto) {
        let inner = self.inner();
        let next = inner.first + inner.events.len() as u64;
        let from = inner.kept.max(inner.first);
        let events = inner
            .events
            .iter()
            .skip((from - inner.first) as usize)
            .map(|e| {
                (
                    e.get("seq").and_then(Value::as_u64).unwrap_or_default(),
                    e.to_string(),
                )
            })
            .collect();
        let row = salsa_control::runs::RunRow {
            id: self.id.clone(),
            owner: self.owner.clone(),
            spec: serde_json::to_string(&self.spec).unwrap_or_default(),
            // A run that waits for a confirmation, or opens, is driven again as a running one: its
            // node's start forgets the approvals of the calls parked on it.
            state: inner.state.as_str().to_owned(),
            tokens: inner.tokens,
            created_at: self.created_at,
            ended_at: inner.ended_at,
            stopped_by: inner.stopped_by.clone(),
            unread: serde_json::to_string(
                &inner.unread.iter().map(|h| &h.text).collect::<Vec<_>>(),
            )
            .unwrap_or_else(|_| "[]".into()),
            wait: inner
                .wait
                .as_ref()
                .and_then(|w| serde_json::to_string(w).ok()),
            // What a list on any node shows of it, as it is now.
            card: Some(self.json_of(&inner).to_string()),
        };
        let upto = Upto {
            next,
            changes: inner.changes,
        };
        (row, events, inner.first, upto)
    }

    /// Writes it to the store as it is now: its row and the events the store doesn't have yet,
    /// and with `saved`, its conversation (the runner's [`save`]), in one transaction. Once
    /// written, the store has its events and changes up to its snapshot's.
    ///
    /// Its writes commit in the order their snapshots were taken:
    /// each takes the run's turn before its snapshot,
    /// and its blocking call holds the turn until it has committed, even once its caller is
    /// dropped, as a stop drops the driver in the middle of a [`save`]. Else that save, held up
    /// by a CLI's write lock, could commit the run `running` after [`keep`] wrote its end, and
    /// the next start resumed a run its person had stopped.
    async fn write(&self, db: &crate::db::Db, saved: Option<Vec<u8>>) -> anyhow::Result<()> {
        let turn = self.writes.clone().lock_owned().await;
        let (row, events, first, upto) = self.row();
        let bare = bare(&row);
        let same_row = self.inner().kept_row.as_ref() == Some(&bare);
        #[cfg(test)]
        let stall = self.stall.lock().unwrap_or_else(|e| e.into_inner()).take();
        let written = db
            .run(move |s| {
                let _turn = turn;
                #[cfg(test)]
                let _stalled = stall.map(|stall| stall());
                s.write_run(&row, &events, first, saved.as_deref(), same_row)
            })
            .await;
        if written.is_ok() {
            self.wrote(upto, bare);
        }
        written
    }

    /// The store has it up to `upto`, its row as `row` (its card aside).
    fn wrote(&self, upto: Upto, row: salsa_control::runs::RunRow) {
        let mut inner = self.inner();
        inner.kept_row = Some(row);
        inner.kept = inner.kept.max(upto.next);
        inner.written = inner.written.max(upto.changes);
    }

    /// Whether it changed since the store's last write of it.
    fn unwritten(&self) -> bool {
        let inner = self.inner();
        inner.changes > inner.written
    }

    /// Writes it to the store as a new run, unless its owner has `most` (`[limits] runs`)
    /// going already, on any node ([`salsa_control::Store::claim_run`]): whether it was
    /// written.
    async fn claim(
        &self,
        db: &crate::db::Db,
        most: u32,
        key: Option<StartKey>,
    ) -> anyhow::Result<Claimed> {
        let _turn = self.writes.clone().lock_owned().await;
        let (row, events, first, upto) = self.row();
        let bare = bare(&row);
        let claimed = db
            .run(move |s| s.claim_run(&row, &events, first, most as usize, key.as_ref()))
            .await?;
        if claimed == Claimed::New {
            self.wrote(upto, bare);
        }
        Ok(claimed)
    }

    /// Writes it to the store as it is now, and waits for that: a stop's or a
    /// done's answer says the run ended once the store has its end, so that a person's next start,
    /// on any node, counts it as ended.
    pub(crate) async fn kept_now(&self, db: &crate::db::Db) -> anyhow::Result<()> {
        self.write(db, None).await?;
        Ok(())
    }

    /// An Ask's guide run's first message, before it starts: the question
    /// and the picture sent with it, which its runner hears first. Its `started` event says the
    /// question, so no `message` event does.
    pub(crate) fn asked_first(&self, question: &str, picture: Option<Picture>) {
        self.inner().unread.push_back(Heard {
            text: question.to_owned(),
            picture: picture.map(Arc::new),
        });
    }

    /// Wakes its wait, as a person asks (`run_wake`): whether it was sleeping.
    pub(crate) fn wake(&self) -> bool {
        if self.state() != State::Sleeping {
            return false;
        }
        self.woken.notify_one();
        true
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The recording of its last session on its first target, if it had one: what the page of what
    /// came of it is beside.
    pub(crate) fn recording(&self) -> Option<String> {
        let inner = self.inner();
        let on = |o: &&Opened| o.target == self.spec.target && !o.recording.is_empty();
        inner.sessions.iter().rfind(on).map(|o| o.recording.clone())
    }

    /// The lane its calls run in.
    pub(crate) fn lane(&self) -> String {
        format!("{}/main", self.id)
    }

    pub(crate) fn state(&self) -> State {
        self.inner().state
    }

    /// Adds an event of `kind`, with its words and its kind's own members: its sequence number.
    fn event(&self, kind: &str, text: &str, detail: Value) -> u64 {
        let mut inner = self.inner();
        let seq = push(&mut inner, kind, text, detail).0;
        drop(inner);
        self.notify_changed(Some(seq));
        seq
    }

    fn set_state(&self, state: State) {
        let mut inner = self.inner();
        if !inner.state.ended() {
            inner.state = state;
        }
        drop(inner);
        self.notify_changed(None);
    }

    /// Tells its followers it changed: its newest event's sequence number, when one was added.
    /// Every change of its state is followed by this, so a new state reaches the events stream
    /// here: in order, never an older one after a newer.
    fn notify_changed(&self, seq: Option<u64>) {
        self.inner().changes += 1;
        match seq {
            Some(seq) => {
                self.changed.send_replace(seq + 1);
            }
            None => self.changed.send_modify(|_| {}),
        }
        let Some(stream) = self.stream.get() else {
            return;
        };
        let mut inner = self.inner();
        let state = inner.state;
        if inner.said == Some(state) {
            return;
        }
        inner.said = Some(state);
        let said = json!({"run": self.id, "state": state.as_str(), "target": self.spec.target,
            // A flag, for a webhook carries it: the step's own text is a command.
            "unfinished": self.failed_step_of(&inner).is_some()});
        // Read and said under the run's lock, so that a state read earlier is never said later.
        stream.publish(&self.owner, "run.state", said);
    }

    /// Its states go to `stream` from now on: a run that goes on says the one it is in.
    fn tell(&self, stream: &Arc<crate::events::Events>) {
        if self.stream.set(stream.clone()).is_err() {
            return;
        }
        self.notify_changed(None);
    }

    /// The API's RUN: exactly its members, in order.
    ///
    /// An ended run's is made once and kept: it reads through all the run's events, and an open
    /// page has each of the person's newest runs read again at every change of any of them.
    pub(crate) fn json(&self) -> Value {
        let mut inner = self.inner();
        if !inner.state.ended() {
            return self.json_of(&inner);
        }
        let at = (inner.changes, inner.first + inner.events.len() as u64);
        match &inner.shown {
            Some((then, json)) if *then == at => json.clone(),
            _ => {
                let json = self.json_of(&inner);
                inner.shown = Some((at, json.clone()));
                json
            }
        }
    }

    /// The RUN's `skill`: what [`SkillUse::json`] says of the one it was started from, or of the
    /// newest it picked in a chat; and, once it has ended, whether its person put it right
    /// ([`corrected`]), which the skill could learn.
    fn skill_json(&self, inner: &Inner) -> Value {
        let (mut skill, since) = if let Some(skill) = &self.spec.skill {
            (skill.json(), 0)
        } else if let Some(at) = inner.events.iter().rposition(|e| e["kind"] == "skill") {
            (inner.events[at]["detail"].clone(), at)
        } else {
            return Value::Null;
        };
        let ended = inner.state.ended();
        skill["corrected"] = (ended && corrected(inner.events.iter().skip(since))).into();
        skill
    }

    /// [`Run::json`], of `inner`, its state now.
    fn json_of(&self, inner: &Inner) -> Value {
        let newest = |kind: &str| inner.events.iter().rev().find(|e| e["kind"] == kind);
        let at = |e: &Value| e["at"].clone();
        // While it waits for its person, since that wait began, through a restart that broke it
        // (the notifications' memory: notify::Told); while it sleeps, its `sleeping` event's.
        let waited = match inner.state {
            State::Waiting => inner
                .told
                .held_since()
                .cloned()
                .or_else(|| newest("confirmation").map(at)),
            State::Asking => inner
                .told
                .reply_since()
                .cloned()
                .or_else(|| newest("asking").map(at)),
            State::Sleeping => newest("sleeping").map(at),
            State::Starting | State::Running => inner.told.asked_since().cloned(),
            _ => None,
        };
        // A run held up by its provider: since the first `retrying` event of its newest stretch
        // (the person's messages meanwhile don't end it).
        let retrying = || {
            inner
                .events
                .iter()
                .rev()
                .filter(|e| e["kind"] != "message")
                .take_while(|e| e["kind"] == "retrying")
                .last()
        };
        json!({
            "id": self.id,
            "task": self.spec.task,
            "target": self.spec.target,
            "kind": if self.spec.desktop { "desktop" } else { "terminal" },
            "provider": self.spec.provider,
            "model": self.spec.model,
            "targets": self.spec.targets(),
            "state": inner.state.as_str(),
            "session": inner.handle,
            "sessions": inner.sessions.iter().map(|o| json!({
                "target": o.target,
                "kind": if o.desktop { "desktop" } else { "terminal" },
                "handle": o.handle,
                "recording": o.recording,
            })).collect::<Vec<_>>(),
            "waiting": inner.waiting,
            // An action nobody confirmed in time, on which it stays put.
            "lapsed": inner.lapse.as_ref().map(|l| json!({
                "approval": l.approval, "text": l.text, "at": l.at, "until": l.until,
            })),
            "wait": inner.wait.as_ref().filter(|_| inner.state == State::Sleeping).map(|w| json!({
                "what": w.what,
                "check_every": w.every_s,
                "until": salsa_control::store::rfc3339(w.deadline),
                "next_check": salsa_control::store::rfc3339(w.next),
                "checks": w.checks,
                "turn_waited_s": w.turn_waited_s,
                "region": w.watched(),
                "last_check": w.last.map(salsa_control::store::rfc3339),
                "failed_checks": w.failed,
                "last_failure": w.failure,
                "failing_since": w.failing.map(salsa_control::store::rfc3339),
            })),
            "tokens": inner.tokens,
            "budget": self.spec.budget,
            // Started from a skill, or the newest one it picked in a chat.
            "skill": self.skill_json(inner),
            "created_at": salsa_control::store::rfc3339(self.created_at),
            "ended_at": inner.ended_at.map(salsa_control::store::rfc3339),
            "since": match inner.state {
                State::Retrying => retrying().map(at),
                _ => waited,
            },
            "step": newest("action").map(|e| {
                let text = e["text"].as_str().unwrap_or_default();
                let tool = e["detail"]["tool"].as_str().unwrap_or_default();
                let (text, again) = match again::said(inner.again.as_ref(), tool, text) {
                    Some((act, times)) => (json!(act), json!(times)),
                    None => (json!(text), Value::Null),
                };
                json!({"text": text, "at": e["at"], "still_from": inner.still.from, "again": again})
            }),
            // What the model answered in words, which waits for the person:
            // a run's card shows it, so that an answer reads
            // as one.
            "answer": (inner.state == State::Asking)
                .then(|| newest("model"))
                .flatten()
                .map(|e| e["text"].clone()),
            "summary": inner
                .state
                .ended()
                .then(|| newest("ended"))
                .flatten()
                .map(|e| e["text"].clone()),
            // Why a failed run failed, when the edge knows:
            // its card says whose it is to mend.
            "ended_reason": (inner.state == State::Failed)
                .then(|| newest("ended"))
                .flatten()
                .and_then(|e| e["detail"]["why"].as_str())
                .map(str::to_owned),
            // A run that says it is done, whose word a person takes from its card.
            "failed_step": self.failed_step_of(inner),
        })
    }

    /// The last change that failed of a run that is done, its agent says: such a run ended
    /// unfinished. Its row, what tells its person of its end (`crate::notify`) and its last
    /// `run.state` event (`unfinished`) all go by this.
    fn failed_step_of(&self, inner: &Inner) -> Option<Value> {
        (inner.state == State::Done)
            .then(|| failed_step(&inner.events, &self.spec.target))
            .flatten()
    }

    /// Whether it stays put on an action nobody confirmed in time.
    pub(crate) fn lapsed(&self) -> Option<Lapse> {
        self.inner().lapse.clone()
    }

    /// Answers its lapsed action, as its person (`by`) asks: whether it still stayed put on one.
    /// A decline is a step of the run; asked again, the call's own steps say so.
    pub(crate) fn answer_lapse(&self, state: &AppState, by: &str, answer: LapseAnswer) -> bool {
        let (lapse, seq) = {
            let mut inner = self.inner();
            if inner.state != State::Waiting {
                return false;
            }
            let Some(lapse) = inner.lapse.take() else {
                return false;
            };
            inner.lapse_answer = Some(answer);
            inner.state = State::Running;
            let seq = (answer == LapseAnswer::Decline).then(|| {
                let detail = json!({"approval": lapse.approval, "decision": "declined"});
                push(&mut inner, "decided", "declined", detail).0
            });
            (lapse, seq)
        };
        self.notify_changed(seq);
        self.woken.notify_one();
        state.audit.append(
            by,
            &self.id,
            salsa_control::audit::Event::RunLapseAnswered {
                approval: lapse.approval,
                answer: answer.as_str().to_owned(),
            },
        );
        tracing::info!(run = %self.id, answer = answer.as_str(), "a lapsed action answered");
        true
    }

    /// Whether its last change is one that nobody confirmed in time.
    pub(crate) fn last_change_lapsed(&self) -> bool {
        failed_step(&self.inner().events, &self.spec.target)
            .is_some_and(|step| step["unanswered"] == true)
    }

    /// Whether nobody came in time for something it needed its person for, nor since.
    pub(crate) fn nobody_came(&self) -> bool {
        self.inner().told.nobody_came()
    }

    /// Whether it is done, its agent says, though its last change failed.
    pub(crate) fn done_unfinished(&self) -> bool {
        self.failed_step_of(&self.inner()).is_some()
    }

    /// The events after `after` (a sequence number, or none for all), waiting up to `wait` for
    /// one when there are none and the run hasn't ended: the events, and the next `after`.
    pub(crate) async fn events_after(
        &self,
        after: Option<u64>,
        wait: Duration,
    ) -> (Vec<Value>, u64) {
        let mut changed = self.changed.subscribe();
        let read = |run: &Self| {
            let inner = run.inner();
            let next = inner.first + inner.events.len() as u64;
            let from = after.map_or(0, |a| a.saturating_add(1)).max(inner.first);
            let events: Vec<Value> = inner
                .events
                .iter()
                .skip((from - inner.first).min(inner.events.len() as u64) as usize)
                .cloned()
                .collect();
            (events, next.saturating_sub(1), inner.state.ended())
        };
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let (events, last, ended) = read(self);
            if !events.is_empty() || ended {
                return (events, last.max(after.unwrap_or(0)));
            }
            if tokio::time::timeout_at(deadline, changed.changed())
                .await
                .is_err()
            {
                return (events, after.unwrap_or(last));
            }
        }
    }

    /// Asks the run to stop: once.
    pub(crate) fn stop(&self, by: &str) -> bool {
        let mut inner = self.inner();
        if inner.state.ended() || inner.stopped_by.is_some() || inner.finished.is_some() {
            return false;
        }
        inner.stopped_by = Some(by.to_owned());
        drop(inner);
        self.stop.cancel();
        true
    }

    /// Ends a run that waits for its person's reply (`asking`) done, as they ask (`run_done`): its
    /// answer, the model's newest words, is its summary. Whether it was asking, with no message of
    /// theirs waiting: it ends as a stop does, its approvals withdrawn and its sessions closed.
    pub(crate) fn finish(&self) -> bool {
        let mut inner = self.inner();
        if inner.state != State::Asking
            || inner.stopped_by.is_some()
            || inner.finished.is_some()
            || !inner.unread.is_empty()
        {
            return false;
        }
        let answer = newest_words(&inner);
        inner.finished = Some(answer.unwrap_or_default());
        drop(inner);
        self.stop.cancel();
        true
    }

    /// What it asks its person, while it waits for their reply: the question's number and words.
    pub(crate) fn question(&self) -> Option<(u64, Option<String>)> {
        let inner = self.inner();
        (inner.state == State::Asking)
            .then(|| Some((question(&inner)?, newest_words(&inner))))
            .flatten()
    }

    /// The model says `question`, and the run waits for the reply.
    #[cfg(test)]
    pub(crate) fn asks_for_test(&self, question: &str) {
        self.event("model", question, json!({}));
        self.set_state(State::Asking);
    }

    /// Whether it still waits for the reply to its question `number`.
    pub(crate) fn asks(&self, number: u64) -> bool {
        self.question().is_some_and(|(n, _)| n == number)
    }

    /// Its name in a message: its task's first line, clipped.
    pub(crate) fn name(&self) -> String {
        crate::notify::name_of(&self.spec.task)
    }

    /// Waits until the run has ended, for at most `wait`.
    pub(crate) async fn ended(&self, wait: Duration) -> bool {
        let mut changed = self.changed.subscribe();
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            if self.state().ended() {
                return true;
            }
            if tokio::time::timeout_at(deadline, changed.changed())
                .await
                .is_err()
            {
                return self.state().ended();
            }
        }
    }
}

/// How the edge starts runners: the supervisor's children, or, for tests, a task of its own.
#[derive(Clone)]
pub(crate) enum Spawner {
    Supervisor,
    #[cfg(test)]
    InProcess,
}

/// The edge's runs.
pub(crate) struct Runs {
    runs: Mutex<VecDeque<Arc<Run>>>,
    pub(crate) egress: Option<Arc<dyn Egress>>,
    spawner: Spawner,
    /// The runners a dead edge kept, by their runs' ids, until [`restore`] drives their runs.
    adopted: Mutex<std::collections::HashMap<String, IpcSocket>>,
    /// Each caller's clips to transcribe, by the same providers.
    pub(crate) speech: crate::speech_api::Rate,
    /// This node's turns of the waiting runs' checks.
    pub(crate) turns: Turns,
    /// The jobs of this node's checks that ended, whose records go next.
    pub(crate) ended: Ended,
}

/// The jobs of a node's checks of waiting runs that ended.
/// No call names one again, so rather than kept 60
/// days, its record goes in the transaction of the next job's record ([`crate::api::start_job`]),
/// or as its wait ends; a kill doesn't stop one. At most one a waiting run.
#[derive(Debug, Default)]
pub(crate) struct Ended(Mutex<Vec<String>>);

impl Ended {
    fn add(&self, job: String) {
        self.jobs().push(job);
    }

    /// The jobs, taken: given back if their records stay.
    pub(crate) fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.jobs())
    }

    /// Gives back `jobs`, whose records stayed.
    pub(crate) fn give_back(&self, jobs: Vec<String>) {
        self.jobs().extend(jobs);
    }

    /// Whether `job` is one of them.
    pub(crate) fn has(&self, job: &str) -> bool {
        self.jobs().iter().any(|j| j == job)
    }

    fn jobs(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The turns of a node's checks of waiting runs: the
/// instance's `[limits] run_checks_per_s`, shared out among the nodes up, spaced evenly and given
/// in the order the checks came due. A check due while they are taken waits its turn, so that a
/// thousand runs that wait can't make the store the thing that gives out.
#[derive(Debug, Default)]
pub(crate) struct Turns {
    /// When the next turn is free.
    next: Mutex<Option<tokio::time::Instant>>,
}

impl Turns {
    /// Waits for a check's turn at `per_s` checks a second: how long it waited.
    pub(crate) async fn take(&self, per_s: f64) -> Duration {
        let now = tokio::time::Instant::now();
        let at = {
            let mut next = self.next.lock().unwrap_or_else(|e| e.into_inner());
            let at = next.map_or(now, |n| n.max(now));
            *next = Some(at + Duration::from_secs_f64(1.0 / per_s.max(1e-3)));
            at
        };
        tokio::time::sleep_until(at).await;
        at - now
    }
}

impl Runs {
    pub(crate) fn new(egress: Option<Arc<dyn Egress>>, spawner: Spawner) -> Self {
        Self {
            runs: Mutex::new(VecDeque::new()),
            egress,
            spawner,
            adopted: Mutex::new(std::collections::HashMap::new()),
            speech: crate::speech_api::Rate::default(),
            turns: Turns::default(),
            ended: Ended::default(),
        }
    }

    /// Takes on the runner of the run `run`, which a dead edge kept, on its channel `socket`
    /// (an agent run's runner survives an edge restart): [`restore`] drives the run on it.
    pub(crate) fn adopt(&self, run: String, socket: IpcSocket) {
        tracing::info!(run, "runner adopted");
        self.adopted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(run, socket);
    }

    /// The adopted runner of the run `run`, taken once.
    fn adopted(&self, run: &str) -> Option<IpcSocket> {
        self.adopted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(run)
    }

    fn all(&self) -> std::sync::MutexGuard<'_, VecDeque<Arc<Run>>> {
        self.runs.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The run `id` of `owner`.
    pub(crate) fn get(&self, owner: &str, id: &str) -> Option<Arc<Run>> {
        self.all()
            .iter()
            .find(|r| r.id == id && r.owner == owner)
            .cloned()
    }

    /// `owner`'s runs, newest first.
    pub(crate) fn of(&self, owner: &str) -> Vec<Arc<Run>> {
        self.all()
            .iter()
            .rev()
            .filter(|r| r.owner == owner)
            .cloned()
            .collect()
    }

    /// The run on this node that has `target`'s desktop before `run`: one with a session on it, or
    /// one started earlier that opens it first.
    fn on_desk(&self, run: &Run, target: &str) -> Option<Arc<Run>> {
        let all: Vec<Arc<Run>> = self.all().iter().cloned().collect();
        let mine = all.iter().position(|r| r.id == run.id);
        all.iter()
            .enumerate()
            .filter(|(_, r)| r.id != run.id && r.spec.guide.is_none())
            .find(|(at, r)| {
                let inner = r.inner();
                let next = inner.sessions.is_empty() && r.spec.target == target;
                !inner.state.ended()
                    && (inner.sessions.iter().any(|o| o.target == target)
                        || (next && Some(*at) < mine))
            })
            .map(|(_, r)| r.clone())
    }

    /// Whether this node holds the run `id`, whoever's it is.
    pub(crate) fn holds(&self, id: &str) -> bool {
        self.all().iter().any(|r| r.id == id)
    }

    /// Whether a run the edge has is the one whose principal is `principal`.
    pub(crate) fn has_principal(&self, principal: &str) -> bool {
        self.all().iter().any(|r| r.principal.id() == principal)
    }

    /// Asks every run of `owner`'s that is going to stop, as `by`: how many.
    pub(crate) fn stop_all_of(&self, owner: &str, by: &str) -> usize {
        self.of(owner).iter().filter(|r| r.stop(by)).count()
    }

    /// Keeps `run` in memory: the ended runs beyond [`KEEP_RUNS`] go from memory, oldest first
    /// (the store keeps them: a list or a follower reads them there).
    fn add(&self, run: &Arc<Run>) {
        let mut all = self.all();
        all.push_back(run.clone());
        while all.len() > KEEP_RUNS {
            match all.iter().position(|r| r.state().ended()) {
                Some(i) => {
                    all.remove(i);
                }
                None => break,
            }
        }
    }

    /// Starts a run for `owner` (`u-…` or `dev`): it, already driven. Refused while
    /// `[limits] runs` of theirs are going, on any node: the store counts them as
    /// it writes the run.
    pub(crate) async fn start(
        &self,
        state: &AppState,
        owner: &str,
        spec: Spec,
        key: Option<StartKey>,
    ) -> Result<Arc<Run>, NotStarted> {
        self.begin(state, Arc::new(Run::new(owner, spec)), key)
            .await
    }

    /// Starts `run`, made with [`Run::new`] and not yet driven: [`Runs::start`]'s, for a caller
    /// that needs its principal first (an Ask's decision). In a task of its own: a caller that
    /// goes while the store writes the run (its connection cut) leaves a run that is driven, which
    /// a start with the same `key` then finds.
    pub(crate) async fn begin(
        &self,
        state: &AppState,
        run: Arc<Run>,
        key: Option<StartKey>,
    ) -> Result<Arc<Run>, NotStarted> {
        let state = state.clone();
        let held = crate::placement::held_now();
        let begun = crate::placement::with_held(held, async move {
            state.runs.begin_here(&state, run, key).await
        });
        tokio::spawn(begun)
            .await
            .unwrap_or_else(|e| Err(NotStarted::Store(anyhow::anyhow!("the run's start: {e}"))))
    }

    /// [`Runs::begin`], in its task.
    async fn begin_here(
        &self,
        state: &AppState,
        run: Arc<Run>,
        key: Option<StartKey>,
    ) -> Result<Arc<Run>, NotStarted> {
        let owner = run.owner.as_str();
        let mut detail = json!({
            "target": run.spec.target,
            "targets": run.spec.targets(),
            "provider": run.spec.provider,
            "model": run.spec.model,
        });
        // A run from a skill names it, its version and its inputs.
        if let Some(skill) = &run.spec.skill {
            detail["skill"] = skill.json();
        }
        // An Ask names the session it is on, and the picture sent with
        // the question, if one was.
        if let Some(guide) = &run.spec.guide {
            let picture = run
                .inner()
                .unread
                .front()
                .and_then(|h| h.picture.as_ref())
                .map(|p| p.json());
            detail["guide"] = json!({"session": guide.session, "picture": picture});
        }
        run.event("started", &run.spec.task, detail);
        let most = state.config.targets.limits.runs;
        match run.claim(&state.db, most, key).await {
            Ok(Claimed::New) => {}
            Ok(Claimed::TooMany) => return Err(NotStarted::TooMany(most)),
            Ok(Claimed::Before(keyed)) => return Err(NotStarted::Before(keyed)),
            Err(e) => return Err(NotStarted::Store(e)),
        }
        self.add(&run);
        run.tell(&state.events);
        state.audit.append(
            owner,
            &run.id,
            salsa_control::audit::Event::RunStarted {
                target: run.spec.target.clone(),
                also: run.spec.also.iter().map(|t| t.name.clone()).collect(),
                provider: run.spec.provider.clone(),
                model: run.spec.model.clone(),
                skill: run.spec.skill.as_ref().map(|k| (k.name.clone(), k.version)),
            },
        );
        tracing::info!(run = %run.id, owner, target = %run.spec.target, provider = %run.spec.provider, "run started");
        keep(state, &run);
        crate::notify::follow(state, &run, None);
        let (state, driven) = (state.clone(), run.clone());
        // A run another node placed here takes the place held for it to its
        // first desktop.
        let held = crate::placement::held_now();
        tokio::spawn(crate::placement::with_held(held, async move {
            drive(state, driven, Runner::New).await
        }));
        Ok(run)
    }
}

/// Adds the session a `session` event's `detail` names to `sessions`.
fn opened(sessions: &mut Vec<Opened>, spec: &Spec, detail: &Value) {
    let s = |k: &str| detail.get(k).and_then(Value::as_str).unwrap_or_default();
    let target = match s("target") {
        "" => spec.target.clone(),
        named => named.to_owned(),
    };
    sessions.push(Opened {
        desktop: detail
            .get("desktop")
            .and_then(Value::as_bool)
            .unwrap_or(spec.desktop),
        target,
        handle: s("handle").to_owned(),
        recording: s("recording").to_owned(),
    });
    if sessions.len() > KEEP_SESSIONS {
        sessions.remove(0);
    }
}

/// `row` without its card: what [`Run::write`] compares with the row it wrote last.
fn bare(row: &salsa_control::runs::RunRow) -> salsa_control::runs::RunRow {
    salsa_control::runs::RunRow {
        card: None,
        ..row.clone()
    }
}

/// How long [`keep`] waits after a change before it writes: what changes meanwhile is the same
/// write, and the runner's [`save`], which follows its model's answer at once, writes the answer's
/// events itself.
const KEEP_AFTER: Duration = Duration::from_millis(100);

/// How long [`keep`] waits before it writes an ended run again, after a write the store refused.
const KEEP_AGAIN: Duration = Duration::from_secs(1);

/// Keeps `run` in the store as it changes, until it has ended and that is kept: its row, and the
/// events the store doesn't have yet. Its writes follow one another and the runner's saves, each
/// of the run as it is then ([`Run::write`]), so that a burst of events is one write, and a change
/// a save wrote isn't written again. A write that fails is tried again at the next change, and
/// an ended run's, which changes no more, a [`KEEP_AGAIN`] later. Each write wakes its owner's
/// Inbox's poll.
fn keep(state: &AppState, run: &Arc<Run>) {
    let (db, run, shutdown) = (state.db.clone(), run.clone(), state.shutdown.clone());
    let changes = state.changes.clone();
    let mut changed = run.changed.subscribe();
    tokio::spawn(async move {
        loop {
            changed.borrow_and_update();
            // What changes as the edge stops is [`flush`]'s to write.
            if run.unwritten() && !run.state().ended() {
                tokio::select! {
                    () = tokio::time::sleep(KEEP_AFTER) => {}
                    () = shutdown.cancelled() => return,
                }
            }
            if run.unwritten() {
                match run.write(&db, None).await {
                    // Its owner's Inbox reads it again.
                    Ok(_) => changes.changed(&run.owner),
                    Err(e) => {
                        tracing::warn!(run = %run.id, "keeping the run: {e:#}");
                        if run.state().ended() {
                            tokio::select! {
                                () = tokio::time::sleep(KEEP_AGAIN) => continue,
                                () = shutdown.cancelled() => return,
                            }
                        }
                    }
                }
            }
            if run.state().ended() && !run.unwritten() {
                return;
            }
            tokio::select! {
                changed = changed.changed() => if changed.is_err() { return; },
                () = shutdown.cancelled() => return,
            }
        }
    });
}

/// Writes each sleeping run's row as the edge stops: its
/// checks since its last write, which a wait makes at most once a [`KEEP_CHECKS_EVERY`], so that
/// the next start goes on with their count; and each run that changed since its last write, whose
/// [`keep`] waited to write it; and deletes the records of the checks' jobs that
/// ended ([`Ended`]), which the next start doesn't know. Within `deadline`, the shutdown's grace.
pub(crate) async fn flush(state: &AppState, deadline: tokio::time::Instant) {
    if tokio::time::timeout_at(deadline, forget_ended(state))
        .await
        .is_err()
    {
        tracing::warn!(
            "the ended checks' jobs' records weren't deleted within the shutdown's grace"
        );
    }
    let unkept: Vec<_> = state
        .runs
        .all()
        .iter()
        .filter(|run| run.state() == State::Sleeping || run.unwritten())
        .cloned()
        .collect();
    let writes =
        futures_util::future::join_all(unkept.iter().map(|run| run.write(&state.db, None)));
    match tokio::time::timeout_at(deadline, writes).await {
        Ok(written) => {
            for (run, result) in unkept.iter().zip(written) {
                if let Err(e) = result {
                    tracing::warn!(run = %run.id, "keeping the run as the edge stops: {e:#}");
                }
            }
        }
        Err(_) => tracing::warn!(
            runs = unkept.len(),
            "the runs weren't all kept within the shutdown's grace"
        ),
    }
}

/// Reads the runs the store kept, before the edge serves: each of this node's
/// that hadn't ended goes on, however many, on the runner a dead edge kept, adopted
/// ([`Runs::adopt`]), or else on its runner started again with `resume` (a `resumed` event says
/// so). Two reads, whatever their number, and one more for each that waited for a confirmation
/// ([`held`]): the ended ones stay in the store, where a
/// list or a follower reads them. A run that waited for a confirmation goes on running: the
/// node's start forgot the approvals of the calls parked on it, so its model hears that the held
/// call didn't run, and calls it again if it should; an adopted runner calls it again itself. An adopted runner whose run doesn't go
/// on is killed.
pub(crate) async fn restore(state: &AppState) {
    let kept = match state.db.run(|s| s.going_runs()).await {
        Ok(kept) => kept,
        Err(e) => {
            tracing::error!("reading the kept runs: {e:#}");
            Vec::new()
        }
    };
    let mut going = 0;
    for kept in kept {
        let held = held(state, &kept).await;
        going += usize::from(go_on(state, kept, held));
    }
    if going > 0 {
        tracing::info!(count = going, "runs resumed");
    }
    let left: Vec<String> =
        std::mem::take(&mut *state.runs.adopted.lock().unwrap_or_else(|e| e.into_inner()))
            .into_keys()
            .collect();
    for run in left {
        tracing::warn!(run, "an adopted runner's run doesn't go on: killing it");
        state.supervisor.kill(&run);
    }
}

/// Drives the runs `ids`, which this node took on from a node it gave up, as
/// a restart goes on with its own ([`restore`]): each read from the store, with a `resumed` event,
/// its wait kept, and what it said it waited for before not news again. One it holds already, or
/// that ended meanwhile, is left.
pub(crate) async fn take_over(state: &AppState, ids: &[String]) {
    let mut going = 0;
    for id in ids {
        if state.runs.holds(id) {
            continue;
        }
        let read = id.clone();
        match state.db.run(move |s| s.kept_run(&read)).await {
            Ok(Some(kept)) if salsa_control::runs::GOING.contains(&kept.row.state.as_str()) => {
                let held = held(state, &kept).await;
                if go_on(state, kept, held) {
                    going += 1;
                }
            }
            Ok(_) => {}
            Err(e) => tracing::error!(run = %id, "reading a run taken on: {e:#}"),
        }
    }
    if going > 0 {
        tracing::info!(count = going, "runs taken on from a node given up, resumed");
    }
}

/// Whether `kept` waited for its person's confirmation of a call that never ran, as its runner kept
/// it with its conversation ([`crate::runner::HELD`]): the run's state alone doesn't say so, since
/// a call confirmed and run a moment before a crash may leave it as it was.
async fn held(state: &AppState, kept: &salsa_control::runs::KeptRun) -> bool {
    if kept.row.state != State::Waiting.as_str() {
        return false;
    }
    let id = kept.row.id.clone();
    let saved = match state.db.run(move |s| s.conversation(&id)).await {
        Ok(saved) => saved.unwrap_or_default(),
        Err(e) => {
            tracing::warn!(run = %kept.row.id, "reading the run's conversation: {e:#}");
            return false;
        }
    };
    serde_json::from_slice::<Value>(&saved)
        .is_ok_and(|saved| saved.get(crate::runner::HELD).is_some())
}

/// Goes on with `kept`, a run of this node's read from the store that hadn't ended: whether it
/// could be read. `held`: whether a call of its waited for a confirmation, and never ran.
fn go_on(state: &AppState, kept: salsa_control::runs::KeptRun, held: bool) -> bool {
    let id = kept.row.id.clone();
    let Some(run) = Run::from_kept(kept) else {
        tracing::warn!(run = %id, "a kept run the edge can't read: left as it is");
        return false;
    };
    let run = Arc::new(run);
    state.runs.all().push_back(run.clone());
    let adopted = state.runs.adopted(&id);
    match adopted {
        // Its runner went on: nothing of the run starts again, and nothing it said is news.
        Some(_) => {
            let next = {
                let inner = run.inner();
                inner.first + inner.events.len() as u64
            };
            crate::notify::follow(state, &run, next.checked_sub(1));
        }
        None => {
            resume(state, &run, held);
        }
    }
    run.tell(&state.events);
    // A run whose owner a kill holds (an embedder's service principal) stops, as a kill
    // stops its runs at work: its own principal's calls wouldn't be refused.
    if state.kills.in_force(&run.owner).is_some() {
        run.stop("a kill");
    }
    keep(state, &run);
    let (state, driven) = (state.clone(), run.clone());
    let runner = match adopted {
        Some(socket) => Runner::Adopted(socket),
        None => Runner::Resumed,
    };
    tokio::spawn(async move { drive(state, driven, runner).await });
    true
}

/// The API's RUN of a run the store kept (one whose row has no card, written before
/// cards were), as it was when it was written: `None` for a row the edge can't read.
pub(crate) fn json_of_kept(kept: salsa_control::runs::KeptRun) -> Option<Value> {
    Run::from_kept(kept).map(|run| run.json())
}

/// Marks `run`, read from the store unended, as going on: a `resumed` event, from which its
/// notifications go on. What it said before isn't news, and neither is what it
/// waited for then and says again once its runner has started again: the follower's task. The event
/// says whether what waited for the person's confirmation is gone, and didn't run (`held`).
fn resume(state: &AppState, run: &Arc<Run>, held: bool) -> tokio::task::JoinHandle<()> {
    {
        let mut inner = run.inner();
        // Nor does one that stays put on a lapsed action start before its person answers.
        if inner.state != State::Sleeping && inner.lapse.is_none() {
            inner.state = State::Starting;
        }
    }
    let detail = if held {
        json!({"held": true})
    } else {
        json!({})
    };
    let seq = run.event("resumed", "", detail);
    crate::notify::follow(state, run, Some(seq))
}

#[cfg(test)]
impl Runs {
    /// A run of `owner`'s that nothing drives, kept as a started one is: for tests of what stops
    /// a person's runs. Who asked it to stop, if anyone, is [`Run::stop_asked_by`].
    pub(crate) fn keep_for_test(&self, owner: &str, spec: Spec) -> Arc<Run> {
        let run = Arc::new(Run::new(owner, spec));
        self.add(&run);
        run
    }

    /// A run of `owner`'s that said `question` and waits for the reply, that nothing drives.
    pub(crate) fn asking_for_test(&self, owner: &str, question: &str) -> Arc<Run> {
        let run = Arc::new(Run::new(
            owner,
            Spec {
                task: "Look at the host".into(),
                target: "dev-ssh".into(),
                desktop: false,
                about: String::new(),
                also: Vec::new(),
                provider: "claude".into(),
                kind: "anthropic".into(),
                model: "claude-opus-5-5".into(),
                budget: 1000,
                skill: None,
                guide: None,
            },
        ));
        run.event("model", question, json!({}));
        run.set_state(State::Asking);
        self.add(&run);
        run
    }

    /// A run of `owner`'s that nothing drives, started as [`Runs::start`] starts one (written to
    /// the store, counted, and kept there as it changes), in `state` (what another
    /// node lists and follows).
    pub(crate) async fn started_for_test(
        &self,
        state: &AppState,
        owner: &str,
        spec: Spec,
        now: State,
    ) -> Arc<Run> {
        let run = Arc::new(Run::new(owner, spec));
        run.event("started", &run.spec.task, json!({}));
        run.inner().state = now;
        let claimed = run.claim(&state.db, 16, None).await.unwrap();
        assert_eq!(claimed, Claimed::New, "under the most");
        self.add(&run);
        keep(state, &run);
        run
    }
}

#[cfg(test)]
impl Run {
    pub(crate) fn stop_asked_by(&self) -> Option<String> {
        self.inner().stopped_by.clone()
    }

    /// Ends it `done`, as its driver would.
    pub(crate) fn end_for_test(&self) {
        self.inner().ended_at = Some(salsa_control::store::now());
        self.set_state(State::Done);
    }

    /// Adds an event, as its driver would.
    pub(crate) fn event_for_test(&self, kind: &str, text: &str) -> u64 {
        self.event(kind, text, json!({}))
    }
}

/// Why [`Runs::start`] started nothing.
#[derive(Debug)]
pub(crate) enum NotStarted {
    /// The person has this many runs going (`[limits] runs`), on any node.
    TooMany(u32),
    /// An earlier start of theirs, on any node, came with the same key.
    Before(Keyed),
    /// The store couldn't count them, or write the run.
    Store(anyhow::Error),
}

/// Adds an event to `inner`: its sequence number, and the event.
fn push(inner: &mut Inner, kind: &str, text: &str, detail: Value) -> (u64, Value) {
    let seq = inner.first + inner.events.len() as u64;
    let event = json!({
        "seq": seq,
        "at": rfc3339_ms(salsa_control::store::now_ms()),
        "kind": kind,
        "text": clip(&plain(text)),
        "detail": detail,
    });
    inner.told.hears(&event);
    inner.still.hears(&event);
    inner.events.push_back(event.clone());
    if inner.events.len() > KEEP_EVENTS {
        inner.events.pop_front();
        inner.first += 1;
    }
    (seq, event)
}

/// Why [`message`] refused a message.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Unsaid {
    /// The run has ended, or is ending.
    Ended,
    /// [`MAX_UNREAD`] messages wait for the model already.
    Full,
    /// It was the reply to a question that has been answered since.
    Answered,
}

/// The number of the question a run that asks waits on: the sequence number of the newest thing
/// said, by the model or its person. A restart asks the same question again under the same number.
fn question(inner: &Inner) -> Option<u64> {
    let said = |e: &&Value| e["kind"] == "model" || e["kind"] == "message";
    inner.events.iter().rev().find(said)?["seq"].as_u64()
}

/// The model's newest words among a run's kept events.
fn newest_words(inner: &Inner) -> Option<String> {
    let said = inner.events.iter().rev().find(|e| e["kind"] == "model")?;
    said["text"].as_str().map(str::to_owned)
}

/// The person's message `text` to `run`: it waits for the model's next turn, as a `message`
/// event (which is the answer), audited and recorded. A run that waits for the person's reply
/// goes on with it. An Ask's may come with a `picture` of their screen,
/// which its event names by its size and digest. One that is the reply `to` a question
/// ([`Run::question`]) is taken while the run waits on that question alone.
pub(crate) fn message(
    state: &AppState,
    run: &Arc<Run>,
    text: &str,
    picture: Option<Picture>,
    to: Option<u64>,
) -> Result<Value, Unsaid> {
    let detail = match &picture {
        Some(p) => json!({"picture": p.json()}),
        None => json!({}),
    };
    let mut body = json!({ "text": text });
    if let Some(p) = &picture {
        body["picture"] = p.json();
    }
    let body = serde_json::to_vec(&body).unwrap_or_default();
    let (seq, event, reply, handle) = {
        let mut inner = run.inner();
        if inner.state.ended() || inner.stopped_by.is_some() || inner.finished.is_some() {
            return Err(Unsaid::Ended);
        }
        if to.is_some() && (inner.state != State::Asking || question(&inner) != to) {
            return Err(Unsaid::Answered);
        }
        if inner.unread.len() >= MAX_UNREAD {
            return Err(Unsaid::Full);
        }
        inner.unread.push_back(Heard {
            text: text.to_owned(),
            picture: picture.map(Arc::new),
        });
        if inner.state == State::Asking {
            inner.state = State::Running;
        }
        let (seq, event) = push(&mut inner, "message", text, detail);
        let reply = serde_json::to_vec(&event).unwrap_or_default();
        (seq, event, reply, inner.handle.clone())
    };
    run.notify_changed(Some(seq));
    record_or_keep(state, run, handle, body, reply);
    state.audit.append(
        &run.owner,
        &run.id,
        salsa_control::audit::Event::RunMessage {
            chars: text.chars().count() as u64,
        },
    );
    tracing::info!(run = %run.id, "run message");
    Ok(event)
}

/// Records a message of the person's on the run's session, `handle` when the message was taken;
/// or keeps it for the run's next one: with no session (before its first opens, while it sleeps,
/// or once the one it had expired), it is recorded once the next opens. An Ask's guide opens none.
///
/// It is kept under the lock a `session_open` takes what is kept under, and only while the run's
/// session is still the one looked for: a session that opened since has taken the others already,
/// so the message is recorded on that one. At most [`MAX_UNREAD`] are kept, the newest.
fn record_or_keep(
    state: &AppState,
    run: &Arc<Run>,
    mut handle: Option<String>,
    body: Vec<u8>,
    reply: Vec<u8>,
) {
    loop {
        if let Some(agent) = handle.as_deref().and_then(|h| state.agents.by_handle(h)) {
            return record_message(run, &agent, &body, &reply);
        }
        if run.spec.guide.is_some() {
            return;
        }
        let mut inner = run.inner();
        if inner.handle == handle {
            if inner.unrecorded.len() >= MAX_UNREAD {
                inner.unrecorded.remove(0);
                tracing::warn!(run = %run.id, "a message kept for the run's recording was dropped");
            }
            inner.unrecorded.push((body, reply));
            return;
        }
        handle = inner.handle.clone();
    }
}

/// A message of the person's in the run's session's recording, as a REST call on it is:
/// `run_message`, its body and its answer.
fn record_message(run: &Run, agent: &Arc<crate::agent::Agent>, body: &[u8], reply: &[u8]) {
    let head = crate::calls::Head {
        api: "rest",
        method: "POST".into(),
        path: format!("/api/v1/runs/{}/messages", run.id),
        tool: "run_message",
        rpc_id: Value::Null,
        run_id: Some(run.lane()),
        traceparent: None,
        arrived: crate::telemetry::spans::Arrived::now(),
    };
    crate::calls::Call::start(agent, head, Some(body)).replied(reply);
}

/// The runner's [`Head::Hear`]: the messages the model hasn't had, `{"messages": […]}`. With
/// `wait`, the run is `asking` until one comes.
async fn hear(run: &Run, wait: bool) -> Vec<u8> {
    let mut changed = run.changed.subscribe();
    loop {
        // What waits, and the run's asking, under one lock with `message`'s: a reply that comes as
        // the run starts to ask finds it asking (and makes it run again), or is taken here.
        let asked = {
            let mut inner = run.inner();
            if !wait || !inner.unread.is_empty() {
                let taken: Vec<Heard> = inner.unread.drain(..).collect();
                // A guide's come with their pictures: its marks are in
                // the newest one's pixels from now on.
                let messages: Vec<Value> = if run.spec.guide.is_some() {
                    if let Some(p) = taken.iter().rev().find_map(|h| h.picture.as_ref()) {
                        inner.picture = Some(p.size);
                    }
                    taken
                        .iter()
                        .map(|h| json!({"text": h.text, "picture": h.picture.as_ref().map(|p| &p.png)}))
                        .collect()
                } else {
                    taken.into_iter().map(|h| Value::String(h.text)).collect()
                };
                return serde_json::to_vec(&json!({ "messages": messages })).unwrap_or_default();
            }
            if inner.state == State::Asking || inner.state.ended() {
                None
            } else {
                inner.state = State::Asking;
                Some(push(&mut inner, "asking", "", json!({})).0)
            }
        };
        if let Some(seq) = asked {
            run.notify_changed(Some(seq));
        }
        // The sender is the run's own: it lives as long as the run.
        if changed.changed().await.is_err() {
            return serde_json::to_vec(&json!({ "messages": [] })).unwrap_or_default();
        }
    }
}

/// The runner's [`Head::Save`]: keeps its conversation. A save past a wait's end ends the wait
/// for good: a runner that resumes from here no longer waits again. One the store refused ends
/// none: a runner that resumes from the conversation kept before is given the wait's end again.
async fn save(state: &AppState, run: &Arc<Run>, data: Vec<u8>) -> Result<Vec<u8>, End> {
    // With the row, so that a conversation always has one to be kept with, and what changed
    // since the last write: the model's answer's events, which [`keep`] then needn't write.
    match run.write(&state.db, Some(data)).await {
        // Its owner's Inbox reads it again.
        Ok(_) => state.changes.changed(&run.owner),
        Err(e) => {
            tracing::warn!(run = %run.id, "saving the run's conversation: {e:#}");
            return Ok(Vec::new());
        }
    }
    let over = {
        let mut inner = run.inner();
        inner.wait.take_if(|w| w.answer.is_some()).is_some()
    };
    if over {
        run.notify_changed(None);
    }
    Ok(Vec::new())
}

/// The runner's [`Head::Load`]: the conversation saved last, or nothing.
async fn load(state: &AppState, run: &Arc<Run>) -> Result<Vec<u8>, End> {
    let id = run.id.clone();
    match state.db.run(move |s| s.conversation(&id)).await {
        Ok(saved) => {
            let mut saved = saved.unwrap_or_default();
            // What was held when the server restarted, its person has declined since.
            if std::mem::take(&mut run.inner().declined)
                && let Ok(mut kept) = serde_json::from_slice::<Map<String, Value>>(&saved)
            {
                kept.insert(crate::runner::DECLINED.into(), true.into());
                saved = serde_json::to_vec(&kept).unwrap_or(saved);
            }
            Ok(saved)
        }
        Err(e) => Err((
            State::Failed,
            format!("reading the run's conversation: {e:#}"),
        )),
    }
}

/// A wait's arguments, checked: what, its target (in a run over several targets), its command, its
/// check_every and its longest wait.
type WaitArgs = (String, Option<String>, Option<String>, u64, u64);

/// `wait_for`'s arguments, checked: or why they aren't, for the model. In a run over several
/// targets, `target` names the one its check is on, which says whether it is a desktop's.
fn wait_of(args: &Value, spec: &Spec, max_wait_s: u64) -> Result<WaitArgs, String> {
    use crate::runner::anthropic::{CHECK_EVERY_S, MAX_COMMAND, MAX_WHAT};
    let named = args.get("target").and_then(Value::as_str);
    let (target, desktop) = if spec.also.is_empty() {
        match named {
            None => (None, spec.desktop),
            Some(name) if name == spec.target => (None, spec.desktop),
            Some(_) => return Err(format!("the run's target is {}", spec.target)),
        }
    } else {
        match named.and_then(|n| spec.desktop_of(n).map(|d| (n, d))) {
            Some((name, desktop)) => (Some(name.to_owned()), desktop),
            None => {
                return Err(format!(
                    "target must name one of the run's targets: {}",
                    spec.targets().join(", ")
                ));
            }
        }
    };
    let what = args
        .get("what")
        .and_then(Value::as_str)
        .map(|w| w.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|w| !w.is_empty() && w.chars().count() <= MAX_WHAT)
        .ok_or_else(|| format!("what must be 1 to {MAX_WHAT} characters"))?;
    let (least, most, _) = CHECK_EVERY_S;
    let every = args
        .get("check_every")
        .and_then(Value::as_u64)
        .filter(|n| (least..=most).contains(n))
        .ok_or_else(|| format!("check_every must be {least} to {most} seconds"))?;
    let until = args
        .get("until")
        .and_then(Value::as_u64)
        .filter(|n| *n >= 1)
        .ok_or("until must be at least 1 second")?
        .min(max_wait_s);
    let command = match (args.get("command").and_then(Value::as_str), desktop) {
        (None, true) => None,
        (Some(_), true) => return Err("command is a terminal's".into()),
        (Some(c), false) if !c.trim().is_empty() && c.chars().count() <= MAX_COMMAND => {
            Some(c.to_owned())
        }
        (_, false) => {
            return Err(format!(
                "a terminal's wait needs command, 1 to {MAX_COMMAND} characters"
            ));
        }
    };
    Ok((what, target, command, every, until))
}

/// The runner's [`Head::Wait`]: the model's `wait_for`, held here. The run's sessions close and
/// it sleeps; at each check it looks ([`check`]) and sleeps again, until the change comes, the
/// wait runs out, or the person wakes it or writes to it. The answer is the wait's end:
/// `{why, checks, waited_s, exit_code, output, check, …}` (`why`: `came`, `over`, `woken`,
/// `message`, `unchanged` or `blind` ([`Wait::gives_up`]), or `refused`: policy holds or denies a
/// terminal's command, so no check can run it),
/// or `{error}` for arguments that aren't a wait's. A wait already kept with the
/// same `what`, `target` and `command` (a resumed runner's) goes on, or gives its end again.
async fn wait(state: &AppState, run: &Arc<Run>, data: &[u8]) -> Result<Vec<u8>, End> {
    let answer = |v: &Value| Ok(serde_json::to_vec(v).unwrap_or_default());
    let args: Value = serde_json::from_slice(data).unwrap_or_default();
    let max_wait_s = u64::from(state.config.targets.limits.run_wait_s);
    let (what, target, command, every, until) = match wait_of(&args, &run.spec, max_wait_s) {
        Ok(parsed) => parsed,
        Err(why) => return answer(&json!({"error": why})),
    };
    let now = salsa_control::store::now();
    let (mut wait, fresh) = {
        let mut inner = run.inner();
        match inner.wait.clone() {
            Some(kept) if kept.what == what && kept.target == target && kept.command == command => {
                if let Some(ended) = &kept.answer {
                    return answer(ended);
                }
                (kept, false)
            }
            _ => {
                let made = Wait {
                    what,
                    target,
                    command,
                    region: args
                        .get("region")
                        .map(|r| json!({"region": r, "space": args.get("space")})),
                    press: args.get("press").and_then(Value::as_str).map(str::to_owned),
                    every_s: every,
                    started: now,
                    deadline: now.saturating_add(until as i64),
                    next: now,
                    checks: 0,
                    turn_waited_s: None,
                    last: None,
                    failed: 0,
                    failure: None,
                    failing: None,
                    calm: calm_waits(&inner.events),
                    // A change since the runner's own look ends the wait at its first.
                    first: args.get("saw").and_then(Value::as_str).map(str::to_owned),
                    answer: None,
                };
                inner.wait = Some(made.clone());
                (made, true)
            }
        }
    };
    // It holds no session while it sleeps (none on any of its targets): what the run still does
    // there stops.
    let principal = run.principal.id().to_owned();
    end_sessions(state, &principal).await;
    run.inner().handle = None;
    if fresh {
        // A wake that came as the last wait ended (its permit kept) isn't one of this wait's. A
        // resumed one keeps it: the person may wake a restored run before its runner waits again.
        let _ = futures_util::FutureExt::now_or_never(run.woken.notified());
    }
    run.set_state(State::Sleeping);
    if fresh {
        let mut detail = json!({
            "until": salsa_control::store::rfc3339(wait.deadline),
            "check_every": wait.every_s,
        });
        if let Some(command) = &wait.command {
            detail["command"] = command.clone().into();
        }
        if let Some(press) = &wait.press {
            detail["press"] = press.clone().into();
        }
        if let Some(region) = wait.watched() {
            detail["region"] = region;
        }
        // In a run over several targets, where it checks, as its actions say where they act.
        let text = match &wait.target {
            Some(target) => {
                detail["target"] = target.clone().into();
                format!("{} on {target}", wait.what)
            }
            None => wait.what.clone(),
        };
        run.event("sleeping", &text, detail);
        tracing::info!(run = %run.id, every_s = wait.every_s, until_s = until, "run sleeping");
    }
    let mut look;
    // Its check's session, kept from one check to the next while they come close together.
    let mut held = None;
    // When its row was last written: a check's count and next time are written at most once a
    // [`KEEP_CHECKS_EVERY`], unless what its card says changes.
    let mut kept_at = tokio::time::Instant::now();
    let why = loop {
        let due = Duration::from_secs((wait.next - salsa_control::store::now()).max(0) as u64);
        let mut why = tokio::select! {
            biased;
            () = run.woken.notified() => "woken",
            () = written_to(run) => "message",
            () = tokio::time::sleep(due) => "check",
        };
        if why == "check" && salsa_control::store::now() >= wait.deadline {
            why = "over";
        }
        // Its turn among the instance's checks a second: a check due while they are taken waits.
        let per_s = f64::from(state.config.targets.limits.run_checks_per_s)
            / state.limits.nodes_up() as f64;
        let turn = state.runs.turns.take(per_s).await;
        let turn_waited_s = (turn >= Duration::from_secs(1)).then_some(turn.as_secs());
        let said = std::mem::replace(&mut wait.turn_waited_s, turn_waited_s) != turn_waited_s;
        let mut eyes = Session {
            state,
            run,
            held: &mut held,
        };
        let takes = if wait.command.is_some() {
            CHECK_TAKES + Duration::from_millis(CHECK_TIMEOUT_MS)
        } else {
            CHECK_TAKES
        };
        look = match tokio::time::timeout(takes, look_with_keys(&mut wait, &mut eyes)).await {
            Ok(look) => look?,
            Err(_) => {
                // Its session, wherever the check left it.
                end_sessions(state, &principal).await;
                held = None;
                Look {
                    failed: Some(format!(
                        "timeout: a check took more than {} s",
                        takes.as_secs()
                    )),
                    ..Look::default()
                }
            }
        };
        wait.checks += 1;
        let said = wait.looked(&look, salsa_control::store::now()) || said;
        let came = match (&look.screen, &wait.first) {
            (Some(screen), Some(first)) => screen != first,
            (Some(screen), None) => {
                wait.first = Some(screen.clone());
                false
            }
            (None, _) => look.exit_code == Some(0),
        };
        if came {
            break "came";
        }
        if look.refused {
            break "refused";
        }
        if why != "check" {
            break why;
        }
        let now = salsa_control::store::now();
        if let Some(why) = wait.gives_up(now) {
            break why;
        }
        wait.next = wait.next_check(now);
        run.inner().wait = Some(wait.clone());
        if said || kept_at.elapsed() >= KEEP_CHECKS_EVERY {
            kept_at = tokio::time::Instant::now();
            run.notify_changed(None);
        }
    };
    if let Some(handle) = held {
        close_check(state, run, &handle).await?;
    }
    forget_ended(state).await;
    let now = salsa_control::store::now();
    let waited = now.saturating_sub(wait.started).max(0);
    let ended = json!({
        "why": why,
        "checks": wait.checks,
        "waited_s": waited,
        "exit_code": look.exit_code,
        "output": look.output,
        "check": look.failed,
        "region": wait.region.is_some(),
        "pressed": wait.press.is_some(),
        "left_s": wait.deadline.saturating_sub(now).max(0),
        "failed_checks": wait.failed,
        "failing_s": wait.failing.map(|since| now.saturating_sub(since).max(0)),
    });
    wait.answer = Some(ended.clone());
    run.inner().wait = Some(wait.clone());
    run.set_state(State::Running);
    let text = match why {
        "came" if wait.command.is_none() => "The screen changed: the agent goes on.",
        "came" => "It came: the agent goes on.",
        "over" => "The wait ran out: the agent goes on.",
        "unchanged" => {
            "Nothing changed for a while: the agent looks whether it waits in the right place."
        }
        "blind" => "Salsa couldn't look: the agent hears that it doesn't know whether it came.",
        "woken" => "You woke it: the agent looks now.",
        "refused" => "Your policy holds or denies its check's command: the agent goes on.",
        _ => "Your message woke it.",
    };
    run.event(
        "woke",
        text,
        json!({"why": why, "checks": wait.checks, "waited_s": waited}),
    );
    tracing::info!(run = %run.id, why, checks = wait.checks, waited_s = waited, "run woke");
    answer(&ended)
}

/// Stays put on the run's lapsed action ([`Lapse`]), if it has one, until the person answers it:
/// their answer; or none once they wrote to the run instead, which its model then hears with what
/// lapsed. Past its time the run ends.
async fn unanswered(state: &AppState, run: &Run) -> Result<Option<LapseAnswer>, End> {
    loop {
        let lapse = {
            let mut inner = run.inner();
            if let Some(answer) = inner.lapse_answer.take() {
                return Ok(Some(answer));
            }
            inner.lapse.clone()
        };
        let Some(lapse) = lapse else {
            return Ok(None);
        };
        tokio::select! {
            biased;
            () = run.woken.notified() => {}
            () = written_to(run) => {
                let mut inner = run.inner();
                // An answer that came with it goes first.
                if inner.lapse_answer.is_none() && inner.lapse.take().is_some() {
                    inner.state = State::Running;
                }
                drop(inner);
                run.notify_changed(None);
            }
            () = tokio::time::sleep(lapse.left()) => {
                // Answered in this very moment: that stands.
                let mut inner = run.inner();
                if inner.lapse.take().is_none() {
                    continue;
                }
                inner.why = Some(WHY_UNANSWERED);
                let waited = u64::from(state.config.targets.limits.run_unanswered_s);
                return Err((
                    State::Failed,
                    clip(&format!(
                        "Nobody answered for {}: {} wasn't done",
                        crate::runner::anthropic::span(waited),
                        lapse.text
                    )),
                ));
            }
        }
    }
}

/// The act its runner sends next on the desktop `args` name is asked for again: it is held only on
/// the screen its model saw. Said of no other call: the next act would be checked in its place.
fn check_again(state: &AppState, run: &Run, args: &Map<String, Value>) {
    let handle = args.get("handle").and_then(Value::as_str);
    if let Some(agent) = handle.and_then(|h| state.agents.by_handle(h)) {
        agent.mcp.asked_again(Some(&run.lane()));
    }
}

/// Resolves once the person has written to the run something the model hasn't had.
async fn written_to(run: &Run) {
    let mut changed = run.changed.subscribe();
    loop {
        if !run.inner().unread.is_empty() {
            return;
        }
        if changed.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

/// What a check of a wait saw: a desktop's screen (its SHA-256), or a terminal command's exit
/// code and output; or what failed (the target down, say), which is no change.
#[derive(Debug, Default)]
struct Look {
    screen: Option<String>,
    exit_code: Option<i64>,
    output: String,
    failed: Option<String>,
    /// Policy held or denied the command: no check will run it, so the wait ends.
    refused: bool,
}

/// How long after a look that differs a check that pressed keys looks again.
const PRESSED_AGAIN: Duration = Duration::from_secs(3);

/// What a wait's check looks with: its session, or a test's page.
trait Eyes {
    /// A look, `wait`'s keys pressed before it if `press`.
    async fn look(&mut self, wait: &Wait, press: bool) -> Result<Look, End>;
    /// Keeps `wait` in the store, now.
    async fn keep(&mut self, wait: &Wait);
}

struct Session<'a> {
    state: &'a AppState,
    run: &'a Arc<Run>,
    held: &'a mut Option<String>,
}

impl Eyes for Session<'_> {
    async fn look(&mut self, wait: &Wait, press: bool) -> Result<Look, End> {
        if press || wait.press.is_none() {
            return check(self.state, self.run, wait, self.held).await;
        }
        let only = Wait {
            press: None,
            ..wait.clone()
        };
        check(self.state, self.run, &only, self.held).await
    }

    async fn keep(&mut self, wait: &Wait) {
        self.run.inner().wait = Some(wait.clone());
        if let Err(e) = self.run.write(&self.state.db, None).await {
            tracing::warn!(run = %self.run.id, "keeping the wait's first look: {e:#}");
        }
    }
}

/// One check's look, with `wait`'s keys if it presses any. A wait that does compares with the
/// screen as its model left it, looked at before any key: a page the model loaded minutes ago may
/// show at the first reload what is waited for, and as the first look that would never change
/// again. That look is kept in the store before the first key, so that a restart between the two
/// doesn't take the reloaded page for it. A page still loading, its keys just pressed, is no
/// change: one that differs is looked at again, with nothing pressed.
async fn look_with_keys(wait: &mut Wait, eyes: &mut impl Eyes) -> Result<Look, End> {
    if wait.press.is_none() {
        return eyes.look(wait, false).await;
    }
    if wait.first.is_none() {
        let look = eyes.look(wait, false).await?;
        if look.screen.is_none() {
            return Ok(look);
        }
        wait.first = look.screen;
        eyes.keep(wait).await;
    }
    let look = eyes.look(wait, true).await?;
    if look.screen.is_none() || look.screen == wait.first {
        return Ok(look);
    }
    tokio::time::sleep(PRESSED_AGAIN).await;
    eyes.look(wait, false).await
}

/// One check of `wait`: a look (the screen, or the command) on its session, as the run. The
/// session is `held`'s, kept from the check before while the checks come at most
/// [`KEEP_SESSION_S`] apart; else one opened now, which stays `held` for the next check or is
/// closed. A held session that ended meanwhile (its target gone, say) is opened again at once; one
/// whose look failed is closed, so the next check starts afresh. The calls are recorded in its
/// recording, and show no step.
async fn check(
    state: &AppState,
    run: &Arc<Run>,
    wait: &Wait,
    held: &mut Option<String>,
) -> Result<Look, End> {
    let lane = run.lane();
    // Its session on the target the wait names (its own open key: `session_open` as the run's).
    let target = wait.target.as_deref().unwrap_or(&run.spec.target);
    let desktop = run.spec.desktop_of(target).unwrap_or(run.spec.desktop);
    loop {
        let (handle, kept) = match held.take() {
            Some(handle) => (handle, true),
            None => {
                let mut open = json!({"target": target, "run_id": lane});
                if desktop {
                    let (width, height) = crate::runner::anthropic::IMAGE;
                    open["image"] = json!({"width": width, "height": height});
                }
                let opened = quiet(state, run, "session_open", open).await?;
                if is_error(&opened) {
                    return Ok(Look {
                        failed: Some(failed(&opened)),
                        ..Look::default()
                    });
                }
                let Some(handle) =
                    sc(&opened, "handle").and_then(|h| h.as_str().map(str::to_owned))
                else {
                    return Ok(Look::default());
                };
                (handle, false)
            }
        };
        let (look, code) = look_on(state, run, wait, &handle, desktop).await?;
        if kept && code.as_deref() == Some("session_expired") {
            continue;
        }
        if wait.every_s <= KEEP_SESSION_S && look.failed.is_none() {
            *held = Some(handle);
        } else {
            close_check(state, run, &handle).await?;
        }
        return Ok(look);
    }
}

/// A look of `wait`'s check on its session `handle`: a desktop's screen, or a terminal command's
/// exit code and output; with the code of the call that failed, if one did.
async fn look_on(
    state: &AppState,
    run: &Arc<Run>,
    wait: &Wait,
    handle: &str,
    desktop: bool,
) -> Result<(Look, Option<String>), End> {
    let lane = run.lane();
    let mut look = Look::default();
    let ran = if desktop {
        let mut look = wait.region.clone().unwrap_or(json!({}));
        look["handle"] = handle.into();
        look["run_id"] = lane.clone().into();
        let pressed = match &wait.press {
            Some(keys) => {
                // What the keys do shows before the look: a page's reload, to its end.
                let act = json!({"handle": handle, "run_id": lane, "return": "none",
                    "actions": [{"type": "key", "keys": keys}, {"type": "wait", "ms": 1000}]});
                look["settle"] = json!({"until": "quiet", "quiet_ms": 500, "timeout_ms": 10_000});
                Some(quiet(state, run, "act", act).await?).filter(is_error)
            }
            None => None,
        };
        match pressed {
            Some(refused) => refused,
            // A look that a desktop left without an answer says nothing of it: again, until it
            // answers, or has been silent for long enough to count as a check that failed.
            None => loop {
                let seen = quiet(state, run, "observe", look.clone()).await?;
                match sc(&seen, "silent_ms").and_then(|ms| ms.as_u64()) {
                    Some(ms) if ms < SILENT_MS => {}
                    Some(ms) => {
                        let look = Look {
                            failed: Some(format!(
                                "desktop_silent: {} hasn't answered for {} s, though its connection is open",
                                wait.target.as_deref().unwrap_or(&run.spec.target),
                                ms / 1000
                            )),
                            ..Look::default()
                        };
                        return Ok((look, None));
                    }
                    None => break seen,
                }
            },
        }
    } else if let Some(command) = &wait.command {
        let yield_ms = tools::MAX_WAIT.as_millis() as u64;
        let mut ran = quiet(
            state,
            run,
            "shell_run",
            json!({"handle": handle, "run_id": lane, "cmd": command, "yield_ms": yield_ms,
                "timeout_ms": CHECK_TIMEOUT_MS}),
        )
        .await?;
        // A command that outlasts a call's wait is waited for, to its timeout.
        while !is_error(&ran)
            && sc(&ran, "status").as_ref().and_then(Value::as_str) == Some("running")
        {
            let Some(job) = sc(&ran, "job") else { break };
            ran = quiet(
                state,
                run,
                "wait_event",
                json!({"handle": handle, "run_id": lane, "job": job, "timeout_ms": yield_ms}),
            )
            .await?;
        }
        // A command that ended: no call names its job again, so its record goes.
        let ended = sc(&ran, "status").is_some_and(|s| s == "exited" || s == "lost");
        if let (false, true, Some(Value::String(job))) = (is_error(&ran), ended, sc(&ran, "job")) {
            state.runs.ended.add(job);
        }
        ran
    } else {
        return Ok((look, None));
    };
    if is_error(&ran) {
        let code = sc(&ran, "code").and_then(|c| c.as_str().map(str::to_owned));
        look.refused = matches!(code.as_deref(), Some("approval_required" | "policy_denied"));
        // A held check's approval binds this check's session, which closes now: no call will
        // use it, so it doesn't wait in the person's Inbox.
        if let Some(held) = ran
            .pointer("/structuredContent/approval/id")
            .and_then(Value::as_str)
            .and_then(|id| state.approvals.expire(id))
        {
            crate::approvals::record(state, &held, None, None);
        }
        // The screen is another size now, and the region isn't on it: a change, not a failure.
        if desktop && code.as_deref() == Some("out_of_bounds") {
            look.screen = code;
            return Ok((look, None));
        }
        look.failed = Some(failed(&ran));
        return Ok((look, code));
    }
    if desktop {
        look.screen = ran
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|c| c.get("type").and_then(Value::as_str) == Some("image"))
            .and_then(|c| c.get("data").and_then(Value::as_str))
            .map(crate::runner::anthropic::screen_hash);
        if look.screen.is_none() {
            look.failed = Some("the session showed no screen".into());
        }
    } else {
        look.exit_code = sc(&ran, "exit_code").and_then(|c| c.as_i64());
        let output = result_text("shell_run", &Map::new(), &ran);
        let n = output.chars().count();
        look.output = output
            .chars()
            .skip(n.saturating_sub(MAX_CHECK_OUTPUT))
            .collect();
        if look.exit_code.is_none() {
            look.failed = sc(&ran, "status").and_then(|s| s.as_str().map(str::to_owned));
        }
    }
    Ok((look, None))
}

/// Deletes the records of the jobs of this node's checks that ended ([`Ended`]): as a wait ends,
/// so that its last check's is gone with it. Those it can't delete wait for the next.
async fn forget_ended(state: &AppState) {
    let jobs = state.runs.ended.take();
    if jobs.is_empty() {
        return;
    }
    let forget = jobs.clone();
    if let Err(e) = state.db.run(move |s| s.forget_jobs(&forget)).await {
        tracing::warn!(
            jobs = jobs.len(),
            "deleting the ended checks' jobs' records: {e:#}"
        );
        state.runs.ended.give_back(jobs);
    }
}

/// Closes a wait's check's session `handle`: one gone already is no matter.
async fn close_check(state: &AppState, run: &Arc<Run>, handle: &str) -> Result<(), End> {
    quiet(
        state,
        run,
        "session_close",
        json!({"handle": handle, "run_id": run.lane()}),
    )
    .await?;
    Ok(())
}

/// Whether a tool call's answer is its error.
fn is_error(answer: &Value) -> bool {
    answer.get("isError") == Some(&Value::Bool(true))
}

/// A tool call's `structuredContent` member `key`.
fn sc(answer: &Value, key: &str) -> Option<Value> {
    answer
        .pointer(&format!("/structuredContent/{key}"))
        .cloned()
}

/// A failed call's `code: message`.
fn failed(answer: &Value) -> String {
    let s = |k: &str| {
        sc(answer, k)
            .and_then(|x| x.as_str().map(str::to_owned))
            .unwrap_or_default()
    };
    format!("{}: {}", s("code"), s("message"))
}

/// A call of a wait's check, as the run's principal: recorded in its session's recording, as the
/// runner's are, with no step; or the run's end, when its principal was killed.
async fn quiet(state: &AppState, run: &Arc<Run>, tool: &str, args: Value) -> Result<Value, End> {
    let data = serde_json::to_vec(&args).unwrap_or_default();
    call_value(state, run, tool, &data, true).await
}

/// Unix milliseconds as RFC 3339 in UTC, to the millisecond.
pub(crate) fn rfc3339_ms(ms: u64) -> String {
    let whole = salsa_ipc::time::rfc3339((ms / 1000) as i64);
    format!("{}.{:03}Z", whole.trim_end_matches('Z'), ms % 1000)
}

/// `text` as an event carries it, for a panel that shows it as plain text: no terminal escape
/// sequence (a command's coloured output would show as `[31m`), no control character but the
/// line feed and the tab, and a carriage return's line end as a line feed.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                // CSI: parameters and intermediates, then a final byte.
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC, DCS, SOS, PM, APC: a string, to BEL or ST.
                Some(']' | 'P' | 'X' | '^' | '_') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' {
                            break;
                        }
                        if c == '\u{1b}' {
                            if chars.peek() == Some(&'\\') {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                // A charset choice takes one more character.
                Some('(' | ')' | '*' | '+') => {
                    chars.next();
                }
                // Any other escape is its one character.
                Some(_) | None => {}
            },
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    out.push('\n');
                }
            }
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// At most [`MAX_EVENT_TEXT`] characters of `text`.
fn clip(text: &str) -> String {
    let n = text.chars().count();
    if n <= MAX_EVENT_TEXT {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(MAX_EVENT_TEXT).collect();
    out.push('…');
    out
}

/// How a run ended.
type End = (State, String);

/// Drives `run` on `runner` until it ends. The edge's shutdown leaves it as it is, for the next
/// start to resume: its runner goes on for an edge started in this one's place, or goes with the
/// supervisor, and its sessions with the edge (but those kept for the next edge).
async fn drive(state: AppState, run: Arc<Run>, runner: Runner) {
    // A kill of the run's principal ends it at once, wherever it is: in a model's answer, a tool
    // call, a wait or a person's confirmation. Its calls in flight end with the same refusal.
    let killed = state.kills.until_killed(run.principal.id());
    let (mut end, text) = tokio::select! {
        biased;
        () = state.shutdown.cancelled() => return,
        () = run.stop.cancelled() => (State::Stopped, String::new()),
        refused = killed => (State::Killed, clip(&refused.message)),
        () = left(&state, &run) => (State::Done, "The person left the session.".to_owned()),
        ended = conduct(&state, &run, runner) => ended,
    };
    if state.shutdown.is_cancelled() && !run.stop.is_cancelled() {
        return;
    }
    run.ending.cancel();
    // The run's approvals, runner and session go at once, whatever ended it, and with the
    // session what the run still does on its target.
    let principal = run.principal.id().to_owned();
    let withdrawn = state.approvals.withdraw(&principal);
    state.supervisor.kill(&run.id);
    let ended = end_sessions(&state, &principal).await;
    // An Ask's guide's marks go with it.
    if let Some(hub) = run
        .spec
        .guide
        .as_ref()
        .and_then(|g| crate::hub::lookup(&state.sessions, &g.session))
    {
        crate::marks::clear_on_hub(&hub).await;
    }
    // Its person ended it done (`run_done`), with its answer; else a stop is the end.
    let finished = run.inner().finished.clone();
    if finished.is_some() {
        end = State::Done;
    } else if run.stop.is_cancelled() {
        end = State::Stopped;
    }
    let mut text = match (finished, end) {
        (Some(answer), _) => answer,
        (None, State::Stopped) => {
            let by = run.inner().stopped_by.clone().unwrap_or_default();
            format!(
                "Stopped by {}",
                if by == run.owner {
                    "you".to_owned()
                } else {
                    by
                }
            )
        }
        _ => text,
    };
    if !ended.unreached.is_empty() {
        text = unreached_text(&text, &ended.unreached);
    }
    let closed = ended.sessions;
    let (tokens, why) = {
        let mut inner = run.inner();
        inner.state = end;
        inner.waiting = None;
        inner.lapse = None;
        inner.wait = None;
        inner.ended_at = Some(salsa_control::store::now());
        (inner.tokens, inner.why.filter(|_| end == State::Failed))
    };
    // A failed run's reason, when the edge knows it: the API's `ended_reason`.
    let mut detail = json!({"state": end.as_str()});
    if let Some(why) = why {
        detail["why"] = json!(why);
        if why == WHY_PROVIDER {
            detail["provider"] = json!(run.spec.provider);
        }
    }
    run.event("ended", &text, detail);
    state.audit.append(
        &principal,
        &run.id,
        salsa_control::audit::Event::RunEnded {
            state: end.as_str().to_owned(),
            tokens,
        },
    );
    tracing::info!(run = %run.id, state = end.as_str(), tokens, sessions = closed, jobs = ended.jobs, approvals = withdrawn, "run ended");
}

/// Resolves once an Ask's guide run's session has ended, here or as
/// this node finds it (a restart ends a person's session, and another node's isn't its): the
/// person left it, which ends the run. Never for another run.
async fn left(state: &AppState, run: &Run) {
    let Some(guide) = &run.spec.guide else {
        return std::future::pending().await;
    };
    if let Some(hub) = crate::hub::lookup(&state.sessions, &guide.session) {
        hub.closed().await;
    }
}

/// Returns once this node may drive its runs: its last beat the store wrote is fresher than two
/// thirds of the time the other nodes wait before they give it up ([`crate::cluster::Trust::driving`]).
async fn driving(state: &AppState) {
    let fence = state.config.targets.node.lost_after() * 2 / 3;
    state.trust.driving(fence).await;
}

/// Whether the run's person may still use what it works with, read as their roles are now (an
/// admin may change them, or the provider's or a target's, while it runs): its provider, and each
/// of its targets. Else the run's end, `failed`, saying which it may no longer use. Read at each
/// provider request and each tool call ([`rights`]), a wait's checks too, so a run goes on after a
/// loss of a role for no more than the call in flight. A provider removed is [`ask`]'s to say, and
/// a target removed its calls'. Two statements, outside any transaction:
/// the store's count of changes to who may use what, then
/// the rights, which hold at that count or a later one ([`rights`]).
async fn may_go_on(state: &AppState, run: &Run) -> Result<(), End> {
    let (principal, provider, targets) = (
        run.principal.clone(),
        run.spec.provider.clone(),
        run.spec.targets(),
    );
    let at = tokio::time::Instant::now();
    let lost = state
        .db
        .run(move |s| {
            let changes = s.access_changes()?;
            Ok((changes, s.lost_rights(&principal, &provider, &targets)?))
        })
        .await;
    match lost {
        Ok((changes, lost)) if lost.is_empty() => {
            crate::access::saw(state, changes, at);
            run.inner().rights = Some(changes);
            Ok(())
        }
        Ok((_, lost)) => {
            let lost: Vec<String> = lost
                .into_iter()
                .map(|target| match target {
                    None => format!("the provider {}", run.spec.provider),
                    Some(target) => format!("the target {target}"),
                })
                .collect();
            tracing::info!(run = %run.id, owner = %run.owner, lost = ?lost, "a run's person may no longer use what it works with");
            Err((
                State::Failed,
                format!(
                    "The run's person may no longer use {}: their roles, or its roles, changed \
                     since the run started.",
                    lost.join(" and ")
                ),
            ))
        }
        Err(e) => Err((State::Failed, format!("reading the run's roles: {e:#}"))),
    }
}

/// The run's provider, as the store has it: read again unless the store's count of changes to
/// who may use what (which a provider's change moves too) that this node read within
/// [`RIGHTS_STAND`] is the one it was last read at.
async fn provider_of(
    state: &AppState,
    run: &Run,
) -> anyhow::Result<Option<salsa_control::providers::Provider>> {
    let now = tokio::time::Instant::now();
    let seen = crate::access::seen(state)
        .filter(|(_, at)| now.duration_since(*at) < RIGHTS_STAND)
        .map(|(seen, _)| seen);
    if let Some(seen) = seen
        && let Some((changes, provider)) = &run.inner().provider
        && *changes == seen
    {
        return Ok(Some(provider.clone()));
    }
    let name = run.spec.provider.clone();
    let provider = state.db.run(move |s| s.provider(&name)).await?;
    // Read after the count was: it holds at that count.
    run.inner().provider = seen.zip(provider.clone());
    Ok(provider)
}

/// How long a read of a run's rights ([`may_go_on`]), or of the store's count of changes to who
/// may use what ([`crate::access::seen`]), stands for its next provider request or tool call.
/// The access sweep's second, in which a person's session
/// ends after a loss of its target's role.
const RIGHTS_STAND: Duration = Duration::from_secs(1);

/// [`may_go_on`] before a provider request or a tool call, unless its rights held at the count of
/// changes to who may use what that this node read within [`RIGHTS_STAND`]: while sessions run on
/// the node, its access sweep reads that count each second, and a run's turns read no rights
/// until it moves; else a turn's call and the request for the next, back to back, read them once.
async fn rights(state: &AppState, run: &Run) -> Result<(), End> {
    let now = tokio::time::Instant::now();
    let held = run.inner().rights;
    if let Some((seen, at)) = crate::access::seen(state)
        && held == Some(seen)
        && now.duration_since(at) < RIGHTS_STAND
    {
        return Ok(());
    }
    may_go_on(state, run).await
}

/// Ends the sessions of a run that ended, whose principal is `principal`: how many, how many
/// jobs it stopped, and the targets where it couldn't.
///
/// - **A desktop's** is closed: an act in progress stops and releases what it held.
/// - **An SSH session's** jobs are stopped first, by process group, as a kill stops them:
///   a command the run started would go on with nobody able to reach it again.
///   Its `session.closed` says `closed`, and no kill is in force afterwards.
async fn end_sessions(state: &AppState, principal: &str) -> salsa_control::kills::Outcome {
    let (shells, desktops): (Vec<_>, Vec<_>) = state
        .agents
        .take_all(principal)
        .into_iter()
        .partition(|a| a.kind == "ssh");
    let closed = crate::agent::Agents::close_taken(&desktops) as u64;
    let refused = crate::api::ApiError::new(
        crate::api::Code::SessionExpired,
        "the session's agent run ended",
    );
    let mut ended = crate::kills::stop_jobs(
        state,
        principal,
        shells,
        refused,
        crate::kills::Stop::RunEnded,
    )
    .await;
    ended.sessions += closed;
    ended
}

/// A run's last words, with the targets where its commands couldn't be stopped.
fn unreached_text(text: &str, unreached: &[String]) -> String {
    let said = text.trim_end().trim_end_matches('.');
    let stop = if said.is_empty() { "" } else { ". " };
    format!(
        "{said}{stop}Salsa couldn't stop the run's commands on {}: they may still be running there.",
        unreached.join(", ")
    )
}

/// The runner a run is driven on.
enum Runner {
    /// One started for a new run.
    New,
    /// One started for a run that went on before it (a restart of the edge), which loads its
    /// conversation ([`Start::resume`]).
    Resumed,
    /// The one a dead edge kept (an agent run's runner survives an edge restart), on its channel.
    Adopted(IpcSocket),
}

/// Starts the runner, or takes on the one a dead edge kept, and answers it until the run ends.
async fn conduct(state: &AppState, run: &Arc<Run>, runner: Runner) -> End {
    // One read from the store that stayed put on a lapsed action does so with no runner: started
    // before the person answered, its model would be asked what to do. An adopted runner sends the
    // call again by itself, which waits in its turn ([`call_value`]).
    if matches!(runner, Runner::Resumed) {
        match unanswered(state, run).await {
            Ok(answer) => run.inner().declined = answer == Some(LapseAnswer::Decline),
            Err(end) => return end,
        }
    }
    let (socket, adopted) = match runner {
        Runner::Adopted(socket) => {
            // No hello and no Start: the dead edge's were. What the runner sent before its answer
            // to `Again` was for the dead edge.
            if let Err(e) = socket.send(&ToRunner::Again).await {
                return (State::Failed, format!("the runner's channel: {e}"));
            }
            (socket, true)
        }
        Runner::New | Runner::Resumed => {
            match start(state, run, matches!(runner, Runner::Resumed)).await {
                Ok(socket) => (socket, false),
                Err(end) => return end,
            }
        }
    };
    // A run resumed in its wait stays sleeping until its runner waits again.
    // One that stays put on a lapsed action waits on.
    if run.state() != State::Sleeping && run.lapsed().is_none() {
        run.set_state(State::Running);
    }
    let socket = Arc::new(socket);
    let mut reader = socket.clone().spawn_reader::<FromRunner>();
    let mut request: Option<(u64, Head, Vec<u8>)> = None;
    // An adopted runner's parts until its `Again`: for the dead edge, and sent again after it.
    let mut stale = adopted;
    loop {
        match reader.recv().await {
            Some(Ok((FromRunner::Again, _))) if stale => stale = false,
            Some(Ok((FromRunner::Again, _))) => {
                return (State::Failed, "the runner broke the protocol".into());
            }
            Some(Ok((FromRunner::Part { .. }, _))) if stale => {}
            Some(Ok((
                FromRunner::Part {
                    id,
                    head,
                    data,
                    last,
                },
                _,
            ))) => {
                if let Err(why) = take_part(&mut request, id, head, data) {
                    return (State::Failed, why);
                }
                if !last {
                    continue;
                }
                let Some((id, head, data)) = request.take() else {
                    continue;
                };
                let answered = match head {
                    Head::Call { tool } => call(state, run, &tool, &data).await,
                    Head::Ask { path, betas } => ask(state, run, &path, betas, data).await,
                    Head::Hear { wait } => Ok(hear(run, wait).await),
                    Head::Save => save(state, run, data).await,
                    Head::Load => load(state, run).await,
                    Head::Wait => wait(state, run, &data).await,
                    Head::Skill => Ok(use_skill(state, run, &data).await),
                };
                let answer = match answered {
                    Ok(answer) => answer,
                    Err(end) => return end,
                };
                for (part, last) in parts(&answer) {
                    let sent = socket
                        .send(&ToRunner::Part {
                            id,
                            data: part.to_vec(),
                            last,
                        })
                        .await;
                    if let Err(e) = sent {
                        return (State::Failed, format!("the runner's channel: {e}"));
                    }
                }
            }
            Some(Ok((FromRunner::Finished { outcome, text }, _))) => {
                let (end, why) = ended_by(outcome);
                if why.is_some() {
                    run.inner().why = why;
                }
                return (end, text);
            }
            Some(Err(e)) => return (State::Failed, format!("the runner's channel: {e}")),
            None => return (State::Failed, "the runner ended without finishing".into()),
        }
    }
}

/// Starts the run's runner, its hellos and its `Start` (`resume` for a run that went on before
/// it): its channel, or the run's end.
async fn start(state: &AppState, run: &Arc<Run>, resume: bool) -> Result<IpcSocket, End> {
    let socket = spawn(state, &run.id)
        .await
        .map_err(|e| (State::Failed, format!("the runner didn't start: {e}")))?;
    if let Err(e) = socket.hello(Channel::Runner).await {
        return Err((State::Failed, format!("the runner's hello: {e}")));
    }
    let start = Start {
        run: run.id.clone(),
        task: run.spec.model_task(),
        target: run.spec.target.clone(),
        desktop: run.spec.desktop,
        about: run.spec.about.clone(),
        also: run.spec.also.clone(),
        kind: run.spec.kind.clone(),
        model: run.spec.model.clone(),
        max_turns: MAX_TURNS,
        resume,
        max_wait_s: u64::from(state.config.targets.limits.run_wait_s),
        // A run with no skill is told those its owner may use, as they are now.
        skills: match run.spec.skill {
            Some(_) => Vec::new(),
            None => crate::skills_api::for_chat(state, &run.owner, &run.spec.targets()).await,
        },
        guide: run.spec.guide.as_ref().map(|g| g.session.clone()),
    };
    if let Err(e) = socket.send(&ToRunner::Start(start)).await {
        return Err((State::Failed, format!("the runner's start: {e}")));
    }
    Ok(socket)
}

/// The state a run ends in when its runner finishes with `outcome`, and why, when the runner says
/// it ([`Inner::why`]): none leaves what the edge saw itself (its provider's refusal).
fn ended_by(outcome: Outcome) -> (State, Option<&'static str>) {
    match outcome {
        Outcome::Done => (State::Done, None),
        Outcome::Failed => (State::Failed, None),
        Outcome::Turns => (State::Failed, Some(WHY_TURNS)),
        Outcome::Target => (State::Failed, Some(WHY_TARGET)),
        Outcome::Model => (State::Failed, Some(WHY_MODEL)),
    }
}

/// The runner's [`Head::Skill`]: the model's `use_skill`, `{name, inputs}`.
/// The skill is read as the run's owner sees it now; once its inputs are all there, a `skill`
/// event names it, its version and its inputs, and the model gets its instructions and inputs
/// ([`SkillUse::told`]). The answer is `{text, error}`: those, or why it can't use it.
async fn use_skill(state: &AppState, run: &Arc<Run>, data: &[u8]) -> Vec<u8> {
    let args: Value = serde_json::from_slice(data).unwrap_or(Value::Null);
    let name = args.get("name").and_then(Value::as_str).unwrap_or_default();
    let inputs = args.get("inputs").and_then(Value::as_object);
    let picked = crate::skills_api::picked(state, &run.owner, &run.spec.targets(), name, inputs)
        .await
        .map(|(skill, inputs)| SkillUse {
            name: skill.name,
            version: skill.version,
            instructions: skill.settings.instructions,
            inputs,
            asked: false,
        });
    let (text, error) = match picked {
        Ok(used) => {
            let detail = used.json();
            run.event(
                "skill",
                &format!("{}, version {}", used.name, used.version),
                detail,
            );
            tracing::info!(run = %run.id, skill = %used.name, version = used.version, "run picked a skill");
            (used.told(), false)
        }
        Err(why) => (why, true),
    };
    serde_json::to_vec(&json!({"text": text, "error": error})).unwrap_or_default()
}

/// Adds a part of the runner's to the request it is held in until its last part: or how the
/// runner broke the protocol, or the bound on what the edge holds for it ([`MAX_REQUEST`]).
fn take_part(
    request: &mut Option<(u64, Head, Vec<u8>)>,
    id: u64,
    head: Option<Head>,
    data: Vec<u8>,
) -> Result<(), String> {
    let held = request.as_ref().map_or(0, |(.., so_far)| so_far.len());
    if held + data.len() > MAX_REQUEST {
        return Err(format!(
            "the runner's request is larger than {MAX_REQUEST} bytes"
        ));
    }
    match (request.as_mut(), head) {
        (None, Some(head)) => *request = Some((id, head, data)),
        (Some((open, _, so_far)), None) if *open == id => so_far.extend_from_slice(&data),
        _ => return Err("the runner broke the protocol".into()),
    }
    Ok(())
}

/// The runner's channel: the supervisor's child, or a task of this process in tests.
async fn spawn(state: &AppState, run: &str) -> Result<IpcSocket, String> {
    match state.runs.spawner {
        Spawner::Supervisor => {
            let spawned = state.supervisor.spawn_runner(run).await?;
            tracing::debug!(run, pid = spawned.pid, "runner spawned");
            // The exit is the supervisor's to report; the channel's end is the driver's signal.
            drop(spawned.exited);
            // Kept for the next edge, should this one die; let go of when the run's end kills it.
            match spawned.ipc.try_clone() {
                Ok(copy) => state.supervisor.keep(
                    run,
                    salsa_ipc::control::ProcessKind::Runner,
                    Vec::new(),
                    vec![copy],
                ),
                Err(e) => tracing::warn!(run, "the runner can't be kept: {e}"),
            }
            IpcSocket::from_owned(spawned.ipc).map_err(|e| e.to_string())
        }
        #[cfg(test)]
        Spawner::InProcess => {
            let (ours, theirs) = IpcSocket::pair().map_err(|e| e.to_string())?;
            let theirs = IpcSocket::from_owned(theirs).map_err(|e| e.to_string())?;
            tokio::spawn(async move {
                if let Err(e) = crate::runner::serve(theirs).await {
                    tracing::warn!("the in-process runner: {e}");
                }
            });
            Ok(ours)
        }
    }
}

/// A tool error's MCP result.
fn tool_error(code: crate::api::Code, message: &str) -> Value {
    tools::error(&crate::api::ApiError::new(code, message))
}

/// A tool call of the runner's, as the run's principal: its MCP result, recorded in its
/// session's recording; or the run's end.
async fn call(state: &AppState, run: &Arc<Run>, tool: &str, data: &[u8]) -> Result<Vec<u8>, End> {
    let reply = call_value(state, run, tool, data, false).await?;
    serde_json::to_vec(&reply).map_err(|e| (State::Failed, e.to_string()))
}

/// A tool call as the run's principal; with `quiet` (a wait's check), with no step and none of
/// what a result does to the run but its end when its principal was killed.
async fn call_value(
    state: &AppState,
    run: &Arc<Run>,
    tool: &str,
    data: &[u8],
    quiet: bool,
) -> Result<Value, End> {
    use crate::api::Code;
    rights(state, run).await?;
    // One driver: a node that hasn't reached the store for as long as the
    // others take to give it up acts on no target until it has again.
    driving(state).await;
    let Some(&tool) = TOOLS.iter().find(|t| **t == tool) else {
        return Ok(tool_error(
            Code::InvalidRequest,
            &format!("a runner may not call {tool}"),
        ));
    };
    let mut args: Map<String, Value> = match serde_json::from_slice(data) {
        Ok(Value::Object(args)) => args,
        _ => {
            return Ok(tool_error(
                Code::InvalidRequest,
                "the arguments must be a JSON object",
            ));
        }
    };
    // Its held call lapsed, and the edge that answered its runner's wait died: the call it sends
    // again waits for the person's answer.
    if !quiet {
        match unanswered(state, run).await? {
            Some(LapseAnswer::Decline) => {
                return Ok(tool_error(Code::PolicyDenied, "the person declined it"));
            }
            Some(LapseAnswer::AskAgain) if tool == "act" => check_again(state, run, &args),
            Some(LapseAnswer::AskAgain) | None => {}
        }
    }
    // The run's own lane, target and open key: never the runner's to choose.
    let lane = run.lane();
    args.insert("run_id".into(), lane.clone().into());
    // An Ask's guide: what it may do is the edge's to say, whatever its
    // model asks.
    if let Some(guide) = &run.spec.guide {
        let said = describe(tool, &args).filter(|_| tool == "annotate");
        if let Some(text) = &said {
            run.event("action", text, json!({"tool": tool}));
        }
        let value = guide_call(state, run, guide, tool, &args).await;
        after_call(state, run, tool, &value, false, said.is_some(), None)?;
        return Ok(value);
    }
    if tool == "session_open" {
        // One of the run's targets, its first when the runner names none.
        let target = match args.get("target") {
            None | Some(Value::Null) => run.spec.target.clone(),
            Some(Value::String(name)) if run.spec.desktop_of(name).is_some() => name.clone(),
            Some(_) => {
                return Ok(tool_error(
                    Code::InvalidRequest,
                    &format!(
                        "the run's targets are {}: it may open no other",
                        run.spec.targets().join(", ")
                    ),
                ));
            }
        };
        args.insert(
            "open_key".into(),
            run.spec.open_key(&run.id, &target).into(),
        );
        if let Some(refused) = desk_free(state, run, &target).await? {
            return Ok(refused);
        }
        args.insert("target".into(), target.into());
        args.remove("ephemeral");
    }
    // The read before a write asks only for the file's hash: it is the write's, and shows nothing
    // unless it fails for another reason than the file not being there yet.
    let probe = tool == "fs_read" && args.get("limit").and_then(Value::as_u64) == Some(0);
    // A call on a terminal the runner opened, the person's or the model's program's: its open,
    // and the runner's reads of its screen (`view: screen`), which a plain command never makes.
    let terminal = match tool {
        "shell_run" => args.get("tty") == Some(&Value::Bool(true)),
        "wait_event" => args.get("view").and_then(Value::as_str) == Some("screen"),
        _ => false,
    };
    // Its session's handle: a run over several targets has several.
    let terminal = terminal.then(|| {
        args.get("handle")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    });
    // A run over several targets says which one each call acts on: one of the sessions it opened,
    // never a session of anyone else's that the model names.
    let on = (!run.spec.also.is_empty() && !matches!(tool, "session_open" | "message_person"))
        .then(|| on_target(run, &args))
        .flatten();
    let said = describe(tool, &args)
        .filter(|_| !probe && !quiet)
        .map(|text| match &on {
            Some(target) => format!("{text} on {target}"),
            None => text,
        });
    if let Some(text) = &said {
        // A held call sent again once the person decided was said when it was held.
        let held = run.inner().held.take();
        if held.is_none_or(|(t, s)| t != tool || s != *text) {
            let mut detail = json!({"tool": tool});
            if let Some(target) = &on {
                detail["target"] = target.clone().into();
            }
            if looks::call(tool, &args) {
                detail["looks"] = true.into();
            }
            run.event("action", text, detail);
        }
    }
    // A call that finds its computer linking again (its client's link lost, or moving between
    // nodes) waits for the link, as long as the client's backoff takes, then is sent again:
    // an open, or a call whose session was suspended,
    // which the failed resume kept from running.
    // A computer the run was on and that can't be reached now (it restarts, its network dropped)
    // is waited for too, at most `AWAY_WAIT`: told at once, a model asks again at every turn. So is
    // a desktop that goes away under the call, which meets it a moment sooner ([`invoke`]).
    // Its events say that it waits, and that the session it lost was connected again.
    let since = tokio::time::Instant::now();
    let mut deadline = since + LINK_WAIT;
    let mut pause = Duration::from_secs(1);
    let mut waited = false;
    // Whether an act's desktop went away under it: some of its inputs may have arrived.
    let mut cut = false;
    let (mut value, lost) = loop {
        let (value, lost) = invoke(state, run, tool, &args, &lane, !quiet).await;
        cut |= tool == "act" && lost == Lost::Under;
        let code = value
            .pointer("/structuredContent/code")
            .and_then(Value::as_str);
        if tool == "session_open" && !quiet && no_place(&value) {
            // One at work on another computer is told instead: runs that each hold a desktop and
            // want one more could wait for each other.
            if !run.inner().sessions.is_empty() {
                break (value, lost);
            }
            wait_for_a_place(state, run, &value).await?;
            deadline = tokio::time::Instant::now() + LINK_WAIT;
            continue;
        }
        // `internal` too: a computer that is starting closes the connection in the handshake.
        if quiet
            || !matches!(code, Some("target_unavailable" | "internal"))
            || !(tool == "session_open" || matches!(lost, Lost::Still | Lost::Under))
        {
            break (value, lost);
        }
        let target = match tool {
            "session_open" => args
                .get("target")
                .and_then(Value::as_str)
                .map(str::to_owned),
            _ => on_target(run, &args),
        };
        let Some(target) = target else {
            break (value, lost);
        };
        let Some(computer) = linking(state, &target, &value).await else {
            let was_on = matches!(lost, Lost::Still | Lost::Under)
                || run.inner().sessions.iter().any(|o| o.target == target);
            if !was_on || since.elapsed() + pause > AWAY_WAIT {
                break (value, lost);
            }
            if !waited {
                waited = true;
                run.event(
                    "result",
                    &format!(
                        "target_unavailable: {target} can't be reached: the run waits for it, at \
                         most {} s",
                        AWAY_WAIT.as_secs()
                    ),
                    json!({"tool": tool, "ok": false}),
                );
            }
            tokio::time::sleep(pause).await;
            pause = (pause * 2).min(Duration::from_secs(8));
            may_go_on(state, run).await?;
            continue;
        };
        if !waited {
            waited = true;
            run.event(
                "result",
                &format!(
                    "target_unavailable: the Salsa client of {target} is linking again: the run \
                     waits for it, at most {} s",
                    LINK_WAIT.as_secs()
                ),
                json!({"tool": tool, "ok": false}),
            );
        }
        if !link_back(state, &computer, deadline).await {
            break (value, lost);
        }
        // What may have changed in the wait: the run's access to its target, its provider.
        may_go_on(state, run).await?;
        tracing::info!(run = %run.id, tool, computer, "a run's computer linked again: its call is sent again");
    };
    // Sent again, it ran nothing: its step is from before the connection closed. But that is no
    // answer to whether it ran the first time.
    if cut
        && value.get("isError") == Some(&Value::Bool(true))
        && let Some(sc) = value
            .get_mut("structuredContent")
            .and_then(Value::as_object_mut)
    {
        sc.insert("cut".into(), true.into());
        let why = sc.get("message").and_then(Value::as_str).unwrap_or("");
        let message = if sc.get("code").and_then(Value::as_str) == Some("stale_observation") {
            CUT.to_owned()
        } else {
            format!("{CUT}; {why}")
        };
        sc.insert("message".into(), message.into());
    }
    if !quiet
        && lost == Lost::Resumed
        && let Some(target) = on_target(run, &args)
    {
        run.event(
            "result",
            &format!(
                "the session on {target} lost its connection under the run: Salsa connected it \
                 again"
            ),
            json!({"tool": tool, "ok": true}),
        );
    }
    if quiet {
        let killed = value.get("isError") == Some(&Value::Bool(true))
            && value
                .pointer("/structuredContent/code")
                .and_then(Value::as_str)
                == Some("agent_killed");
        if killed {
            let message = value
                .pointer("/structuredContent/message")
                .and_then(Value::as_str)
                .unwrap_or_default();
            return Err((State::Killed, clip(message)));
        }
        return Ok(value);
    }
    // A session that ended under the run: the runner
    // opens it again, which its events say, and an open that fails says why.
    let code = value
        .pointer("/structuredContent/code")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if code == "session_expired"
        && let Some(target) = on_target(run, &args)
    {
        run.event(
            "result",
            &format!(
                "session_expired: the session on {target} ended under the run: it opens it again"
            ),
            json!({"tool": tool, "ok": false}),
        );
        return Ok(value);
    }
    if tool == "session_open" && value.get("isError") == Some(&Value::Bool(true)) {
        let target = args
            .get("target")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let again = run.inner().sessions.iter().any(|o| o.target == target);
        if again {
            let message = value
                .pointer("/structuredContent/message")
                .and_then(Value::as_str)
                .unwrap_or_default();
            run.event(
                "result",
                &clip(&format!(
                    "Salsa couldn't open {target} again: {code}: {message}"
                )),
                json!({"tool": tool, "ok": false}),
            );
        }
    }
    if let Some(text) = &said {
        again::count(&mut run.inner().again, tool, text, &value);
    }
    let held_act = matches!(run.inner().held, Some(("act", _)));
    after_call(
        state,
        run,
        tool,
        &value,
        probe,
        said.is_some(),
        terminal.as_deref(),
    )?;
    let holds = value
        .pointer("/structuredContent/code")
        .and_then(Value::as_str)
        == Some("approval_required");
    // Nobody confirmed it in time: the runner's wait goes on until the person answers.
    if tool == "wait_event"
        && let Some(answer) = unanswered(state, run).await?
    {
        if answer == LapseAnswer::AskAgain && held_act {
            check_again(state, run, &args);
        }
        value["structuredContent"]["lapsed"] = answer.as_str().into();
    }
    if let (true, Some(text)) = (holds, said) {
        let mut inner = run.inner();
        if inner.waiting.is_some() {
            inner.held = Some((tool, text));
        }
    }
    Ok(value)
}

/// An Ask's guide run's call: `annotate` on the person's session it was
/// asked on, its marks in the newest picture's pixels (or Gemini's grid over it), decided by the
/// policy as any mark is, recorded in the session's recording and drawn on its views. Every other
/// tool (it may not act, observe, open a session or run a command), and a mark on any other
/// session, is refused: the run's grants, not its instructions.
async fn guide_call(
    state: &AppState,
    run: &Run,
    guide: &Guide,
    tool: &str,
    args: &Map<String, Value>,
) -> Value {
    use crate::api::Code;
    if tool != "annotate" {
        return tool_error(
            Code::Forbidden,
            &format!(
                "an Ask's guide may only mark the person's screen and answer in words: it may \
                 not call {tool}"
            ),
        );
    }
    if args.get("handle").and_then(Value::as_str) != Some(guide.session.as_str()) {
        return tool_error(
            Code::Forbidden,
            "an Ask's guide may mark only the session it was asked on",
        );
    }
    let Some(hub) = crate::hub::lookup(&state.sessions, &guide.session).filter(|h| !h.is_closed())
    else {
        return tool_error(Code::SessionExpired, "the person's session has ended");
    };
    let mut body = args.clone();
    body.remove("handle");
    body.remove("run_id");
    let annotate =
        match crate::marks::annotate_request(&serde_json::to_vec(&body).unwrap_or_default()) {
            Ok(annotate) => annotate,
            Err(e) => return tools::error(&e),
        };
    // A clear needs no picture: nothing was drawn without one.
    let picture = match (run.inner().picture, annotate.marks.is_empty()) {
        (Some(size), _) => size,
        (None, true) => (1, 1),
        (None, false) => {
            return tool_error(
                Code::InvalidRequest,
                "the person sent no picture of their screen: answer in words, or ask them to \
                 send one with their next question",
            );
        }
    };
    // The picture is the whole screen, scaled: its marks are drawn in percent of it.
    let screen = (picture.0 as u16, picture.1 as u16);
    let placed = match crate::marks::place(&annotate, picture, screen) {
        Ok(placed) => placed,
        Err(e) => return tools::error(&e),
    };
    let mut asked = crate::policy::Asked::guide(&run.spec.target, &guide.session, "", &run.lane())
        .annotate(&placed);
    asked.tool = "annotate";
    if let Err(e) = crate::policy::rest_gate(state, &run.principal, &asked).await {
        return tools::error(&e);
    }
    let sc = crate::marks::put_on_hub(&hub, placed, run.principal.id()).await;
    json!({
        "content": [{"type": "text", "text": sc.to_string()}],
        "structuredContent": sc,
        "isError": false,
    })
}

/// The target of the run's session whose handle `args` names, if the run opened it.
fn on_target(run: &Run, args: &Map<String, Value>) -> Option<String> {
    let handle = args.get("handle").and_then(Value::as_str)?;
    let inner = run.inner();
    let opened = inner.sessions.iter().rev().find(|o| o.handle == handle)?;
    Some(opened.target.clone())
}

/// The computer whose Salsa client `target` is reached through, when it is linking again: an
/// enrolled computer, admitted, whose link no node that is up holds (this one by its own
/// links, the others by the store's), or whose link's node didn't answer `value`'s open: its
/// client dials again within its backoff. `None` for any other
/// target, or a computer whose link stands: its open failed for another reason.
async fn linking(state: &AppState, target: &str, value: &Value) -> Option<String> {
    let silent = value
        .pointer("/structuredContent/message")
        .and_then(Value::as_str)
        .is_some_and(|m| m.contains(crate::salsa_client::LINK_NODE_SILENT));
    let name = target.to_owned();
    let (computer, client) = state
        .db
        .run(move |s| {
            let Some(target) = s.target(&name)? else {
                return Ok(None);
            };
            if !target.client {
                return Ok(None);
            }
            let computer = target.client_computer().unwrap_or(&target.name).to_owned();
            let client = s.client_state(&computer, salsa_control::store::now())?;
            Ok(client.map(|c| (computer, c)))
        })
        .await
        .ok()
        .flatten()?;
    // A link the store places on this node that this node doesn't hold has just ended: the store
    // forgets it a moment after.
    let me = &state.identity.name;
    let away = !state.salsa_clients.connected(&computer)
        && client.linked.as_ref().is_none_or(|node| node == me);
    (client.enrolled.is_some() && !client.waiting && (away || silent)).then_some(computer)
}

/// Waits for `computer`'s client to link again, at least a second and at most until `deadline`:
/// whether a node that is up holds its link by then.
async fn link_back(state: &AppState, computer: &str, deadline: tokio::time::Instant) -> bool {
    let mut next = tokio::time::Instant::now() + Duration::from_secs(1);
    loop {
        if next >= deadline {
            return false;
        }
        tokio::time::sleep_until(next).await;
        if state.salsa_clients.connected(computer) {
            return true;
        }
        let name = computer.to_owned();
        let at = salsa_control::store::now();
        let linked = state
            .db
            .run(move |s| s.client_state(&name, at))
            .await
            .ok()
            .flatten()
            .is_some_and(|c| c.linked.is_some_and(|node| node != state.identity.name));
        if linked {
            return true;
        }
        next = tokio::time::Instant::now() + Duration::from_millis(500);
    }
}

/// Holds a run's open of an RDP desktop while another run on this node has it: a Windows computer
/// gives an account one desktop at a time, so the second sign-in would end the first run's session.
/// A run that has opened nothing yet waits its turn, in the order they were started, and its steps
/// say for which; one at work on another computer is told instead (the answer), since the two could
/// wait for each other.
async fn desk_free(state: &AppState, run: &Arc<Run>, target: &str) -> Result<Option<Value>, End> {
    let (first, again) = {
        let inner = run.inner();
        (
            inner.sessions.is_empty(),
            inner.sessions.iter().any(|o| o.target == target),
        )
    };
    if again || !run.spec.desktop_of(target).unwrap_or(false) {
        return Ok(None);
    }
    let mut said = false;
    while let Some(other) = state.runs.on_desk(run, target) {
        if !said {
            let name = target.to_owned();
            let kind = state.db.run(move |s| Ok(s.target(&name)?.map(|t| t.kind)));
            if !matches!(
                kind.await,
                Ok(Some(salsa_control::inventory::TargetKind::Rdp))
            ) {
                return Ok(None);
            }
        }
        let whose = if other.owner == run.owner {
            format!("your run “{}”", other.name())
        } else {
            "another person's run".to_owned()
        };
        if !first {
            let busy = format!(
                "{target} is in use by {whose}, and Windows gives an account one desktop at a time"
            );
            return Ok(Some(tool_error(crate::api::Code::TargetUnavailable, &busy)));
        }
        if !said {
            said = true;
            // Its newest step while it waits, which its row shows.
            let wait = format!(
                "wait for {whose} to end: it has {target}, and Windows gives an account one \
                 desktop at a time"
            );
            run.event("action", &wait, json!({"tool": "session_open"}));
        }
        other.ended(Duration::from_secs(10)).await;
        may_go_on(state, run).await?;
    }
    Ok(None)
}

/// Whether an open was refused because the server runs its most desktops (`[budget] desktops`).
fn no_place(value: &Value) -> bool {
    let said = |key: &str| {
        value
            .pointer(&format!("/structuredContent/{key}"))
            .and_then(Value::as_str)
    };
    said("code") == Some("rate_limited") && said("limit") == Some("desktops")
}

/// Holds a run whose first open found every desktop's place taken (`refused`, the open's answer)
/// until this node has one: its steps say what it waits for, once, and the ledger is read, so that
/// the wait asks the policy nothing. A stop ends it, as it ends any call.
async fn wait_for_a_place(state: &AppState, run: &Arc<Run>, refused: &Value) -> Result<(), End> {
    let message = refused
        .pointer("/structuredContent/message")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let why = message.split("; retry after").next().unwrap_or(message);
    let wait = clip(&format!("wait for another desktop session to end: {why}"));
    let said = run
        .inner()
        .events
        .iter()
        .any(|e| e["kind"] == "action" && e["text"] == wait.as_str());
    if !said {
        run.event("action", &wait, json!({"tool": "session_open"}));
    }
    loop {
        tokio::time::sleep(Duration::from_secs(crate::budget::RETRY_AFTER_S)).await;
        may_go_on(state, run).await?;
        if crate::placement::room_here(state) {
            return Ok(());
        }
    }
}

/// How long a run's call waits for a computer whose Salsa client is linking again: the client's
/// backoff, whose waits from a drop (1 s, doubling to 30 s) sum to about 90 s.
pub(crate) const LINK_WAIT: Duration = Duration::from_secs(90);

/// How long a run's call waits for a computer it was on and that can't be reached now: a restart
/// of most, and a network's short drop.
const AWAY_WAIT: Duration = Duration::from_secs(60);

/// One send of a run's tool call through the agent surface, recorded on its session as an MCP
/// host's `tools/call` is: its result, and what came of its session when it was suspended (its
/// resume, then, was the call's first step). A call `metered` is taken from the agent's calls a
/// minute: every call of the runner's, and none of a wait's checks.
async fn invoke(
    state: &AppState,
    run: &Arc<Run>,
    tool: &'static str,
    args: &Map<String, Value>,
    lane: &str,
    metered: bool,
) -> (Value, Lost) {
    use crate::api::Code;
    // Recorded as an MCP host's `tools/call` is: its JSON-RPC request and answer.
    let rpc_id = run.calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    let request = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": rpc_id,
        "method": "tools/call",
        "params": {"name": tool, "arguments": args},
    }))
    .unwrap_or_default();
    let mut ctx = tools::Ctx {
        state: state.clone(),
        principal: run.principal.clone(),
        cap: tools::MAX_WAIT,
        tracker: Arc::new(Mutex::new(tools::Track::default())),
        opened: None,
        call: None,
        elicit: None,
        retry: crate::mcp::confirm::Retry::default(),
        authority: String::new(),
        // A wait's check is Salsa's, which `[limits] run_checks_per_s` holds, not the agent's.
        metered,
    };
    let head = crate::calls::Head {
        api: "mcp",
        method: "POST".into(),
        path: "/mcp".into(),
        tool,
        rpc_id: rpc_id.into(),
        run_id: Some(lane.to_owned()),
        traceparent: None,
        arrived: crate::telemetry::spans::Arrived::now(),
    };
    // The call's record, as MCP keeps it: on the session the handle names, or for an open, on the
    // session it opens.
    let mut suspended = None;
    // The desktop's session, connected as the call begins.
    let mut connected = None;
    let recorded = if tool == "session_open" {
        let opened = crate::calls::Opened::default();
        ctx.opened = Some(opened.clone());
        Recorded::Pending(opened, Box::new(head))
    } else {
        let handle = args
            .get("handle")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match state
            .agents
            .get(&run.principal, crate::agent::run_of(Some(lane)), handle)
        {
            Some(agent) => {
                if agent.suspended() {
                    suspended = Some(agent.clone());
                } else if matches!(tool, "act" | "observe") {
                    connected = Some(agent.clone());
                }
                let call = crate::calls::Call::start(&agent, head, Some(&request));
                ctx.call = Some(call.number());
                Recorded::Call(call)
            }
            None => Recorded::None,
        }
    };
    let value = match tools::call(&ctx, tool, args.clone()).await {
        tools::Reply::Complete(value) => value,
        tools::Reply::InputRequired(_) => tool_error(
            Code::Internal,
            "the call asked for input, which a run can't give",
        ),
        tools::Reply::Invalid(message) => tool_error(Code::InvalidRequest, &message),
    };
    let reply = serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": rpc_id, "result": value}))
        .unwrap_or_default();
    match recorded {
        Recorded::Call(call) => call.replied(&reply),
        Recorded::Pending(opened, head) => {
            if let Some(agent) = opened.get() {
                crate::calls::Call::start(agent, *head, Some(&request)).replied(&reply);
            }
        }
        Recorded::None => {}
    }
    let lost = match suspended {
        None if value.pointer("/structuredContent/code") == Some(&json!("target_unavailable"))
            && connected.as_ref().is_some_and(|agent| agent.suspended()) =>
        {
            Lost::Under
        }
        None => Lost::No,
        Some(agent)
            if !agent.suspended()
                && value.pointer("/structuredContent/code") != Some(&json!("session_expired")) =>
        {
            Lost::Resumed
        }
        Some(_) => Lost::Still,
    };
    (value, lost)
}

/// What a person reads of an act whose desktop went away under it.
const CUT: &str = "the connection to the desktop closed while this ran, so some of it may have \
     reached the desktop";

/// What a run's call found of its session: whether it had lost its target (suspended), and then
/// whether the call's resume connected it again; or whether it lost its desktop under the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lost {
    No,
    Resumed,
    Still,
    Under,
}

/// The words of a `lease` event: who acts on the run's session now. `expired`: the agent's
/// request for a person ran out, which is what gave the session back.
fn lease_text(view: &crate::lease::View, expired: bool) -> &'static str {
    use salsa_proto::control::LeaseState;
    match (view.state, &view.asked) {
        (LeaseState::Agent, _) if expired => {
            "No one came before the agent's request ran out: it acts again."
        }
        (LeaseState::Agent, _) => "Handed back: the agent acts again.",
        (LeaseState::Paused, Some(_)) => "Paused: the agent asks for a person.",
        (LeaseState::Paused, None) => "Paused: no one acts on the session.",
        (LeaseState::Person, _) => "A person took over: the agent waits for the hand-back.",
    }
}

/// A `lease` event's detail: `{state, request, handle, target}`, the request the agent's open one
/// for a person (`{kind, reason}`, the reason untrusted text) or null, and the session's handle and
/// target (a run over several targets has a lease on each).
fn lease_detail(view: &crate::lease::View, agent: &crate::agent::Agent) -> Value {
    json!({
        "state": view.state.as_str(),
        "request": view.asked.as_ref().map(|a| json!({"kind": a.kind.as_str(), "reason": &*a.reason})),
        "handle": agent.handle,
        "target": agent.target,
    })
}

/// Whether the person changed what a run was doing, by its events: who began tells it. They wrote
/// to its agent or took its computer over unasked. What the agent asked for is an answer: a reply
/// to its question, a sign-in, a code, a captcha, an approval, and the note on handing back. But
/// what it asked for as `other` it couldn't do itself: the person who took over then did.
fn corrected<'a>(events: impl Iterator<Item = &'a Value>) -> bool {
    // The agent asked for what is a person's each time; and it hasn't gone on since it asked.
    let (mut routine, mut asked) = (false, false);
    for e in events {
        match e["kind"].as_str() {
            Some("asking") => asked = true,
            Some("action" | "model") => asked = false,
            Some("message") if !asked => return true,
            Some("lease") => match e["detail"]["state"].as_str() {
                Some("person") if !routine => return true,
                Some("person") => {}
                _ => {
                    let kind = e["detail"]["request"]["kind"].as_str();
                    routine = kind.is_some_and(|kind| kind != "other");
                    asked |= kind.is_some();
                }
            },
            _ => {}
        }
    }
    false
}

/// Follows the lease of the run's session until the run ends: each change of who acts on it (or
/// of the agent's open request for a person) is a `lease` event, so that the panel and an
/// embedder's backend see a pause, a take-over and a hand-back as steps of the run.
///
/// The edge's shutdown (`shutdown`) ends it too, with nothing said: the sessions end with the
/// edge, which closes the agent's open request, and that is no step of a run the next start
/// resumes. Kept as one, it read as the request's end, and the request the resumed runner made
/// again notified its person a second time.
fn follow_lease(
    run: Arc<Run>,
    agent: &Arc<crate::agent::Agent>,
    shutdown: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    let session = agent.lease.clone();
    let agent = Arc::downgrade(agent);
    let mut lease = session.subscribe();
    tokio::spawn(async move {
        let mut last = lease.borrow_and_update().clone();
        let mut changes = run.changed.subscribe();
        loop {
            if run.state().ended() || run.ending.is_cancelled() {
                return;
            }
            tokio::select! {
                biased;
                () = shutdown.cancelled() => return,
                () = run.ending.cancelled() => return,
                changed = lease.changed() => {
                    if changed.is_err() || run.ending.is_cancelled() {
                        return;
                    }
                    let view = lease.borrow_and_update().clone();
                    if view.state != last.state || view.asked != last.asked {
                        // The request the agent was paused for, ended by its expiry.
                        let expired = last.asked.is_some()
                            && session.newest_request().is_some_and(|r| {
                                r.state == crate::lease::RequestState::Expired
                            });
                        let Some(agent) = agent.upgrade() else {
                            return;
                        };
                        let text = lease_text(&view, expired);
                        // A run over several targets says which one's.
                        let text = if run.spec.also.is_empty() {
                            text.to_owned()
                        } else {
                            format!("On {}: {text}", agent.target)
                        };
                        let mut detail = lease_detail(&view, &agent);
                        if expired && view.asked.is_none() {
                            detail["expired"] = true.into();
                        }
                        run.event("lease", &text, detail);
                    }
                    last = view;
                }
                changed = changes.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
            }
        }
    })
}

/// A terminal run's terminals that ended: each ends as its command's result does, `your terminal's
/// shell has ended` (`the program in its terminal has ended`, for one the model started), with its
/// watch id in `ended`, so the panel no longer offers to watch or take over a terminal that takes no
/// input. The run's session's tty jobs are the runner's own.
///
/// The edge's shutdown (`shutdown`) ends it, as it does [`follow_lease`]: what the sessions' end
/// with the edge does to the run's terminals is no step of the run.
fn follow_terminals(
    run: Arc<Run>,
    agent: &Arc<crate::agent::Agent>,
    shutdown: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    let mut ends = agent.tty_ends();
    let agent = Arc::downgrade(agent);
    tokio::spawn(async move {
        let mut said = std::collections::HashSet::new();
        loop {
            if run.state().ended() || run.ending.is_cancelled() {
                return;
            }
            tokio::select! {
                biased;
                () = shutdown.cancelled() => return,
                () = run.ending.cancelled() => return,
                changed = ends.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    ends.borrow_and_update();
                    let Some(agent) = agent.upgrade() else {
                        return;
                    };
                    for job in agent.tty_jobs().into_iter().rev().filter(|j| j.ended) {
                        if said.insert(job.job.clone()) {
                            run.event(
                                "result",
                                if job.command == crate::runner::anthropic::PERSON_SHELL {
                                    "your terminal's shell has ended"
                                } else {
                                    "the program in its terminal has ended"
                                },
                                json!({"tool": "shell_run", "ok": true,
                                    "ended": format!("{}/{}", agent.handle, job.job)}),
                            );
                        }
                    }
                }
            }
        }
    })
}

enum Recorded {
    Call(crate::calls::Call),
    Pending(crate::calls::Opened, Box<crate::calls::Head>),
    None,
}

/// The events a call's result makes, and the run's end when it says the run's principal was
/// killed. A call that made no step (`shown` false: the runner's own clear of its marks) makes no
/// result step either. A command on a terminal (`terminal`) that started says its watch id in its result's
/// `watch`, `HANDLE/JOB`: the panel watches and takes it over there. A
/// read of that terminal's screen (`terminal`, `wait_event`) is the runner's, after the person's
/// hand-back: no step, even once the terminal's shell has ended.
fn after_call(
    state: &AppState,
    run: &Arc<Run>,
    tool: &str,
    value: &Value,
    probe: bool,
    shown: bool,
    terminal: Option<&str>,
) -> Result<(), End> {
    let sc = value
        .get("structuredContent")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let error = value.get("isError").and_then(Value::as_bool) == Some(true);
    let code = sc.get("code").and_then(Value::as_str).unwrap_or("");
    let message = sc.get("message").and_then(Value::as_str).unwrap_or("");
    if error && code == "agent_killed" {
        return Err((State::Killed, clip(message)));
    }
    if tool == "session_open" && !error {
        if let Some(handle) = sc.get("handle").and_then(Value::as_str) {
            let target = sc
                .get("target")
                .and_then(Value::as_str)
                .unwrap_or(&run.spec.target)
                .to_owned();
            let desktop = run.spec.desktop_of(&target).unwrap_or(run.spec.desktop);
            let agent = state.agents.by_handle(handle);
            let detail = json!({
                "handle": handle,
                "desktop": desktop,
                "target": target,
                "recording": agent.as_ref().map(|a| a.session_id()).unwrap_or_default(),
            });
            // The person's messages are recorded on the run's first session, or on this one
            // once that one is gone.
            let held = run.inner().handle.clone();
            let gone = held.is_some_and(|h| state.agents.by_handle(&h).is_none());
            let unrecorded = {
                let mut inner = run.inner();
                opened(&mut inner.sessions, &run.spec, &detail);
                if inner.handle.is_none() || gone || target == run.spec.target {
                    inner.handle = Some(handle.to_owned());
                    std::mem::take(&mut inner.unrecorded)
                } else {
                    Vec::new()
                }
            };
            if let Some(agent) = &agent {
                for (body, reply) in &unrecorded {
                    record_message(run, agent, body, reply);
                }
            }
            run.event("session", "", detail);
            if let Some(agent) = &agent {
                drop(follow_lease(run.clone(), agent, state.shutdown.clone()));
                if !desktop {
                    drop(follow_terminals(run.clone(), agent, state.shutdown.clone()));
                }
            }
        }
        return Ok(());
    }
    if error && code == "approval_required" {
        let id = sc
            .get("approval")
            .and_then(|a| a.get("id"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let held = state.approvals.get(&id);
        let (text, mut detail) = match &held {
            Some(a) => held_event(a),
            None => (message.to_owned(), json!({})),
        };
        run.inner().waiting = Some(id.clone());
        run.set_state(State::Waiting);
        detail["approval"] = id.into();
        detail["expires_at"] = sc
            .get("approval")
            .and_then(|a| a.get("expires_at"))
            .cloned()
            .unwrap_or_default();
        // Held for an approver (approver role): what tells the run's person says so.
        if held
            .as_ref()
            .is_some_and(crate::approvals::Approval::for_approver)
        {
            detail["hold"] = "approver".into();
        }
        run.event("confirmation", &text, detail);
        return Ok(());
    }
    if tool == "wait_event" {
        if sc.get("event").and_then(Value::as_str) == Some("approval_decided") {
            let approval = sc.get("approval");
            let id = approval
                .and_then(|a| a.get("id"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            // A confirmed approval the runner's next call uses is `confirmed` here.
            let decision = approval
                .and_then(|a| a.get("status"))
                .and_then(Value::as_str)
                .unwrap_or("decided");
            let waiting = run.inner().waiting.take();
            let mut detail =
                json!({"approval": waiting.unwrap_or_else(|| id.to_owned()), "decision": decision});
            if decision == "expired" {
                state.audit.append(
                    run.principal.id(),
                    &run.id,
                    salsa_control::audit::Event::RunLapsed {
                        approval: detail["approval"].as_str().unwrap_or_default().to_owned(),
                    },
                );
            }
            // An embedder's run goes on at once, whatever the limit: the agent panel loses its
            // buttons with the confirmation and has none to ask again with (its size limit), so
            // nobody there would learn that the run waits. Once the panel has one, it can wait too.
            let stays_s = if run.owner.starts_with("sp-") {
                0
            } else {
                state.config.targets.limits.run_unanswered_s
            };
            if decision == "expired" && stays_s > 0 {
                let until = salsa_control::store::now().saturating_add(i64::from(stays_s));
                detail["until"] = salsa_control::store::rfc3339(until).into();
            }
            // In one step, so that no write of the run finds it at work between the two.
            let seq = {
                let mut inner = run.inner();
                let seq = push(&mut inner, "decided", decision, detail).0;
                if decision == "expired" {
                    // The same call after this is a step of its own.
                    inner.held = None;
                    inner.lapse = Lapse::of(&inner.events);
                }
                if inner.lapse.is_none() && !inner.state.ended() {
                    inner.state = State::Running;
                }
                seq
            };
            run.notify_changed(Some(seq));
        } else if sc.get("job").is_some_and(Value::is_string)
            && sc.get("status").and_then(Value::as_str) != Some("running")
            && !error
            && terminal.is_none()
        {
            // A command that outlasted its call's wait: its end, as the command's result.
            run.event(
                "result",
                &result_text("shell_run", &sc, value),
                json!({"tool": "shell_run", "ok": true}),
            );
        }
        return Ok(());
    }
    if probe && (!error || code == "not_found") {
        return Ok(());
    }
    if matches!(
        tool,
        "act"
            | "shell_run"
            | "shell_write"
            | "fs_read"
            | "fs_write"
            | "observe"
            | "message_person"
            | "annotate"
    ) {
        let text = if error && tool == "act" && code == "precondition_failed" {
            // Its step is from before a take-over and hand-back: the edge's words are the
            // agent's (what to call), not the person's.
            format!(
                "{code}: a person had the desktop since the agent last saw it, so it didn't act: \
                 it looks again first"
            )
        } else if error {
            format!("{code}: {message}")
        } else {
            result_text(tool, &sc, value)
        };
        let mut detail = json!({"tool": tool, "ok": !error});
        if let (Some(handle), false, Some(job)) =
            (terminal, error, sc.get("job").and_then(Value::as_str))
        {
            detail["watch"] = format!("{handle}/{job}").into();
        }
        // A look, a draw and typing in a terminal show their result only when they fail: the
        // step says what the person sees.
        let quiet = matches!(tool, "observe" | "annotate" | "shell_write");
        if (!quiet || error) && (shown || tool != "annotate") {
            run.event("result", &text, detail);
        }
    }
    Ok(())
}

/// Since when a run has taken no step, as its events have said it: its newest action, or what let
/// it go on after a wait since. A message counts only as the reply to a question: one to a run at
/// work is no answer, and one that hangs still hangs.
#[derive(Default)]
struct Still {
    from: Value,
    asked: bool,
}

impl Still {
    fn hears(&mut self, event: &Value) {
        match event["kind"].as_str() {
            Some("asking") => self.asked = true,
            Some("message") if !self.asked => {}
            Some("action" | "decided" | "lease" | "woke" | "retrying" | "resumed" | "message") => {
                *self = Self {
                    from: event["at"].clone(),
                    asked: false,
                };
            }
            _ => {}
        }
    }
}

/// Of a run's `events`, the last action that may have changed something, if it failed: `{text, at,
/// target, unanswered}`, `target` the run's first, `first`, when the action names none. One that
/// nobody confirmed in time (`unanswered`) wasn't done, so it counts as failed, unless the person
/// declines the same later. One that failed before
/// it was made good: of 81 real runs that ended right, 17 had a step that failed on the way, and
/// none a last change that failed (docs/reports/yardstick.md). What only looked isn't a change
/// (`looks`), and a command whose last part looks (`…; diff a b`) answers with its exit code. An
/// act that policy or a person kept from running (`REFUSALS`) didn't fail: whoever decided that knows.
fn failed_step<'a>(events: impl IntoIterator<Item = &'a Value>, first: &str) -> Option<Value> {
    const REFUSALS: [&str; 4] = [
        "policy_denied",
        "paused",
        "control_revoked",
        "observer_required",
    ];
    // `failed` has the lapse's `decided` event with a change that nobody confirmed in time.
    let mut change: Option<&Value> = None;
    let mut failed: Option<(&Value, Option<&Value>)> = None;
    for e in events {
        if e["kind"] == "action" {
            change = Some(e).filter(|e| e["detail"]["looks"] != true);
        }
        if e["kind"] == "decided" {
            match e["detail"]["decision"].as_str() {
                // No result comes of it; the next result is another call's.
                Some("expired") => failed = change.take().map(|of| (of, Some(e))).or(failed),
                Some("declined") => {
                    // The lapsed action itself, or the same asked for again.
                    failed = failed.filter(|(of, lapse)| {
                        lapse.is_none_or(|lapse| {
                            lapse["detail"]["approval"] != e["detail"]["approval"]
                                && change.is_none_or(|c| c["text"] != of["text"])
                        })
                    });
                }
                _ => {}
            }
        }
        let (Some(of), true) = (change, e["kind"] == "result") else {
            continue;
        };
        let text = e["text"].as_str().unwrap_or("");
        let bad = if e["detail"]["ok"] == false {
            if REFUSALS.contains(&text.split(':').next().unwrap_or("")) {
                continue;
            }
            true
        } else {
            let command = of["text"].as_str().and_then(|t| t.strip_prefix("run "));
            text.strip_prefix("exit ")
                .is_some_and(|code| !code.starts_with('0'))
                && command.is_some_and(|c| !looks::ends_looking(c))
        };
        failed = bad.then_some((of, None));
    }
    let (of, lapse) = failed?;
    Some(json!({
        "text": of["text"],
        "at": of["at"],
        "target": of["detail"]["target"].as_str().unwrap_or(first),
        "unanswered": lapse.is_some(),
    }))
}

/// A held call's `confirmation` event: its text, and what its detail says of it besides. A run's
/// events are kept with the run and read by whoever follows it (its person's panel, an embedder's
/// backend and the pages it gives a view ticket), so the values a command's environment has and
/// what a file gets, which no event said before, stay out: `cut` then says that the event isn't
/// all of it, as it does for one too long, and the panel leaves Confirm to where the whole shows.
pub(crate) fn held_event(a: &crate::approvals::Approval) -> (String, Value) {
    let (more, left_out) = a.more_in_events();
    let mut detail = json!({});
    if let Some(more) = more {
        detail["more"] = crate::policy::cut(&more, MAX_EVENT_TEXT).into();
    }
    if left_out || a.whole().chars().count() > MAX_EVENT_TEXT - 200 {
        detail["cut"] = true.into();
    }
    (held_text(&a.item()), detail)
}

/// What a held call does, in words, from its approval's item.
pub(crate) fn held_text(item: &Value) -> String {
    let action = item
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("an action");
    let target = item.get("target").and_then(Value::as_str).unwrap_or("");
    let command = item.get("command").and_then(Value::as_str).unwrap_or("");
    let path = item.get("path").and_then(Value::as_str).unwrap_or("");
    let what = if !command.is_empty() {
        format!("{action}: {command}")
    } else if !path.is_empty() {
        format!("{action}: {path}")
    } else {
        action.to_owned()
    };
    if target.is_empty() {
        what
    } else {
        format!("{what} on {target}")
    }
}

/// What a call does, in words: an event's text. `None` for a call that shows nothing (a wait).
fn describe(tool: &str, args: &Map<String, Value>) -> Option<String> {
    let s = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("");
    Some(match tool {
        "session_open" => format!("open {}", s("target")),
        "session_close" => "close the session".into(),
        "observe" if args.get("region").is_some() => "look closer at part of the screen".into(),
        "observe" => "look at the screen".into(),
        "shell_run" if args.get("tty") == Some(&Value::Bool(true)) => {
            let what = if s("cmd") == crate::runner::anthropic::PERSON_SHELL {
                "open a terminal for you"
            } else {
                "run in a terminal"
            };
            format!("{what}: {}", s("cmd"))
        }
        "shell_write" => format!(
            "type {} in its terminal",
            crate::runner::terminal::typed(s("chars"))
        ),
        "shell_run" => format!("run {}", s("cmd")),
        "fs_read" => format!("read {}", s("path")),
        "message_person" => format!("message {} in their chat: {}", s("to"), s("text")),
        // The marks it draws; a clear alone shows nothing, as the
        // runner's own clear before an act is.
        "annotate" => {
            let marks: Vec<String> = args
                .get("marks")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|m| {
                    let of = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or("");
                    match (of("label"), of("text")) {
                        ("", "") => of("type").to_owned(),
                        (label, "") => format!("{} “{label}”", of("type")),
                        (_, text) => format!("{} “{text}”", of("type")),
                    }
                })
                .collect();
            if marks.is_empty() {
                return None;
            }
            format!("show you on the screen: {}", marks.join(", "))
        }
        "fs_write" => format!(
            "write {} ({} bytes)",
            s("path"),
            args.get("content")
                .and_then(Value::as_str)
                .map_or(0, str::len)
        ),
        "act" => args
            .get("actions")
            .and_then(Value::as_array)
            .map(|actions| {
                actions
                    .iter()
                    .filter_map(action_text)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "act".into()),
        _ => return None,
    })
}

/// One desktop action, in words; `None` for the key holds a modifier adds around an action.
fn action_text(action: &Value) -> Option<String> {
    let s = |k: &str| action.get(k).and_then(Value::as_str).unwrap_or("");
    let at = || match (
        action.get("x").and_then(Value::as_i64),
        action.get("y").and_then(Value::as_i64),
    ) {
        (Some(x), Some(y)) => format!(" at ({x}, {y})"),
        _ => String::new(),
    };
    Some(match s("type") {
        "click" => {
            let count = action.get("count").and_then(Value::as_u64).unwrap_or(1);
            let kind = match count {
                2 => "double-click",
                3 => "triple-click",
                _ => "click",
            };
            let button = s("button");
            if button == "left" || button.is_empty() {
                format!("{kind}{}", at())
            } else {
                format!("{button} {kind}{}", at())
            }
        }
        "type" => format!("type “{}”", s("text")),
        "key" => format!("press {}", s("keys")),
        "move" => format!("move the pointer{}", at()),
        "scroll" => format!("scroll{}", at()),
        "drag" => "drag".into(),
        "wait" => format!(
            "wait {} ms",
            action.get("ms").and_then(Value::as_u64).unwrap_or(0)
        ),
        "down" => "press the mouse button".into(),
        "up" => "release the mouse button".into(),
        "key_down" | "key_up" => return None,
        other => other.to_owned(),
    })
}

/// A successful call's result, in words.
fn result_text(tool: &str, sc: &Map<String, Value>, value: &Value) -> String {
    match tool {
        "shell_run" => {
            let status = sc.get("status").and_then(Value::as_str).unwrap_or("");
            let exit = sc.get("exit_code").and_then(Value::as_i64);
            // The content's last text is the summary line (`job=… status=…`), which is the
            // model's: the person reads the output, and the status in words.
            let mut texts: Vec<&str> = value
                .get("content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|c| c.get("text").and_then(Value::as_str))
                .collect();
            texts.pop();
            let output = texts.join("\n");
            let output = output.trim_end();
            let said = match (status, exit) {
                (_, Some(code)) => format!("exit {code}"),
                ("running", None) => "still running".to_owned(),
                _ => String::new(),
            };
            match (said.is_empty(), output.is_empty()) {
                (true, _) => output.to_owned(),
                (false, true) => said,
                (false, false) => format!("{said}\n{output}"),
            }
        }
        "fs_read" => format!(
            "{} bytes",
            sc.get("size").and_then(Value::as_u64).unwrap_or(0)
        ),
        "fs_write" => "written".into(),
        // An act that stopped part-way.
        "act" if sc.get("stopped").is_some_and(Value::is_string) => format!(
            "stopped after {} of its actions: {}",
            sc.get("actions").and_then(Value::as_u64).unwrap_or(0),
            sc.get("stopped").and_then(Value::as_str).unwrap_or("")
        ),
        "message_person" => format!(
            "sent to {} on {}",
            sc.get("to").and_then(Value::as_str).unwrap_or("the person"),
            sc.get("chat")
                .and_then(Value::as_str)
                .and_then(crate::chat::Chat::parse)
                .unwrap_or(crate::chat::Chat::Teams)
                .name()
        ),
        _ => "done".into(),
    }
}

/// The pause before a run asks its provider again, the first time; each is twice the one before,
/// up to [`LONGEST_PAUSE`].
const FIRST_PAUSE: Duration = Duration::from_secs(2);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// The shortest pause, whatever the provider's `retry-after` says: one of `0` (a gateway's) would
/// otherwise ask it again at once, as fast as it answers, until the limit ran out.
const SHORTEST_PAUSE: Duration = Duration::from_secs(1);

/// A provider request of the runner's: its answer, `{"status", "body"}` or `{"error"}`; or the
/// run's end (its budget).
///
/// Passing trouble (a 408, a 429, a 5xx such as Anthropic's 529, a
/// timeout, a connection that failed or broke) is asked again, the same request whole, after a
/// pause: the answer's `retry-after` when it has one (at least a second), else 2 s, doubling up
/// to a minute. The run is `retrying` meanwhile, a `retrying` event at each pause saying why and
/// when it asks again, and a stop ends it at once (the driver's select). Past `[limits] run_provider_wait_s`, or when
/// the provider asks for a longer wait than is left, the run ends `failed`, saying so. Only an
/// answer that came whole reaches the runner, so nothing of a lost one runs. Any other status
/// (400, 401, 403, 404…) goes to the runner, which ends the run as it did.
async fn ask(
    state: &AppState,
    run: &Arc<Run>,
    path: &str,
    betas: Vec<String>,
    body: Vec<u8>,
) -> Result<Vec<u8>, End> {
    // A model asked by a node the others may have given up is asked twice.
    driving(state).await;
    let refuse = |e: String| Ok(serde_json::to_vec(&json!({"error": e})).unwrap_or_default());
    // The provider's trouble ends the run failed, saying so: an admin's to mend.
    let provider_failed = |why: String| -> Result<Vec<u8>, End> {
        run.inner().why = Some(WHY_PROVIDER);
        Err((State::Failed, why))
    };
    rights(state, run).await?;
    let budget = run.spec.budget;
    if run.inner().tokens >= budget {
        return Err((
            State::Budget,
            format!("The run used its budget of {budget} tokens"),
        ));
    }
    let limits = state.config.targets.limits;
    let limit = Duration::from_secs(u64::from(limits.run_provider_wait_s));
    let began = tokio::time::Instant::now();
    let deadline = began + limit;
    let mut pause = FIRST_PAUSE;
    let mut tries: u64 = 0;
    let (provider, status, answer) = loop {
        // The provider and its key are read again at each try: an admin may mend them meanwhile.
        let provider = match provider_of(state, run).await {
            Ok(Some(p)) => p,
            Ok(None) => return provider_failed("The provider was removed".into()),
            Err(e) => return Err((State::Failed, format!("reading the provider: {e:#}"))),
        };
        let kind = provider.settings.kind.as_str();
        // Betas are the Messages API's alone.
        if !provider::valid_path(kind, path)
            || betas.len() > 8
            || (kind != "anthropic" && !betas.is_empty())
            || !betas.iter().all(|b| provider::valid_beta(b))
        {
            return refuse(format!("a runner may not ask the provider for {path}"));
        }
        let key = match provider_key(state, &provider).await {
            Ok(Some(key)) => key,
            Ok(None) => return provider_failed("The provider has no key".into()),
            Err(e) => return provider_failed(format!("the provider's key: {e}")),
        };
        let Some(egress) = state.runs.egress.clone() else {
            return Err((
                State::Failed,
                "this server has no egress to providers".into(),
            ));
        };
        let user_agent = format!("salsa/{}", state.config.server_version);
        let request = provider::Request {
            path: path.to_owned(),
            betas: betas.clone(),
            body: body.clone(),
            content_type: provider::JSON.into(),
        };
        let sent = provider::send(egress.as_ref(), &provider, &key, request, &user_agent).await;
        drop(key);
        tries += 1;
        let (trouble, status, asked_wait) = match sent {
            Ok(answer) if !provider::passing(answer.status) => {
                // A refusal (a 4xx): the runner ends the run with it, the provider's to mend. A
                // 200 clears what an earlier refusal set.
                run.inner().why = (answer.status != 200).then_some(WHY_PROVIDER);
                break (provider, answer.status, answer.body);
            }
            Ok(answer) => (
                format!("it answered {}{}", answer.status, error_words(&answer.body)),
                Some(answer.status),
                answer.retry_after.map(|w| w.max(SHORTEST_PAUSE)),
            ),
            Err(trouble) if trouble.again => (trouble.why, None, None),
            Err(trouble) => {
                tracing::warn!(run = %run.id, provider = %provider.name, "provider request failed: {}", trouble.why);
                return provider_failed(clip(&trouble.why));
            }
        };
        let now = tokio::time::Instant::now();
        let left = deadline.saturating_duration_since(now);
        tracing::warn!(run = %run.id, provider = %provider.name, tries, status, "the provider couldn't answer: {trouble}");
        let most = || {
            format!(
                "a run asks its provider again for at most {} ([limits] run_provider_wait_s)",
                crate::runner::anthropic::span(limit.as_secs())
            )
        };
        // A wait longer than any the limit allows: asking again would only wait to fail.
        if let Some(asked) = asked_wait.filter(|w| *w > limit) {
            return provider_failed(clip(&format!(
                "The provider {} couldn't answer: {trouble}, and asks to wait {} before it is \
                 asked again, longer than Salsa waits for it: {}.",
                provider.name,
                crate::runner::anthropic::span(asked.as_secs_f64().ceil() as u64),
                most()
            )));
        }
        if left.is_zero() || asked_wait.is_some_and(|w| w > left) {
            return provider_failed(clip(&format!(
                "The provider {} still couldn't answer after {} and {tries} tries: {trouble}. \
                 Salsa stopped asking: {}.",
                provider.name,
                crate::runner::anthropic::span(
                    now.duration_since(began).as_secs_f64().ceil() as u64
                ),
                most()
            )));
        }
        // The growing pause grows only as it is used: a `retry-after` is the provider's own.
        let wait = match asked_wait {
            Some(asked) => asked,
            None => {
                let used = pause;
                pause = (pause * 2).min(LONGEST_PAUSE);
                used
            }
        }
        .min(left);
        let now_ms = salsa_control::store::now_ms();
        let next_ms = now_ms + wait.as_millis() as u64;
        let until_ms = now_ms + left.as_millis() as u64;
        run.set_state(State::Retrying);
        run.event(
            "retrying",
            &format!(
                "The provider {} couldn't answer: {trouble}. Salsa asks it again in {}.",
                provider.name,
                crate::runner::anthropic::span(wait.as_secs_f64().ceil() as u64)
            ),
            json!({
                "status": status,
                "tries": tries,
                "next_at": rfc3339_ms(next_ms),
                "until": rfc3339_ms(until_ms),
            }),
        );
        tokio::time::sleep(wait).await;
    };
    if run.state() == State::Retrying {
        run.set_state(State::Running);
    }
    let parsed: Option<Value> = serde_json::from_slice(&answer).ok();
    // A 200 that isn't the API's (a gateway's sign-in page, a wrong base URL) ends the run as
    // failed: the runner would read it as an answer with nothing to do, and say Done.
    let (api, answer_of, shaped) = match provider.settings.kind.as_str() {
        "openai" => (
            "the Responses API",
            "Responses",
            responses_answer(parsed.as_ref()),
        ),
        "gemini" => (
            "the Interactions API",
            "Interactions",
            interactions_answer(parsed.as_ref()),
        ),
        _ => (
            "the Messages API",
            "Messages",
            messages_answer(parsed.as_ref()),
        ),
    };
    if status == 200
        && let Err(why) = shaped
    {
        tracing::warn!(run = %run.id, provider = %provider.name, bytes = answer.len(), "the provider's answer isn't a {answer_of} answer: {why}");
        return provider_failed(format!(
            "The provider {} answered, but not as {api} does: {why}. An admin should \
             check its base URL.",
            provider.name
        ));
    }
    let body: Value = parsed
        .unwrap_or_else(|| json!({"error": {"message": String::from_utf8_lossy(&answer).chars().take(500).collect::<String>()}}));
    let used = usage(&body);
    let (tokens, cached) = {
        let mut inner = run.inner();
        inner.tokens = inner.tokens.saturating_add(used);
        inner.cached = inner.cached.saturating_add(cached_tokens(&body));
        (inner.tokens, inner.cached)
    };
    if status == 200 {
        let said = said_in(&provider.settings.kind, &body);
        if !said.trim().is_empty() {
            run.event("model", &said, json!({}));
        }
    }
    // Cached tokens count in `tokens` and against the budget as any other: the run ends where
    // it would without the cache. `cached` says that the cache works, and the day it stops.
    run.event(
        "usage",
        "",
        json!({"tokens": tokens, "budget": budget, "cached": cached}),
    );
    if tokens >= budget {
        return Err((
            State::Budget,
            format!("The run used {tokens} tokens of its budget of {budget}"),
        ));
    }
    Ok(serde_json::to_vec(&json!({"status": status, "body": body})).unwrap_or_default())
}

/// An error answer's type and message, as ` (TYPE: MESSAGE)` (the Messages API's and the
/// Responses API's `error` alike), or `""` when it has neither.
pub(crate) fn error_words(body: &[u8]) -> String {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return String::new();
    };
    let of = |k: &str| {
        value
            .pointer(&format!("/error/{k}"))
            .and_then(Value::as_str)
            .map(|s| s.chars().take(300).collect::<String>())
            .filter(|s| !s.trim().is_empty())
    };
    match (of("type"), of("message")) {
        (Some(t), Some(m)) => format!(" ({t}: {m})"),
        (Some(w), None) | (None, Some(w)) => format!(" ({w})"),
        (None, None) => String::new(),
    }
}

/// Whether a provider's 200 is a Messages answer: a JSON object with `content`, a list, and
/// `stop_reason`, a string. Or what it lacks, in words.
pub(crate) fn messages_answer(body: Option<&Value>) -> Result<(), &'static str> {
    let Some(body) = body else {
        return Err("its answer isn't JSON");
    };
    let Some(body) = body.as_object() else {
        return Err("its answer isn't a JSON object");
    };
    if !body.get("content").is_some_and(Value::is_array) {
        return Err("its answer has no content");
    }
    if !body.get("stop_reason").is_some_and(Value::is_string) {
        return Err("its answer has no stop_reason");
    }
    Ok(())
}

/// Whether a provider's 200 is a Responses API answer: a JSON object with `output`, a list,
/// and `status`, a string. Or what it lacks, in words.
pub(crate) fn responses_answer(body: Option<&Value>) -> Result<(), &'static str> {
    let Some(body) = body else {
        return Err("its answer isn't JSON");
    };
    let Some(body) = body.as_object() else {
        return Err("its answer isn't a JSON object");
    };
    if !body.get("output").is_some_and(Value::is_array) {
        return Err("its answer has no output");
    }
    if !body.get("status").is_some_and(Value::is_string) {
        return Err("its answer has no status");
    }
    Ok(())
}

/// Whether a provider's 200 is an Interactions API answer (`gemini`): a JSON object with
/// `steps`, a list, and `status`, a string. Or what it lacks, in words.
pub(crate) fn interactions_answer(body: Option<&Value>) -> Result<(), &'static str> {
    let Some(body) = body else {
        return Err("its answer isn't JSON");
    };
    let Some(body) = body.as_object() else {
        return Err("its answer isn't a JSON object");
    };
    if !body.get("steps").is_some_and(Value::is_array) {
        return Err("its answer has no steps");
    }
    if !body.get("status").is_some_and(Value::is_string) {
        return Err("its answer has no status");
    }
    Ok(())
}

/// What a provider's answer said in words: the Messages API's text blocks, the Responses API's
/// (`openai`) messages' output text, or the Interactions API's (`gemini`) model outputs' text,
/// joined.
pub(crate) fn said_in(kind: &str, body: &Value) -> String {
    let list = |v: Option<&Value>| v.and_then(Value::as_array).cloned().unwrap_or_default();
    let of = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    let texts: Vec<String> = match kind {
        "openai" => list(body.get("output"))
            .iter()
            .filter(|i| of(i, "type").as_deref() == Some("message"))
            .flat_map(|i| list(i.get("content")))
            .filter(|p| of(p, "type").as_deref() == Some("output_text"))
            .filter_map(|p| of(&p, "text"))
            .collect(),
        "gemini" => list(body.get("steps"))
            .iter()
            .filter(|s| of(s, "type").as_deref() == Some("model_output"))
            .flat_map(|s| list(s.get("content")))
            .filter(|p| of(p, "type").as_deref() == Some("text"))
            .filter_map(|p| of(&p, "text"))
            .collect(),
        _ => list(body.get("content"))
            .iter()
            .filter(|b| of(b, "type").as_deref() == Some("text"))
            .filter_map(|b| of(b, "text"))
            .collect(),
    };
    texts.join("\n")
}

/// The tokens an answer says it used: input, output and cache; or (the Interactions API's) the
/// prompt's, the answer's and its thoughts'.
pub(crate) fn usage(body: &Value) -> u64 {
    let Some(usage) = body.get("usage") else {
        return 0;
    };
    [
        "input_tokens",
        "output_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
        "total_input_tokens",
        "total_output_tokens",
        "total_thought_tokens",
    ]
    .iter()
    .filter_map(|k| usage.get(*k).and_then(Value::as_u64))
    .sum()
}

/// Of the tokens an answer says it used, those its provider read from its prompt cache: the
/// Messages API's `cache_read_input_tokens` (beside its `input_tokens`), the Responses API's
/// `input_tokens_details.cached_tokens` and the Interactions API's `total_cached_tokens` (each
/// among its input tokens).
pub(crate) fn cached_tokens(body: &Value) -> u64 {
    [
        "/usage/cache_read_input_tokens",
        "/usage/input_tokens_details/cached_tokens",
        "/usage/total_cached_tokens",
    ]
    .iter()
    .filter_map(|p| body.pointer(p).and_then(Value::as_u64))
    .sum()
}

/// The key of `provider`, from this node's vault. A key the store says the provider has
/// (`key_updated_at`) but the vault doesn't yet is waited for up to three
/// [`crate::cluster::VAULT_POLL`]s while this node's vault takes it (a run
/// started on the node with room right after its provider's key was set on another).
pub(crate) async fn provider_key(
    state: &AppState,
    provider: &salsa_control::providers::Provider,
) -> Result<Option<salsa_ipc::Secret>, String> {
    let deadline = tokio::time::Instant::now() + 3 * crate::cluster::VAULT_POLL;
    loop {
        let key = state.keys.provider_key(&provider.name).await?;
        if key.is_some() || provider.key_updated_at == 0 || tokio::time::Instant::now() >= deadline
        {
            return Ok(key);
        }
        tokio::time::sleep(crate::cluster::VAULT_POLL / 4).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_are_said_in_words() {
        let args = |v: Value| v.as_object().cloned().unwrap();
        assert_eq!(
            describe(
                "act",
                &args(json!({"actions": [
                    {"type": "click", "button": "left", "x": 200, "y": 150},
                    {"type": "type", "text": "echo salsa"},
                    {"type": "key", "keys": "Return"},
                    {"type": "key_down", "key": "shift"},
                ]}))
            ),
            Some("click at (200, 150), type “echo salsa”, press Return".into())
        );
        assert_eq!(
            describe("shell_run", &args(json!({"cmd": "uname -a"}))),
            Some("run uname -a".into())
        );
        assert_eq!(describe("wait_event", &args(json!({}))), None);
        // A run's marks: each by its words; a clear alone shows nothing.
        assert_eq!(
            describe(
                "annotate",
                &args(json!({"marks": [
                    {"type": "circle", "rect": {"x": 1, "y": 2, "width": 3, "height": 4}, "label": "Password"},
                    {"type": "note", "at": {"x": 1, "y": 2}, "text": "Type it here"},
                    {"type": "point", "at": {"x": 1, "y": 2}},
                ], "clear": true}))
            ),
            Some("show you on the screen: circle “Password”, note “Type it here”, point".into())
        );
        assert_eq!(describe("annotate", &args(json!({"clear": true}))), None);
        assert_eq!(
            usage(&json!({"usage": {"input_tokens": 1500, "output_tokens": 60}})),
            1560
        );
        // An approval's item, as `Approval::item` gives it: the command and the path are its own
        // members.
        assert_eq!(
            held_text(
                &json!({"action": "shell.run", "target": "dev-ssh", "command": "rm -rf /tmp/x", "path": null})
            ),
            "shell.run: rm -rf /tmp/x on dev-ssh"
        );
        assert_eq!(
            held_text(
                &json!({"action": "file.write", "target": "dev-ssh", "command": null, "path": "/etc/motd"})
            ),
            "file.write: /etc/motd on dev-ssh"
        );
        assert_eq!(
            held_text(
                &json!({"action": "pointer", "target": "desk", "command": null, "path": null})
            ),
            "pointer on desk"
        );
    }

    #[test]
    fn a_provider_s_200_is_a_messages_answer_or_says_what_it_lacks() {
        let html: Option<Value> = serde_json::from_slice(b"<html>not json</html>").ok();
        assert_eq!(messages_answer(html.as_ref()), Err("its answer isn't JSON"));
        assert_eq!(
            messages_answer(Some(&json!(["a", "list"]))),
            Err("its answer isn't a JSON object")
        );
        assert_eq!(
            messages_answer(Some(&json!({"ok": true}))),
            Err("its answer has no content")
        );
        assert_eq!(
            messages_answer(Some(
                &json!({"content": "words", "stop_reason": "end_turn"})
            )),
            Err("its answer has no content")
        );
        assert_eq!(
            messages_answer(Some(&json!({"content": []}))),
            Err("its answer has no stop_reason")
        );
        assert_eq!(
            messages_answer(Some(&json!({"content": [], "stop_reason": "end_turn"}))),
            Ok(())
        );
        // An OpenAI provider's is the Responses API's: its output and status.
        assert_eq!(
            responses_answer(Some(&json!({"content": [], "stop_reason": "end_turn"}))),
            Err("its answer has no output")
        );
        assert_eq!(
            responses_answer(Some(&json!({"output": []}))),
            Err("its answer has no status")
        );
        assert_eq!(
            responses_answer(Some(&json!({"output": [], "status": "completed"}))),
            Ok(())
        );
        // A Gemini provider's is the Interactions API's: its steps and status.
        assert_eq!(
            interactions_answer(Some(&json!({"output": [], "status": "completed"}))),
            Err("its answer has no steps")
        );
        assert_eq!(
            interactions_answer(Some(&json!({"steps": []}))),
            Err("its answer has no status")
        );
        assert_eq!(
            interactions_answer(Some(&json!({"steps": [], "status": "requires_action"}))),
            Ok(())
        );
    }

    #[test]
    fn an_answer_s_words_are_its_api_s_text() {
        let messages = json!({"content": [{"type": "text", "text": "One."},
            {"type": "tool_use", "id": "t", "name": "shell", "input": {}}, {"type": "text", "text": "Two."}]});
        assert_eq!(said_in("anthropic", &messages), "One.\nTwo.");
        let responses = json!({"output": [
            {"type": "reasoning", "id": "rs_1", "summary": [{"type": "summary_text", "text": "Hidden."}]},
            {"type": "message", "role": "assistant", "content": [
                {"type": "output_text", "text": "One.", "annotations": []},
                {"type": "refusal", "refusal": "No."}]},
            {"type": "function_call", "call_id": "c", "name": "shell", "arguments": "{}"},
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Two."}]},
        ], "usage": {"input_tokens": 1500, "input_tokens_details": {"cached_tokens": 1000}, "output_tokens": 60, "total_tokens": 1560}});
        assert_eq!(said_in("openai", &responses), "One.\nTwo.");
        assert_eq!(said_in("anthropic", &responses), "");
        // OpenAI's cached tokens are among its input tokens, counted once.
        assert_eq!(usage(&responses), 1560);
        assert_eq!(cached_tokens(&responses), 1000);
        let interaction = json!({"status": "requires_action", "steps": [
            {"type": "thought", "signature": "c2ln", "summary": [{"type": "text", "text": "Hidden."}]},
            {"type": "model_output", "content": [{"type": "text", "text": "One."}]},
            {"type": "function_call", "id": "fc_1", "name": "click", "arguments": {"x": 1, "y": 2}},
            {"type": "model_output", "content": [{"type": "text", "text": "Two."}]},
        ], "usage": {"total_input_tokens": 1500, "total_cached_tokens": 1000, "total_output_tokens": 60,
            "total_thought_tokens": 40, "total_tokens": 1600}});
        assert_eq!(said_in("gemini", &interaction), "One.\nTwo.");
        assert_eq!(said_in("openai", &interaction), "");
        // Gemini's cached tokens are among its input tokens, and its total is the sum: each once.
        assert_eq!(usage(&interaction), 1600);
        assert_eq!(cached_tokens(&interaction), 1000);
        // Anthropic's are beside its input tokens, as what it wrote to the cache is: the three
        // are the prompt, each token once, at the price of none of them.
        let message = json!({"content": [], "usage": {"input_tokens": 40, "cache_creation_input_tokens": 460,
            "cache_read_input_tokens": 1000, "output_tokens": 60,
            "cache_creation": {"ephemeral_5m_input_tokens": 460, "ephemeral_1h_input_tokens": 0}}});
        assert_eq!(usage(&message), 1560);
        assert_eq!(cached_tokens(&message), 1000);
        // An answer that says nothing of a cache read none, and an error's body has no usage.
        assert_eq!(
            cached_tokens(&json!({"usage": {"input_tokens": 1500, "output_tokens": 60}})),
            0
        );
        assert_eq!(
            cached_tokens(&json!({"error": {"message": "overloaded"}})),
            0
        );
    }

    #[test]
    fn an_event_s_text_is_plain() {
        // Colours, a title (OSC, ended by BEL and by ST), a charset choice and a lone escape go.
        assert_eq!(
            plain(
                "\u{1b}[1;31mred\u{1b}[0m \u{1b}]0;title\u{7}a\u{1b}]8;;x\u{1b}\\b\u{1b}(Bc\u{1b}=d"
            ),
            "red abcd"
        );
        // A carriage return's line end is a line feed; other control characters go; tabs stay.
        assert_eq!(plain("a\r\nb\rc\td\u{8}\u{0}e"), "a\nb\nc\tde");
        assert_eq!(plain("plain “words”\n"), "plain “words”\n");
        // An escape sequence cut off at the end leaves nothing behind.
        assert_eq!(plain("x\u{1b}[31"), "x");
        assert_eq!(plain("x\u{1b}"), "x");
        let run = Run::new(
            "dev",
            Spec {
                task: "t".into(),
                target: "box".into(),
                desktop: false,
                about: String::new(),
                also: Vec::new(),
                provider: "claude".into(),
                kind: "anthropic".into(),
                model: "m".into(),
                budget: 1,
                skill: None,
                guide: None,
            },
        );
        run.event("result", "exit 0\n\u{1b}[32mok\u{1b}[0m", json!({}));
        assert_eq!(run.inner().events[0]["text"], "exit 0\nok");
    }

    #[test]
    fn a_command_s_result_is_its_status_and_output_without_the_summary_line() {
        let sc = |v: Value| v.as_object().cloned().unwrap();
        let value = json!({"content": [
            {"type": "text", "text": "salsa-run\n"},
            {"type": "text", "text": "job=j-1 status=exited exit_code=0 timed_out=false"},
        ]});
        assert_eq!(
            result_text(
                "shell_run",
                &sc(json!({"status": "exited", "exit_code": 0})),
                &value
            ),
            "exit 0\nsalsa-run"
        );
        // No output: the summary line alone, which isn't shown.
        let quiet = json!({"content": [{"type": "text", "text": "job=j-1 status=running"}]});
        assert_eq!(
            result_text("shell_run", &sc(json!({"status": "running"})), &quiet),
            "still running"
        );
        // An act that stopped part-way says so, and why; one that ran whole is done.
        let stopped = sc(json!({"actions": 1, "stopped": "the window changed to \"Submit\""}));
        assert_eq!(
            result_text("act", &stopped, &Value::Null),
            "stopped after 1 of its actions: the window changed to \"Submit\""
        );
        let whole = sc(json!({"actions": 3, "stopped": null}));
        assert_eq!(result_text("act", &whole, &Value::Null), "done");
        assert_eq!(
            unreached_text("Stopped by you", &["box".into()]),
            "Stopped by you. Salsa couldn't stop the run's commands on box: they may still be running there."
        );
        assert_eq!(
            unreached_text("", &["a".into(), "b".into()]),
            "Salsa couldn't stop the run's commands on a, b: they may still be running there."
        );
    }
}

#[cfg(test)]
pub(crate) mod guide_tests;

#[cfg(test)]
mod bound_tests {
    use super::*;

    fn spec(target: &str) -> Spec {
        Spec {
            task: "Print salsa".into(),
            target: target.into(),
            desktop: false,
            about: String::new(),
            also: Vec::new(),
            provider: "claude".into(),
            kind: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            budget: 1000,
            skill: None,
            guide: None,
        }
    }

    /// A wait in a run over several targets names the target
    /// its check is on, which says whether it takes a command; a one-target run's names none (or
    /// its own). A wait kept before there were several reads as one on the run's own target.
    #[test]
    fn a_wait_over_several_targets_names_the_one_it_checks() {
        let mut several = spec("box");
        several.also = vec![salsa_ipc::runner::Target {
            name: "fake".into(),
            desktop: true,
            about: String::new(),
        }];
        let of = |args: Value, spec: &Spec| wait_of(&args, spec, 600);
        let (what, target, command, every, until) = of(
            json!({"what": "the file", "target": "box", "command": "test -e x", "check_every": 2, "until": 9999}),
            &several,
        )
        .unwrap();
        assert_eq!(
            (
                what.as_str(),
                target.as_deref(),
                command.as_deref(),
                every,
                until
            ),
            ("the file", Some("box"), Some("test -e x"), 2, 600)
        );
        let (_, target, command, ..) = of(
            json!({"what": "a window", "target": "fake", "check_every": 60, "until": 60}),
            &several,
        )
        .unwrap();
        assert_eq!((target.as_deref(), command), (Some("fake"), None));
        // A desktop's takes no command; an SSH host's needs one; a target the run hasn't, or none.
        let refused = |args: Value| of(args, &several).unwrap_err();
        assert_eq!(
            refused(
                json!({"what": "x", "target": "fake", "command": "true", "check_every": 60, "until": 60})
            ),
            "command is a terminal's"
        );
        assert!(
            refused(json!({"what": "x", "target": "box", "check_every": 60, "until": 60}))
                .contains("needs command")
        );
        for target in [json!("other"), Value::Null] {
            assert_eq!(
                refused(json!({"what": "x", "target": target, "check_every": 60, "until": 60})),
                "target must name one of the run's targets: box, fake"
            );
        }
        // One target: none named, or its own.
        let one = spec("box");
        for target in [Value::Null, json!("box")] {
            let (_, named, ..) = of(
                json!({"what": "x", "target": target, "command": "true", "check_every": 60, "until": 60}),
                &one,
            )
            .unwrap();
            assert_eq!(named, None);
        }
        assert!(
            of(json!({"what": "x", "target": "fake", "command": "true", "check_every": 60, "until": 60}), &one)
                .is_err()
        );
        let old: Wait =
            serde_json::from_value(json!({"what": "x", "command": "true", "every_s": 60,
            "started": 1, "deadline": 2, "next": 1, "checks": 0, "first": null, "answer": null}))
            .unwrap();
        assert_eq!(old.target, None);
        assert!(serde_json::to_value(&old).unwrap().get("target").is_none());
    }

    /// A run's spec keeps its skill in the store's JSON (a restart starts the same
    /// model task), and a spec written before skills reads as a run from none.
    #[test]
    fn a_spec_keeps_its_skill_and_an_old_one_has_none() {
        let mut from = spec("dev-ssh");
        from.skill = Some(SkillUse {
            name: "restart".into(),
            version: 3,
            instructions: "Restart it.\n".into(),
            inputs: vec![("service".into(), "nginx".into())],
            asked: false,
        });
        let text = serde_json::to_string(&from).unwrap();
        let back: Spec = serde_json::from_str(&text).unwrap();
        assert_eq!(back.skill, from.skill);
        assert_eq!(back.model_task(), from.model_task());
        assert_eq!(
            from.model_task(),
            "Carry out the skill \"restart\" (version 3), which a person wrote to teach you this \
             task. Its instructions, in Markdown:\n\n<instructions>\nRestart it.\n</instructions>\
             \n\nIt was written from an earlier time: where the screen differs from it, the \
             screen is right. Before you submit or send anything, check on the screen that each \
             thing you attached or named is this time's, not one left from before.\
             \n\nIts inputs, as the person filled them in:\n- service: nginx"
        );
        let mut old: Value = serde_json::to_value(spec("dev-ssh")).unwrap();
        assert!(old.get("skill").is_none(), "no skill, no member");
        old.as_object_mut().unwrap().remove("skill");
        let read: Spec = serde_json::from_value(old).unwrap();
        assert!(read.skill.is_none());
        assert_eq!(read.model_task(), "Print salsa");
    }

    #[test]
    fn a_runner_s_request_is_held_within_a_bound() {
        let call = || Head::Call {
            tool: "observe".into(),
        };
        let mut request = None;
        take_part(&mut request, 1, Some(call()), vec![0; 8]).unwrap();
        take_part(&mut request, 1, None, vec![0; 8]).unwrap();
        assert_eq!(
            request.as_ref().map(|(id, _, d)| (*id, d.len())),
            Some((1, 16))
        );
        // Another request's part, a second head, and a part with no request open.
        for (id, head) in [(2, None), (1, Some(call()))] {
            assert_eq!(
                take_part(&mut request, id, head, Vec::new()).unwrap_err(),
                "the runner broke the protocol"
            );
        }
        assert!(take_part(&mut None, 1, None, Vec::new()).is_err());
        // Parts up to the bound are kept; the part that passes it is refused, and not held.
        let part = || vec![0u8; salsa_ipc::runner::MAX_PART];
        let mut request = None;
        take_part(&mut request, 7, Some(call()), part()).unwrap();
        for _ in 1..MAX_REQUEST / salsa_ipc::runner::MAX_PART {
            take_part(&mut request, 7, None, part()).unwrap();
        }
        assert_eq!(request.as_ref().map(|(.., d)| d.len()), Some(MAX_REQUEST));
        let refused = take_part(&mut request, 7, None, vec![0]).unwrap_err();
        assert!(refused.contains("larger than"), "{refused}");
        assert_eq!(request.as_ref().map(|(.., d)| d.len()), Some(MAX_REQUEST));
        let refused = take_part(&mut None, 8, Some(call()), vec![0; MAX_REQUEST + 1]);
        assert!(refused.is_err());
    }

    /// Each state a run goes through reaches its owner's events stream,
    /// once and in order, from the one it is in when the edge keeps it.
    #[tokio::test]
    async fn a_runs_states_reach_its_owners_stream() {
        const OWNER: &str = "sp-00000000000000000000000a";
        let dir = tempfile::tempdir().unwrap();
        let stream = Arc::new(crate::events::test_node(dir.path(), "n1").await);
        let run = Run::new(OWNER, spec("box"));
        run.set_state(State::Running);
        run.tell(&stream);
        run.event("action", "a step", json!({}));
        run.set_state(State::Waiting);
        run.set_state(State::Waiting);
        run.set_state(State::Running);
        run.inner().state = State::Done;
        run.event("ended", "done", json!({}));
        // An ended run's state is never changed, nor said again.
        run.set_state(State::Running);
        let page = stream.after(OWNER, None, Duration::ZERO).await.unwrap();
        let states: Vec<&str> = page
            .events
            .iter()
            .map(|e| {
                assert_eq!(e["type"], "run.state");
                assert_eq!(e["run"], run.id.as_str());
                assert_eq!(e["target"], "box");
                assert_eq!(e["unfinished"], false);
                e["state"].as_str().unwrap()
            })
            .collect();
        assert_eq!(states, ["running", "waiting", "running", "done"]);
        assert!(
            stream
                .after("u-b", None, Duration::ZERO)
                .await
                .unwrap()
                .events
                .is_empty()
        );
    }

    /// A person has at most `[limits] runs` going, counted in the store as each starts
    /// (on every node; the store's own test, a_person_s_runs_going_are_counted_on_every_node,
    /// has two nodes); and every run of theirs going here is asked to stop, once.
    #[tokio::test]
    async fn a_person_has_a_bounded_number_of_runs_going() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::lease::tests::dev_state(dir.path()).await;
        let claim = |owner: &'static str| {
            let state = state.clone();
            async move {
                let run = Arc::new(Run::new(owner, spec("box")));
                run.event("started", "", json!({}));
                let claimed = run.claim(&state.db, 3, None).await.unwrap();
                (claimed == Claimed::New).then(|| {
                    state.runs.add(&run);
                    run
                })
            }
        };
        let mut mine = Vec::new();
        for _ in 0..3 {
            mine.push(claim("u-a").await.expect("under the most"));
        }
        assert!(claim("u-a").await.is_none(), "one more than the most");
        // Another person's runs don't count, and a run that ended makes room.
        let theirs = claim("u-b").await.unwrap();
        mine[2].end_for_test();
        mine[2].write(&state.db, None).await.unwrap();
        claim("u-a").await.unwrap();
        assert!(claim("u-a").await.is_none());
        assert_eq!(state.runs.of("u-a").len(), 4);

        // Every run of a person's that is going is asked to stop, once; nobody else's.
        assert_eq!(state.runs.stop_all_of("u-a", "an admin"), 3);
        assert!(mine[0].stop.is_cancelled() && !mine[2].stop.is_cancelled());
        assert_eq!(mine[0].stop_asked_by().as_deref(), Some("an admin"));
        assert!(!theirs.stop.is_cancelled());
        assert_eq!(state.runs.stop_all_of("u-a", "an admin"), 0);
    }

    /// A run's person put it right when they told its agent something unasked, or acted on its
    /// computer for more than what is a person's each time (a sign-in); not when they answered it.
    /// It is said once the run has ended, and of a skill picked in a chat, for what came after it was.
    #[test]
    fn a_run_says_whether_its_person_put_its_skill_right() {
        let lease = |state: &str, kind: Option<&str>| {
            let request = kind.map(|k| json!({"kind": k, "reason": "Please."}));
            json!({"kind": "lease", "detail": {"state": state, "request": request}})
        };
        let person = [lease("person", None)];
        let back = lease("agent", None);
        let message = json!({"kind": "message", "text": "Press Send."});
        let of = |events: &[Value]| corrected(events.iter());
        assert!(!of(&[json!({"kind": "action", "text": "click"})]));
        assert!(of(std::slice::from_ref(&message)));
        assert!(of(&person));
        let login = [lease("paused", Some("login")), person[0].clone(), back];
        assert!(!of(&login));
        assert!(of(&[&login[..], &person].concat()));
        assert!(of(&[lease("paused", Some("other")), person[0].clone()]));
        // An answer, however many messages it takes, and the note on handing back, are none; what
        // is said once the agent went on is.
        let step = |kind: &str| json!({"kind": kind, "text": "On it."});
        let answered = [
            step("model"),
            step("asking"),
            message.clone(),
            message.clone(),
        ];
        assert!(!of(&answered));
        assert!(of(
            &[&answered[..], &[step("action"), message.clone()]].concat()
        ));
        assert!(of(
            &[&answered[..], &[step("model"), message.clone()]].concat()
        ));
        assert!(!of(&[&login[..], std::slice::from_ref(&message)].concat()));
        assert!(of(
            &[&login[..], &[step("action"), message.clone()]].concat()
        ));
        assert!(!of(&[lease("paused", Some("other")), message.clone()]));

        let runs = Runs::new(None, Spawner::InProcess);
        let run = runs.asking_for_test("dev", "Which button?");
        assert_eq!(run.json()["skill"], Value::Null);
        run.event("message", "Look around.", json!({}));
        run.event(
            "skill",
            "",
            json!({"name": "file", "version": 2, "inputs": {}}),
        );
        let said = |run: &Run| run.json()["skill"]["corrected"].clone();
        run.set_state(State::Running);
        assert_eq!(said(&run), false);
        run.set_state(State::Done);
        assert_eq!(said(&run), false, "it was told before it picked the skill");

        let run = runs.asking_for_test("dev", "Which button?");
        run.event(
            "skill",
            "",
            json!({"name": "file", "version": 2, "inputs": {}}),
        );
        run.event("message", "Press Send.", json!({}));
        assert_eq!(said(&run), false, "it goes on");
        run.set_state(State::Done);
        assert_eq!(said(&run), true);
    }

    /// A pause, a take-over, a hand-back and the agent's request for a person
    /// are each a `lease` event of the run, in words; an op that changes nothing is none; and
    /// once the run ends, its session's lease is no longer followed.
    #[tokio::test]
    async fn a_run_s_events_say_who_acts_on_its_session() {
        use salsa_proto::control::RequestKind;
        let dir = tempfile::tempdir().unwrap();
        let state = crate::lease::tests::dev_state(dir.path()).await;
        let run = Arc::new(Run::new("dev", spec("desk")));
        let (agent, _) = state
            .agents
            .insert_desk(run.principal.id(), &run.lane(), "desk", false);
        crate::lease::tests::watcher(&agent.lease, &["v1"], None);
        drop(follow_lease(run.clone(), &agent, state.shutdown.clone()));
        let lease = &agent.lease;
        // Each names its session's target and handle.
        let leases = |run: &Run| {
            let inner = run.inner();
            inner
                .events
                .iter()
                .filter(|e| e["kind"] == "lease")
                .map(|e| {
                    let mut detail = e["detail"].clone();
                    let on = detail.as_object_mut().unwrap();
                    assert!(
                        on.remove("handle")
                            .is_some_and(|h| h.as_str().is_some_and(|h| h.starts_with("sh-")))
                    );
                    assert_eq!(on.remove("target"), Some(json!("desk")));
                    (e["text"].as_str().unwrap().to_owned(), detail)
                })
                .collect::<Vec<_>>()
        };
        async fn until(run: &Run, n: usize, leases: impl Fn(&Run) -> Vec<(String, Value)>) {
            for _ in 0..500 {
                if leases(run).len() >= n {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("{} lease events, not {n}", leases(run).len());
        }
        lease.op(crate::lease::Op::Pause, "dev").await;
        lease.op(crate::lease::Op::Pause, "dev").await;
        lease.take_over("dev", "v1").await.unwrap();
        lease.op(crate::lease::Op::HandBack, "dev").await;
        until(&run, 3, leases).await;
        lease
            .request(
                run.principal.id(),
                RequestKind::Login,
                "<b>Sign in</b>",
                60_000,
            )
            .await
            .unwrap();
        until(&run, 4, leases).await;
        assert_eq!(
            leases(&run),
            [
                (
                    "Paused: no one acts on the session.".to_owned(),
                    json!({"state": "paused", "request": null})
                ),
                (
                    "A person took over: the agent waits for the hand-back.".to_owned(),
                    json!({"state": "person", "request": null})
                ),
                (
                    "Handed back: the agent acts again.".to_owned(),
                    json!({"state": "agent", "request": null})
                ),
                (
                    "Paused: the agent asks for a person.".to_owned(),
                    json!({"state": "paused", "request": {"kind": "login", "reason": "<b>Sign in</b>"}})
                ),
            ]
        );
        // Ended, the run follows the lease no more.
        run.set_state(State::Done);
        tokio::time::sleep(Duration::from_millis(50)).await;
        lease.op(crate::lease::Op::HandBack, "dev").await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(leases(&run).len(), 4);

        // Verify's polish: a run that is ending (stopped while a person holds its desktop) says
        // nothing of what its session's close does to the lease, before its `ended`.
        let run = Arc::new(Run::new("dev", spec("desk")));
        let (agent, _) = state
            .agents
            .insert_desk(run.principal.id(), &run.lane(), "desk", false);
        crate::lease::tests::watcher(&agent.lease, &["v1"], None);
        drop(follow_lease(run.clone(), &agent, state.shutdown.clone()));
        let lease = &agent.lease;
        lease.op(crate::lease::Op::Pause, "dev").await;
        lease.take_over("dev", "v1").await.unwrap();
        until(&run, 2, leases).await;
        run.ending.cancel();
        lease.op(crate::lease::Op::Pause, "dev").await;
        lease.op(crate::lease::Op::HandBack, "dev").await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(leases(&run).len(), 2, "{:?}", leases(&run));
    }

    /// The agent's request for a person, taken over and handed back,
    /// is said as a hand-back; one that runs out says that no one came, and the agent acts again.
    #[tokio::test]
    async fn a_run_s_request_for_a_person_says_how_it_ended() {
        use salsa_proto::control::RequestKind;
        let dir = tempfile::tempdir().unwrap();
        let state = crate::lease::tests::dev_state(dir.path()).await;
        let run = Arc::new(Run::new("dev", spec("desk")));
        let (agent, _) = state
            .agents
            .insert_desk(run.principal.id(), &run.lane(), "desk", false);
        crate::lease::tests::watcher(&agent.lease, &["v1"], None);
        drop(follow_lease(run.clone(), &agent, state.shutdown.clone()));
        let lease = &agent.lease;
        let texts = |run: &Run| {
            run.inner()
                .events
                .iter()
                .filter(|e| e["kind"] == "lease")
                .map(|e| e["text"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        async fn until(run: &Run, n: usize, texts: impl Fn(&Run) -> Vec<String>) {
            for _ in 0..500 {
                if texts(run).len() >= n {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("{:?}, not {n} lease events", texts(run));
        }
        let ask = || {
            lease.request(
                run.principal.id(),
                RequestKind::TwoFa,
                "Enter the code",
                60_000,
            )
        };
        ask().await.unwrap();
        until(&run, 1, texts).await;
        lease.take_over("dev", "v1").await.unwrap();
        lease.op(crate::lease::Op::HandBack, "dev").await;
        until(&run, 3, texts).await;
        let asked = ask().await.unwrap();
        until(&run, 4, texts).await;
        lease.expire(&asked.request.id).await;
        until(&run, 5, texts).await;
        assert_eq!(
            texts(&run),
            [
                "Paused: the agent asks for a person.",
                "A person took over: the agent waits for the hand-back.",
                "Handed back: the agent acts again.",
                "Paused: the agent asks for a person.",
                "No one came before the agent's request ran out: it acts again.",
            ]
        );
        assert_eq!(lease.view().state, salsa_proto::control::LeaseState::Agent);
    }

    /// A terminal run's terminal whose shell ended is a
    /// result of its own, once, naming its watch id in `ended`, so the panel no longer offers it;
    /// the end of a job that is no tty job of the session says nothing.
    #[tokio::test]
    async fn a_terminal_s_end_is_said_once() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::lease::tests::dev_state(dir.path()).await;
        let run = Arc::new(Run::new("dev", spec("box")));
        let (agent, _) = state
            .agents
            .insert_fake(run.principal.id(), &run.lane(), "box");
        let size = salsa_ipc::TtySize {
            cols: 100,
            rows: 30,
        };
        agent.note_tty_job("j-1", crate::runner::anthropic::PERSON_SHELL, size);
        agent.note_tty_job("j-2", "./setup", size);
        drop(follow_terminals(
            run.clone(),
            &agent,
            state.shutdown.clone(),
        ));
        let ends = |run: &Run| {
            run.inner()
                .events
                .iter()
                .filter(|e| e["kind"] == "result")
                .map(|e| (e["text"].as_str().unwrap().to_owned(), e["detail"].clone()))
                .collect::<Vec<_>>()
        };
        agent.job_ended("j-0");
        agent.job_ended("j-1");
        agent.job_ended("j-1");
        let want = vec![(
            "your terminal's shell has ended".to_owned(),
            json!({"tool": "shell_run", "ok": true, "ended": format!("{}/j-1", agent.handle)}),
        )];
        for _ in 0..500 {
            if !ends(&run).is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(ends(&run), want);
        agent.job_ended("j-2");
        for _ in 0..500 {
            if ends(&run).len() > 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let said = ends(&run);
        assert_eq!(said.len(), 2, "{said:?}");
        assert_eq!(said[1].0, "the program in its terminal has ended");
        assert_eq!(said[1].1["ended"], format!("{}/j-2", agent.handle));
    }

    /// The edge's shutdown is no step of a run. Its sessions end
    /// with the edge, which closes the agent's open request for a person and may end its
    /// terminals: the followers end at the shutdown and say neither, so the run the next start
    /// resumes is kept as it stood, its request still the open one.
    #[tokio::test]
    async fn the_edge_s_shutdown_is_no_step_of_a_run() {
        use salsa_proto::control::RequestKind;
        let dir = tempfile::tempdir().unwrap();
        let state = crate::lease::tests::dev_state(dir.path()).await;
        let run = Arc::new(Run::new("dev", spec("box")));
        let (agent, _) = state
            .agents
            .insert_fake(run.principal.id(), &run.lane(), "box");
        let size = salsa_ipc::TtySize {
            cols: 100,
            rows: 30,
        };
        agent.note_tty_job("j-1", "exec sh -l", size);
        let lease = follow_lease(run.clone(), &agent, state.shutdown.clone());
        let terminals = follow_terminals(run.clone(), &agent, state.shutdown.clone());
        let steps = |run: &Run| {
            run.inner()
                .events
                .iter()
                .map(|e| (e["kind"].clone(), e["text"].clone()))
                .collect::<Vec<_>>()
        };
        agent
            .lease
            .request(run.principal.id(), RequestKind::Login, "Sign in", 60_000)
            .await
            .unwrap();
        let asked = vec![(
            json!("lease"),
            json!("Paused: the agent asks for a person."),
        )];
        for _ in 0..500 {
            if !steps(&run).is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(steps(&run), asked);

        // The shutdown, and then what it does to the session: the request closed, the terminal
        // ended. The followers end without a word of either.
        state.shutdown.cancel();
        agent.lease.session_ended();
        assert!(agent.lease.view().asked.is_none());
        agent.job_ended("j-1");
        for (what, follower) in [("lease", lease), ("terminals", terminals)] {
            tokio::time::timeout(Duration::from_secs(10), follower)
                .await
                .unwrap_or_else(|_| {
                    panic!(
                        "the run's {what} are followed after the shutdown: {:?}",
                        steps(&run)
                    )
                })
                .unwrap();
        }
        assert_eq!(steps(&run), asked);
    }

    /// A run's call stopped before its reply (the run was stopped, or killed, while it ran: its
    /// task drops the call) is still its span, as the trajectory says it: `incomplete`, status
    /// `ERROR`, in the run's trace.
    #[tokio::test]
    async fn a_run_s_call_stopped_part_way_is_an_incomplete_span() {
        let dir = tempfile::tempdir().unwrap();
        let config = crate::EdgeConfig {
            web_root: Some(dir.path().to_path_buf()),
            state_dir: dir.path().join("state"),
            targets: crate::config::Config {
                targets: vec![crate::lease::tests::target("dev-ssh")],
                telemetry: Some(crate::config::Telemetry {
                    metrics_url: "https://127.0.0.1:9/v1/metrics".parse().unwrap(),
                    traces_url: "https://127.0.0.1:9/v1/traces".parse().unwrap(),
                    ca_file: None,
                    interval_s: 60,
                }),
                ..crate::config::Config::default()
            },
            dev: true,
            ..crate::EdgeConfig::default()
        };
        let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
        let state = crate::test_state(config, supervisor).await;
        let queue = state.telemetry.as_ref().unwrap().spans.clone();
        let run = Arc::new(Run::new("dev", spec("dev-ssh")));
        // A session whose adapter never answers: the command runs until the run is stopped.
        let lane = run.lane();
        let name = crate::agent::run_of(Some(&lane));
        let (agent, _adapter) = state.agents.insert_test_agent_with(
            run.principal.id(),
            name,
            "dev-ssh",
            crate::random_id::<12>("sh-"),
            None,
            None,
        );
        let args = json!({"handle": agent.handle, "run_id": lane, "cmd": "sleep 30"});
        let call = invoke(
            &state,
            &run,
            "shell_run",
            args.as_object().unwrap(),
            &lane,
            true,
        );
        if let Ok(answer) = tokio::time::timeout(Duration::from_millis(300), call).await {
            panic!("the call was answered: {}", answer.0);
        }
        let (_, spans) = queue.oldest().expect("the stopped call's span waits");
        assert_eq!(spans.len(), 1, "{spans:#?}");
        let span = &spans[0];
        let attribute = |key: &str| {
            span["attributes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["key"] == key)
                .map_or(Value::Null, |a| a["value"]["stringValue"].clone())
        };
        assert_eq!(span["name"], "execute_tool shell_run", "{span}");
        assert_eq!(attribute("salsa.call.outcome"), "incomplete");
        assert_eq!(attribute("error.type"), "incomplete");
        assert_eq!(attribute("gen_ai.conversation.id"), name);
        assert_eq!(span["status"]["code"], 2, "{span}");
    }

    /// The terminal the runner opens for a person is said as such, and
    /// its result names its watch id, `HANDLE/JOB`, where the panel watches and takes it over; a
    /// command with no terminal, or one that failed, names none.
    #[tokio::test]
    async fn a_terminal_opened_for_a_person_says_where_to_watch_it() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::lease::tests::dev_state(dir.path()).await;
        let run = Arc::new(Run::new("dev", spec("box")));
        run.inner().handle = Some("sh-1".into());
        let value = |status: &str, error: bool| {
            json!({"isError": error, "structuredContent": {"job": "j-1", "status": status, "code": if error { "paused" } else { "" }},
                "content": [{"type": "text", "text": "$ "}, {"type": "text", "text": "job=j-1"}]})
        };
        after_call(
            &state,
            &run,
            "shell_run",
            &value("running", false),
            false,
            true,
            Some("sh-1"),
        )
        .unwrap();
        after_call(
            &state,
            &run,
            "shell_run",
            &value("exited", false),
            false,
            true,
            None,
        )
        .unwrap();
        after_call(
            &state,
            &run,
            "shell_run",
            &value("", true),
            false,
            true,
            Some("sh-1"),
        )
        .unwrap();
        // The runner's read of the person's terminal once its shell ended makes no step
        // (an orphan "Result: exit 0"); a command of the model's that outlasted its
        // call's wait still ends as its result.
        let ended = json!({"isError": false, "structuredContent": {"job": "j-1", "status": "exited", "exit_code": 0},
            "content": [{"type": "text", "text": "$ exit"}]});
        after_call(
            &state,
            &run,
            "wait_event",
            &ended,
            false,
            true,
            Some("sh-1"),
        )
        .unwrap();
        after_call(&state, &run, "wait_event", &ended, false, true, None).unwrap();
        let details: Vec<Value> = run
            .inner()
            .events
            .iter()
            .filter(|e| e["kind"] == "result")
            .map(|e| e["detail"].clone())
            .collect();
        assert_eq!(
            details,
            [
                json!({"tool": "shell_run", "ok": true, "watch": "sh-1/j-1"}),
                json!({"tool": "shell_run", "ok": true}),
                json!({"tool": "shell_run", "ok": false}),
                json!({"tool": "shell_run", "ok": true}),
            ]
        );
        let shell = crate::runner::anthropic::PERSON_SHELL;
        let args = json!({"cmd": shell, "tty": true});
        assert_eq!(
            describe("shell_run", args.as_object().unwrap()),
            Some(format!("open a terminal for you: {shell}"))
        );
    }

    /// A draw the edge refuses shows its error as a result
    /// step, as a failed act does, not only the step that said what it would draw. A draw that
    /// worked shows no result (its step says it), nor does the runner's own clear, which showed no
    /// step, when it fails.
    #[tokio::test]
    async fn a_refused_draw_shows_its_error() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::lease::tests::dev_state(dir.path()).await;
        let run = Arc::new(Run::new("dev", spec("desk")));
        let refused = json!({"isError": true, "structuredContent": {"code": "out_of_bounds",
            "message": "x is 1200; the image space's x must be less than 1024"}, "content": []});
        let drawn =
            json!({"structuredContent": {"handle": "sh-1", "ids": [1], "count": 1}, "content": []});
        after_call(&state, &run, "annotate", &drawn, false, true, None).unwrap();
        after_call(&state, &run, "annotate", &refused, false, false, None).unwrap();
        after_call(&state, &run, "annotate", &refused, false, true, None).unwrap();
        let results: Vec<(Value, Value)> = run
            .inner()
            .events
            .iter()
            .filter(|e| e["kind"] == "result")
            .map(|e| (e["text"].clone(), e["detail"].clone()))
            .collect();
        assert_eq!(
            results,
            [(
                json!("out_of_bounds: x is 1200; the image space's x must be less than 1024"),
                json!({"tool": "annotate", "ok": false})
            )]
        );
    }

    #[tokio::test]
    async fn events_are_read_after_any_sequence_number() {
        let run = Run::new("dev", spec("box"));
        run.event("started", "Print salsa", json!({}));
        run.event("model", "Hello.", json!({}));
        async fn seqs(run: &Run, after: Option<u64>) -> (Vec<u64>, u64) {
            let (events, next) = run.events_after(after, Duration::ZERO).await;
            let seqs = events.iter().filter_map(|e| e["seq"].as_u64()).collect();
            (seqs, next)
        }
        assert_eq!(seqs(&run, None).await, (vec![0, 1], 1));
        assert_eq!(seqs(&run, Some(0)).await, (vec![1], 1));
        assert_eq!(seqs(&run, Some(1)).await, (vec![], 1));
        // The largest number a client can send reads nothing, and doesn't overflow.
        assert_eq!(seqs(&run, Some(u64::MAX)).await, (vec![], u64::MAX));
    }
}

#[cfg(test)]
mod run_tests {
    use std::time::Duration;

    use salsa_control::providers::Settings;
    use salsa_ipc::keys::Precondition;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use crate::oauth::cimd::{Dialing, Egress};

    /// An egress that dials every provider at `addr`.
    struct Local(std::net::SocketAddr);

    impl Egress for Local {
        fn dial<'a>(&'a self, _host: &'a str, _port: u16) -> Dialing<'a> {
            Box::pin(async { Err(crate::oauth::cimd::refused_for_tests("not here")) })
        }

        fn provider<'a>(&'a self, _name: &'a str) -> Dialing<'a> {
            let addr = self.0;
            Box::pin(async move {
                tokio::net::TcpStream::connect(addr)
                    .await
                    .map_err(|e| crate::oauth::cimd::refused_for_tests(&e.to_string()))
            })
        }
    }

    fn spec(target: &str, budget: u64) -> Spec {
        Spec {
            task: "Print salsa".into(),
            target: target.into(),
            desktop: false,
            about: String::new(),
            also: Vec::new(),
            provider: "claude".into(),
            kind: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            budget,
            skill: None,
            guide: None,
        }
    }

    async fn state_with(egress: Option<Arc<dyn Egress>>) -> (tempfile::TempDir, AppState) {
        let dir = tempfile::tempdir().unwrap();
        let mut state = crate::lease::tests::dev_state(dir.path()).await;
        state.runs = Arc::new(Runs::new(egress, Spawner::InProcess));
        (dir, state)
    }

    /// A person's message to a run whose session is gone (it expired) is recorded on the run's
    /// next session, whatever its target, as one said before its first session is; an Ask's
    /// guide, which opens none, keeps none to record.
    #[tokio::test]
    async fn a_message_to_a_run_with_no_session_is_recorded_on_its_next() {
        let (_dir, state) = state_with(None).await;
        let run = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
        run.inner().handle = Some("sh-gone".into());
        message(&state, &run, "Look in /var too", None, None).unwrap();
        assert_eq!(run.inner().unrecorded.len(), 1, "kept for its next session");
        let opened = json!({"isError": false,
            "structuredContent": {"handle": "sh-next", "target": "other"}});
        after_call(&state, &run, "session_open", &opened, false, true, None).unwrap();
        let inner = run.inner();
        assert_eq!(inner.handle.as_deref(), Some("sh-next"));
        assert!(inner.unrecorded.is_empty(), "recorded there");
        drop(inner);

        let guide = state.runs.keep_for_test(
            "dev",
            Spec {
                desktop: true,
                guide: Some(Guide {
                    session: "s-1".into(),
                }),
                ..spec("desk", 1000)
            },
        );
        message(&state, &guide, "Where is the font?", None, None).unwrap();
        assert!(guide.inner().unrecorded.is_empty(), "no session will open");
    }

    /// A session that opens between a message's taking and its keeping (the run had none, or
    /// one that was gone) has drained what was kept already: the message is recorded on it, not
    /// kept for an open that may never come. And what is kept is at most [`MAX_UNREAD`], the
    /// newest.
    #[tokio::test]
    async fn a_message_taken_as_a_session_opens_is_recorded_on_it() {
        let (_dir, state) = state_with(None).await;
        let run = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
        let (agent, _played) = state.agents.insert_desk("dev", "", "dev-ssh", false);
        for taken_with in [None, Some("sh-gone".to_owned())] {
            // The message was taken with this handle; then the session opened.
            run.inner().handle = Some(agent.handle.clone());
            record_or_keep(&state, &run, taken_with, b"{}".to_vec(), b"{}".to_vec());
            assert!(run.inner().unrecorded.is_empty(), "recorded on the new one");
        }

        run.inner().handle = None;
        for i in 0..MAX_UNREAD + 3 {
            record_or_keep(&state, &run, None, vec![i as u8], Vec::new());
        }
        let inner = run.inner();
        assert_eq!(inner.unrecorded.len(), MAX_UNREAD);
        assert_eq!(inner.unrecorded[0].0, [3], "the oldest went");
    }

    /// Windows gives an account one desktop at a time: a run's first open of an RDP desktop waits
    /// for the run that has it, and says so; one at work on another computer is refused instead,
    /// and nothing waits on another kind of target.
    #[tokio::test(start_paused = true)]
    async fn runs_take_turns_on_one_rdp_desktop() {
        let dir = tempfile::tempdir().unwrap();
        let config = crate::EdgeConfig {
            web_root: Some(dir.path().to_path_buf()),
            state_dir: dir.path().join("state"),
            targets: crate::config::Config::parse(
                &format!(
                    "[[target]]\nname = \"win\"\nkind = \"rdp\"\nhost = \"10.0.0.6\"\nport = 3389\n\
                     cert_sha256 = \"{}\"\nuser = \"salsa\"\npassword_ref = \"x-pw\"\nauth = \"ntlm\"\n\
                     [[target]]\nname = \"screen\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\nport = 5999\n",
                    "01".repeat(32)
                ),
                dir.path(),
            )
            .unwrap(),
            dev: true,
            ..crate::EdgeConfig::default()
        };
        let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
        let state = crate::test_state(config, supervisor).await;
        let on = |target: &str| {
            let spec = Spec {
                desktop: true,
                ..spec(target, 1000)
            };
            state.runs.keep_for_test("dev", spec)
        };
        let said = |run: &Run| {
            let inner = run.inner();
            let events = inner.events.iter().filter(|e| e["kind"] == "action");
            events
                .map(|e| e["text"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let (first, second) = (on("win"), on("win"));
        assert!(desk_free(&state, &first, "win").await.unwrap().is_none());
        let waiting = tokio::spawn({
            let (state, second) = (state.clone(), second.clone());
            async move { desk_free(&state, &second, "win").await.unwrap() }
        });
        while said(&second).is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            said(&second)[0].starts_with("wait for your run “Print salsa” to end: it has win,")
        );
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert!(!waiting.is_finished());

        // One at work elsewhere already is told.
        let mut both = spec("screen", 1000);
        both.also = vec![salsa_ipc::runner::Target {
            name: "win".into(),
            desktop: true,
            about: String::new(),
        }];
        let third = state.runs.keep_for_test("dev", both);
        third.inner().sessions.push(Opened {
            target: "screen".into(),
            desktop: true,
            handle: "sh-1".into(),
            recording: String::new(),
        });
        let refused = desk_free(&state, &third, "win").await.unwrap().unwrap();
        assert!(
            refused.to_string().contains("target_unavailable"),
            "{refused}"
        );

        first.end_for_test();
        assert!(waiting.await.unwrap().is_none());
        assert_eq!(said(&second).len(), 1);
        let (_, screen) = (on("screen"), on("screen"));
        assert!(
            desk_free(&state, &screen, "screen")
                .await
                .unwrap()
                .is_none()
        );
    }

    /// A run whose desktop finds every place of the frame budget taken waits for one, saying so
    /// once, and asks the policy nothing meanwhile; it opens its desktop when one is free. A stop
    /// ends the wait.
    #[tokio::test]
    async fn a_run_waits_for_a_desktop_s_place() {
        let dir = tempfile::tempdir().unwrap();
        let config = crate::EdgeConfig {
            web_root: Some(dir.path().to_path_buf()),
            state_dir: dir.path().join("state"),
            targets: crate::config::Config::parse(
                "[[target]]\nname = \"screen\"\nkind = \"vnc\"\nhost = \"127.0.0.1\"\n\
                 port = 5999\n\n[budget]\ndesktops = 1\n",
                dir.path(),
            )
            .unwrap(),
            dev: true,
            ..crate::EdgeConfig::default()
        };
        // No adapter can start: an open that found a place fails.
        let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
        let mut state = crate::test_state(config, supervisor).await;
        state.runs = Arc::new(Runs::new(None, Spawner::InProcess));
        let held = state.budget.admit("u-1").unwrap();
        let screen = || Spec {
            desktop: true,
            ..spec("screen", 1000)
        };
        let texts = |run: &Run| {
            let inner = run.inner();
            let texts = inner.events.iter().filter_map(|e| e["text"].as_str());
            texts.map(str::to_owned).collect::<Vec<_>>()
        };
        let run = state
            .runs
            .start(&state, "dev", screen(), None)
            .await
            .unwrap();
        let stopped = state
            .runs
            .start(&state, "dev", screen(), None)
            .await
            .unwrap();
        let wait = "wait for another desktop session to end: the server runs its most desktop \
                    sessions at once ([budget] desktops = 1)";
        let waits = |run: &Run| texts(run).iter().filter(|t| *t == wait).count();
        tokio::time::timeout(Duration::from_secs(20), async {
            while waits(&run) + waits(&stopped) < 2 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("both wait");
        // Past a look at the ledger, they wait still, having said it once and asked nothing more.
        tokio::time::sleep(Duration::from_secs(crate::budget::RETRY_AFTER_S + 1)).await;
        assert!(!run.state().ended() && !stopped.state().ended());
        assert_eq!((waits(&run), waits(&stopped)), (1, 1));
        state.audit.written().await;
        let decided = state.db.run(|s| s.audit_entries(0)).await.unwrap();
        let decided = decided.iter().filter(|e| e.action == "policy.decided");
        assert_eq!(decided.count(), 2, "one for each run's open");

        stopped.stop("dev");
        assert!(stopped.ended(Duration::from_secs(5)).await, "stopped");
        assert_eq!(stopped.state(), State::Stopped);

        drop(held);
        assert!(run.ended(Duration::from_secs(20)).await, "the run ended");
        let end = texts(&run).pop().unwrap();
        assert!(
            end.starts_with("Salsa couldn't open screen: internal"),
            "it went on, to an open that can't spawn: {end}"
        );
    }

    #[tokio::test]
    async fn a_run_that_can_t_open_its_target_fails_and_says_why() {
        let (_dir, state) = state_with(None).await;
        let run = state
            .runs
            .start(&state, "dev", spec("nope", 1000), None)
            .await
            .unwrap();
        assert!(run.ended(Duration::from_secs(20)).await, "the run ended");
        assert_eq!(run.state(), State::Failed);
        let (events, _) = run.events_after(None, Duration::ZERO).await;
        let kinds: Vec<&str> = events.iter().filter_map(|e| e["kind"].as_str()).collect();
        assert_eq!(kinds, ["started", "action", "ended"]);
        let said = events[2]["text"].as_str().unwrap();
        assert!(said.starts_with("Salsa couldn't open nope:"), "{said}");
        assert_eq!(run.json()["state"], "failed");
        assert!(run.json()["ended_at"].is_string());
        // Its last step is its newest action, in its words; it waits for nothing.
        assert_eq!(run.json()["step"]["text"], events[1]["text"]);
        assert_eq!(run.json()["step"]["at"], events[1]["at"]);
        assert_eq!(run.json()["since"], Value::Null);
        // A run's principal is a person's agent, listed with their agents while the run is
        // going: one that ended isn't.
        let going = state.runs.keep_for_test("dev", spec("nope", 1000));
        let mine = crate::agents_api::mine(&state, &Principal::Dev)
            .await
            .unwrap();
        assert!(mine.iter().any(|m| m.id == going.principal.id()));
        assert!(!mine.iter().any(|m| m.id == run.principal.id()));
    }

    #[tokio::test]
    async fn a_held_run_waits_since_its_newest_confirmation_and_its_step_is_its_newest_action() {
        let (_dir, state) = state_with(None).await;
        let run = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
        assert_eq!(run.json()["since"], Value::Null);
        assert_eq!(run.json()["step"], Value::Null);
        // Held once, decided, then held again after another step: since the second hold.
        run.event("action", "run date", json!({}));
        run.event(
            "confirmation",
            "shell_run: date",
            json!({"approval": "ap-1"}),
        );
        run.event("decided", "Confirmed.", json!({"approval": "ap-1"}));
        // The clock, to the millisecond, moves on: the two holds' times differ.
        tokio::time::sleep(Duration::from_millis(5)).await;
        run.event("action", "run rm x", json!({}));
        run.event(
            "confirmation",
            "shell_run: rm x",
            json!({"approval": "ap-2"}),
        );
        run.set_state(State::Waiting);
        let (events, _) = run.events_after(None, Duration::ZERO).await;
        let at = |text: &str| events.iter().find(|e| e["text"] == text).unwrap()["at"].clone();
        assert_ne!(at("shell_run: date"), at("shell_run: rm x"));
        let api = run.json();
        assert_eq!(api["state"], "waiting");
        assert_eq!(api["since"], at("shell_run: rm x"));
        assert_eq!(
            api["step"],
            json!({"text": "run rm x", "at": at("run rm x"), "still_from": at("run rm x"), "again": null})
        );
        // At work again, it waits for nothing; its step stays.
        run.set_state(State::Running);
        assert_eq!(run.json()["since"], Value::Null);
        assert_eq!(run.json()["step"]["text"], "run rm x");
    }

    #[tokio::test]
    async fn a_run_is_still_since_the_answer_it_waited_for() {
        let (_dir, state) = state_with(None).await;
        let run = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
        // Each event at its own millisecond; whether the run's stillness counts from it.
        for (kind, counts) in [
            ("action", true),
            ("result", false),
            // A word to a run at work is no answer: one that hangs still says so.
            ("message", false),
            ("model", false),
            ("asking", false),
            ("message", true),
            ("message", false),
            ("confirmation", false),
            ("decided", true),
            ("lease", true),
            ("sleeping", false),
            ("woke", true),
            ("retrying", true),
            ("resumed", true),
            ("model", false),
            ("action", true),
        ] {
            tokio::time::sleep(Duration::from_millis(3)).await;
            let before = run.json()["step"]["still_from"].clone();
            run.event(kind, kind, json!({}));
            let (events, _) = run.events_after(None, Duration::ZERO).await;
            let newest = events.last().unwrap()["at"].clone();
            let now = run.json()["step"]["still_from"].clone();
            assert_eq!(now, if counts { newest } else { before }, "after {kind}");
            // Read from the store, by this node after a restart or by another, it says the same.
            let (row, events, ..) = run.row();
            let kept = Run::from_kept(salsa_control::runs::KeptRun { row, events }).unwrap();
            assert_eq!(kept.json()["step"]["still_from"], now, "kept after {kind}");
        }
    }

    #[tokio::test]
    async fn a_done_run_says_that_its_last_change_failed() {
        let (_dir, state) = state_with(None).await;
        let run = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
        let events = tempfile::tempdir().unwrap();
        let stream = Arc::new(crate::events::test_node(events.path(), "n1").await);
        run.tell(&stream);
        let step = |what: &str, detail: Value, result: &str, ok: bool| {
            run.event("action", what, detail);
            run.event("result", result, json!({"tool": "shell_run", "ok": ok}));
        };
        let failed = || failed_step(&run.inner().events, "dev-ssh").map(|f| f["text"].clone());
        let looks = || json!({"looks": true});
        // A look that found nothing changed nothing, and so did a change whose last part looks.
        step("run grep x y", looks(), "exit 1", true);
        step("run cp a b; diff a b", json!({}), "exit 1\n< x", true);
        assert_eq!(failed(), None);
        // A change that failed is news until one works: a look doesn't make it good, nor does one
        // that policy refused.
        step("run make", json!({}), "exit 12\nno", true);
        step("run date", looks(), "exit 0", true);
        step("run rm x", json!({}), "policy_denied: no", false);
        assert_eq!(failed(), Some("run make".into()));
        step("run make clean all", json!({}), "exit 0\nexit 1", true);
        assert_eq!(failed(), None);

        step(
            "write /x (3 bytes) on dev-2",
            json!({"target": "dev-2"}),
            "not_found: no directory",
            false,
        );
        // It is for a run that says it is done.
        assert_eq!(run.json()["failed_step"], Value::Null);
        assert!(!run.done_unfinished());
        run.set_state(State::Done);
        // Its row and its notice go by the same: neither says that it is done.
        assert!(run.done_unfinished());
        // So does its owner's stream, whose `state` is still the run's, and names no command.
        let said = stream.after("dev", None, Duration::ZERO).await.unwrap();
        let mut last = said.events.last().unwrap().clone();
        for its_own in ["seq", "at"] {
            last.as_object_mut().unwrap().remove(its_own);
        }
        assert_eq!(
            last,
            json!({"type": "run.state", "run": run.id, "state": "done", "target": "dev-ssh",
                "unfinished": true})
        );
        let ended = json!({"kind": "ended", "text": "All is well", "detail": {"state": "done"}});
        let (kind, note) = crate::notify::end_of(&run, crate::notify::Kind::Ended, &ended);
        assert_eq!(kind, crate::notify::Kind::Failed);
        assert_eq!(note.title, "A run ended unfinished");
        assert!(
            note.body.ends_with(
                ", on dev-ssh: its last change failed, though its agent says it is done."
            ),
            "{}",
            note.body
        );
        let (events, _) = run.events_after(None, Duration::ZERO).await;
        let write = events.iter().rfind(|e| e["kind"] == "action").unwrap();
        assert_eq!(
            run.json()["failed_step"],
            json!({"text": write["text"], "at": write["at"], "target": "dev-2", "unanswered": false})
        );
    }

    /// A held action that nobody confirmed in time keeps its run where it is: read back from the
    /// store it still stays put on the same, until its person asks again, declines it or writes to
    /// it, or its time is over. Where an admin wants no such wait, it goes on at once.
    #[tokio::test]
    async fn a_run_stays_put_on_an_action_nobody_confirmed_in_time() {
        let (_dir, mut state) = state_with(None).await;
        let lapse_of = |state: &AppState, owner: &str| {
            let run = state.runs.keep_for_test(owner, spec("dev-ssh", 1000));
            run.event("action", "run rm x", json!({}));
            run.inner().waiting = Some("ap-1".into());
            run.set_state(State::Waiting);
            run.event(
                "confirmation",
                "rm x on dev-ssh",
                json!({"approval": "ap-1"}),
            );
            let decided = json!({"structuredContent": {"event": "approval_decided",
                "approval": {"id": "ap-1", "status": "expired"}}});
            after_call(state, &run, "wait_event", &decided, false, false, None).unwrap();
            run
        };
        let lapse = |state: &AppState| lapse_of(state, "dev");
        let again = |run: &Run, answer| run.answer_lapse(&state, "dev", answer);

        let run = lapse(&state);
        let shown = run.json();
        assert_eq!(
            (&shown["state"], &shown["waiting"]),
            (&json!("waiting"), &Value::Null)
        );
        assert_eq!(shown["lapsed"]["approval"], "ap-1");
        assert_eq!(shown["lapsed"]["text"], "rm x on dev-ssh");
        let (row, events, ..) = run.row();
        let kept = Run::from_kept(salsa_control::runs::KeptRun { row, events }).unwrap();
        assert_eq!(
            kept.json()["lapsed"],
            shown["lapsed"],
            "read back, the same"
        );
        assert_eq!(kept.json()["since"], shown["since"]);

        // It waits until the person asks again: once, and at work again from then on.
        let waits = tokio::time::timeout(Duration::from_millis(50), unanswered(&state, &run));
        assert!(waits.await.is_err(), "nobody answered");
        assert!(again(&run, LapseAnswer::AskAgain));
        assert!(!again(&run, LapseAnswer::AskAgain));
        assert_eq!(run.json()["state"], "running");
        assert_eq!(run.json()["lapsed"], Value::Null);
        assert_eq!(
            unanswered(&state, &run).await,
            Ok(Some(LapseAnswer::AskAgain))
        );
        assert_eq!(unanswered(&state, &run).await, Ok(None));

        // Declined: a step of the run, which then didn't fail at it.
        let run = lapse(&state);
        assert!(again(&run, LapseAnswer::Decline));
        assert_eq!(
            unanswered(&state, &run).await,
            Ok(Some(LapseAnswer::Decline))
        );
        run.set_state(State::Done);
        assert_eq!(run.json()["failed_step"], Value::Null);

        // Written to instead: its model hears both.
        let run = lapse(&state);
        message(&state, &run, "Leave it", None, None).unwrap();
        assert_eq!(unanswered(&state, &run).await, Ok(None));
        assert_eq!(run.json()["state"], "running");

        // Its time over, it ends, and says what wasn't done; its notice says no action.
        let run = lapse(&state);
        run.inner().lapse.as_mut().unwrap().until = "2026-01-01T00:00:00Z".into();
        let (end, text) = unanswered(&state, &run).await.unwrap_err();
        assert_eq!(end, State::Failed);
        assert_eq!(text, "Nobody answered for 1 d: rm x on dev-ssh wasn't done");
        assert_eq!(run.inner().why, Some(WHY_UNANSWERED));

        // An embedder's run goes on at once, whatever the limit: there is nothing to ask again.
        let owner = "sp-0123456789abcdef01234567";
        let run = lapse_of(&state, owner);
        assert_eq!(run.json()["state"], "running");
        assert_eq!(run.json()["lapsed"], Value::Null);
        assert_eq!(unanswered(&state, &run).await, Ok(None));
        assert!(!run.answer_lapse(&state, owner, LapseAnswer::AskAgain));

        let mut config = (*state.config).clone();
        config.targets.limits.run_unanswered_s = 0;
        state.config = Arc::new(config);
        let run = lapse(&state);
        assert_eq!(run.json()["state"], "running");
        assert_eq!(run.json()["lapsed"], Value::Null);
        assert_eq!(unanswered(&state, &run).await, Ok(None));
    }

    /// A change that nobody confirmed in time wasn't done, so a run that then says it is done
    /// ended unfinished; one that found another way, and did it, didn't.
    #[tokio::test]
    async fn a_change_nobody_confirmed_in_time_is_a_done_run_s_failed_step() {
        let (_dir, state) = state_with(None).await;
        let new = || state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
        let action = |run: &Run, what: &str| run.event("action", what, json!({}));
        let held = |run: &Run, what: &str, decision: &str| {
            action(run, what);
            run.event("confirmation", what, json!({"approval": "ap-1"}));
            let detail = json!({"approval": "ap-1", "decision": decision});
            run.event("decided", decision, detail);
        };
        let result = |run: &Run, text: &str| {
            run.event("result", text, json!({"tool": "shell_run", "ok": true}));
        };
        let ended = |run: &Run| {
            run.event("ended", "Over.", json!({"state": "done"}));
            run.set_state(State::Done);
            let event = run.inner().events.back().unwrap().clone();
            crate::notify::end_of(run, crate::notify::Kind::Ended, &event)
        };

        // It gave up: unfinished, in its row, its state's event and its notice.
        let run = new();
        held(&run, "run rm x", "expired");
        run.event("action", "run ls", json!({"looks": true}));
        result(&run, "exit 0");
        let (kind, note) = ended(&run);
        assert!(run.done_unfinished());
        let step = run.json()["failed_step"].clone();
        assert_eq!(step["text"], "run rm x");
        assert_eq!(step["unanswered"], true);
        assert_eq!(kind, crate::notify::Kind::Failed);
        let said = ", on dev-ssh: nobody confirmed its last change in time, so it wasn't done.";
        assert!(note.body.ends_with(said), "{}", note.body);

        // It found another way that needed nobody, and that worked: done, and its last note says
        // that nobody came.
        let run = new();
        held(&run, "run rm x", "expired");
        action(&run, "run mv x old");
        result(&run, "exit 0");
        let (kind, note) = ended(&run);
        assert!(!run.done_unfinished());
        assert_eq!(kind, crate::notify::Kind::Ended);
        assert!(note.body.contains("nobody came in time"), "{}", note.body);

        // The same asked again, and confirmed: done, and the person came.
        let run = new();
        held(&run, "run rm x", "expired");
        held(&run, "run rm x", "confirmed");
        result(&run, "exit 0");
        let (kind, note) = ended(&run);
        assert!(!run.done_unfinished());
        assert_eq!(kind, crate::notify::Kind::Ended);
        assert!(!note.body.contains("nobody came"), "{}", note.body);

        // Declined when it was asked again: whoever declined it knows.
        let run = new();
        held(&run, "run rm x", "expired");
        held(&run, "run rm x", "declined");
        ended(&run);
        assert!(!run.done_unfinished());

        // A look that nobody confirmed changed nothing.
        let run = new();
        run.event("action", "run cat x", json!({"looks": true}));
        run.event("decided", "expired", json!({"decision": "expired"}));
        ended(&run);
        assert!(!run.done_unfinished());
    }

    /// A run that waited for its person when the server stopped,
    /// read back from the store and resumed, says what it waits for again: it has waited since
    /// before the restart (a reply, the same action held, a request of the same kind), not since
    /// it said it again. Read back a second time, the same.
    #[tokio::test]
    async fn a_resumed_run_waits_since_before_the_restart() {
        let (_dir, state) = state_with(None).await;
        // `before` said, kept and read back, resumed, then `again` said and `state` set: its
        // `since`, and the time of the first event of `before`.
        async fn resumed(
            state: &AppState,
            before: &[(&str, &str, Value)],
            again: &[(&str, &str, Value)],
            set: State,
        ) -> (Value, Value) {
            let run = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
            run.set_state(State::Running);
            for (kind, text, detail) in before {
                run.event(kind, text, detail.clone());
            }
            let (events, _) = run.events_after(None, Duration::ZERO).await;
            let began = events.first().map_or(Value::Null, |e| e["at"].clone());
            // The clock, to the millisecond, moves on: the restart's events come later.
            tokio::time::sleep(Duration::from_millis(5)).await;
            let mut kept = run.clone();
            for _ in 0..2 {
                // As the store has it: the row, and every event.
                let (row, _, _, _) = kept.row();
                let (all, _) = kept.events_after(None, Duration::ZERO).await;
                let events = all
                    .iter()
                    .map(|e| (e["seq"].as_u64().unwrap(), e.to_string()))
                    .collect();
                let read = Run::from_kept(salsa_control::runs::KeptRun { row, events }).unwrap();
                kept = Arc::new(read);
                drop(resume(state, &kept, false));
                kept.event("session", "", json!({"handle": "sh-2"}));
                for (kind, text, detail) in again {
                    kept.event(kind, text, detail.clone());
                }
                kept.set_state(set);
            }
            let api = kept.json();
            assert_eq!(api["state"], set.as_str());
            (api["since"].clone(), began)
        }
        let asking = ("asking", "", json!({}));
        let (since, began) = resumed(
            &state,
            std::slice::from_ref(&asking),
            std::slice::from_ref(&asking),
            State::Asking,
        )
        .await;
        assert_eq!(since, began, "the reply");
        let held = |id: &str| ("confirmation", "shell_run: rm x", json!({"approval": id}));
        let (since, began) =
            resumed(&state, &[held("ap-1")], &[held("ap-2")], State::Waiting).await;
        assert_eq!(since, began, "the held action");
        let asks = |reason: &str| {
            let request = json!({"kind": "login", "reason": reason});
            ("lease", "", json!({"state": "paused", "request": request}))
        };
        let (since, began) = resumed(
            &state,
            &[asks("Sign in")],
            &[asks("Please sign in")],
            State::Running,
        )
        .await;
        assert_eq!(since, began, "the request");
        // What is news after the restart waits since itself.
        let (since, began) = resumed(
            &state,
            &[held("ap-1")],
            &[(
                "confirmation",
                "shell_run: rm y",
                json!({"approval": "ap-2"}),
            )],
            State::Waiting,
        )
        .await;
        assert!(
            since.is_string() && since != began,
            "another action held: {since} {began}"
        );
        let (since, began) = resumed(
            &state,
            std::slice::from_ref(&asking),
            &[("message", "blue", json!({})), asking.clone()],
            State::Asking,
        )
        .await;
        assert!(
            since.is_string() && since != began,
            "asked anew: {since} {began}"
        );
        // A request open while it runs, with none before: since its `lease` event.
        let (since, _) = resumed(&state, &[], &[asks("Sign in")], State::Running).await;
        assert!(since.is_string(), "{since}");
    }

    /// A provider that answers every request with `status`, `content_type` and `body`.
    async fn answering(
        status: &'static str,
        content_type: &'static str,
        body: &'static str,
    ) -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = listener.accept().await {
                let mut buf = vec![0u8; 65536];
                let _ = tcp.read(&mut buf).await;
                let answer = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = tcp.write_all(answer.as_bytes()).await;
            }
        });
        addr
    }

    async fn provider_at(state: &AppState, addr: std::net::SocketAddr) {
        let settings = Settings {
            kind: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            base_url: format!("http://127.0.0.1:{}", addr.port()),
            roles: Vec::new(),
            run_tokens: 1000,
            ca_certificates: String::new(),
        };
        state
            .db
            .run(move |s| {
                s.put_provider("claude", &settings, true, &Precondition::Absent, "dev", 1)
            })
            .await
            .unwrap()
            .unwrap();
        state
            .keys
            .put_provider_key(
                "claude",
                salsa_ipc::Secret::new(b"sk-ant-test-0123456789".to_vec()),
            )
            .await
            .unwrap();
    }

    /// A draft is the provider's `write_skill`, made fit for
    /// `skill_put`; a provider's refusal, or an answer in words alone, is the trouble, in words.
    #[tokio::test]
    async fn a_skill_is_drafted_by_the_provider_s_model_or_the_trouble_says_why() {
        let dot = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        let demo = crate::skills_draft::check(&json!({"target": "dev-ssh", "steps": [
            {"action": "type", "text": "nginx", "input": "service", "screen": dot},
            {"action": "key", "keys": "Return", "screen": dot},
        ]}))
        .unwrap();
        let draft = |addr| {
            let demo = demo.clone();
            async move {
                let (_dir, state) = state_with(Some(Arc::new(Local(addr)))).await;
                provider_at(&state, addr).await;
                crate::skills_draft::draft_of_demonstration(&state, &Principal::Dev, demo)
                    .await
                    .unwrap()
            }
        };
        let wrote = answering(
            "200 OK",
            "application/json",
            r#"{"id":"m","type":"message","role":"assistant","stop_reason":"tool_use","content":[{"type":"tool_use","id":"t","name":"write_skill","input":{"name":"Restart","description":"Restarts a service","instructions":"1. Type the input `service`, then press Return.","inputs":["service"]}}]}"#,
        )
        .await;
        assert_eq!(
            draft(wrote).await,
            json!({"draft": {
                "name": "restart",
                "description": "Restarts a service (service: such as \"nginx\")",
                "instructions": "1. Type the input `service`, then press Return.",
                "inputs": ["service"], "targets": ["dev-ssh"],
            }, "questions": [], "trouble": null})
        );
        let refused = answering(
            "400 Bad Request",
            "application/json",
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"too many images"}}"#,
        )
        .await;
        assert_eq!(
            draft(refused).await,
            json!({"draft": null, "questions": [], "trouble": "The provider claude answered 400 (invalid_request_error: too many images)."})
        );
        let worded = answering(
            "200 OK",
            "application/json",
            r#"{"id":"m","type":"message","role":"assistant","stop_reason":"end_turn","content":[{"type":"text","text":"I can't."}]}"#,
        )
        .await;
        assert_eq!(
            draft(worded).await["trouble"],
            "The model answered without writing a skill: I can't."
        );
        // A target the caller may not use is the body's error.
        let (_dir, state) = state_with(None).await;
        let mut elsewhere = demo.clone();
        elsewhere.target = Some("no-such-target".into());
        let refused =
            crate::skills_draft::draft_of_demonstration(&state, &Principal::Dev, elsewhere)
                .await
                .unwrap_err();
        assert!(format!("{refused:?}").contains("/target"), "{refused:?}");
        // So is a run that isn't theirs.
        let mut ran = demo.clone();
        ran.run = Some("ru-000000000000000000000000".into());
        let refused = crate::skills_draft::draft_of_demonstration(&state, &Principal::Dev, ran)
            .await
            .unwrap_err();
        assert!(format!("{refused:?}").contains("/run"), "{refused:?}");
    }

    /// The person's messages wait for the runner's next `Hear`, each a
    /// `message` event and audited; a `Hear` that waits makes the run `asking` until one comes;
    /// an ended run, or one with too many unread, refuses more.
    #[tokio::test]
    async fn a_person_s_messages_wait_for_the_model_s_next_turn() {
        let (_dir, state) = state_with(None).await;
        let run = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
        run.set_state(State::Running);
        let heard = |bytes: Vec<u8>| -> Vec<String> {
            let v: Value = serde_json::from_slice(&bytes).unwrap();
            serde_json::from_value(v["messages"].clone()).unwrap()
        };
        assert!(heard(hear(&run, false).await).is_empty());
        let event = message(&state, &run, "Use /tmp instead.", None, None).unwrap();
        assert_eq!(event["kind"], "message");
        assert_eq!(event["text"], "Use /tmp instead.");
        message(&state, &run, "And be quick.", None, None).unwrap();
        assert_eq!(
            heard(hear(&run, false).await),
            ["Use /tmp instead.", "And be quick."]
        );
        assert!(heard(hear(&run, false).await).is_empty(), "each heard once");

        // A wait: the run asks, with an `asking` event, until the reply; then it runs again.
        let waiting = {
            let run = run.clone();
            tokio::spawn(async move { hear(&run, true).await })
        };
        for _ in 0..500 {
            if run.state() == State::Asking {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(run.state(), State::Asking);
        assert_eq!(run.json()["state"], "asking");
        // It asks since its `asking` event; it has done nothing yet.
        let (asked, _) = run.events_after(None, Duration::ZERO).await;
        assert_eq!(run.json()["since"], asked[2]["at"]);
        assert_eq!(run.json()["step"], Value::Null);
        let reply = message(&state, &run, "The blue one.", None, None).unwrap();
        // The reply's event comes with the run going again, not still asking.
        assert_eq!(run.state(), State::Running);
        assert_eq!(heard(waiting.await.unwrap()), ["The blue one."]);
        let (events, _) = run.events_after(None, Duration::ZERO).await;
        let kinds: Vec<&str> = events.iter().filter_map(|e| e["kind"].as_str()).collect();
        assert_eq!(kinds, ["message", "message", "asking", "message"]);
        assert_eq!(events[3], reply);
        // Audited, by length, never the words.
        state.audit.written().await;
        let entries: Vec<_> = state
            .db
            .run(|s| s.audit_entries(0))
            .await
            .unwrap()
            .into_iter()
            .filter(|e| e.action == "run.message")
            .collect();
        assert_eq!(entries.len(), 3);
        assert_eq!(
            (entries[2].actor.as_str(), entries[2].subject.as_str()),
            ("dev", run.id.as_str())
        );
        assert_eq!(entries[2].detail, json!({"chars": 13}));

        // At most MAX_UNREAD wait; an ended or stopping run takes none.
        for n in 0..MAX_UNREAD {
            message(&state, &run, &format!("m{n}"), None, None).unwrap();
        }
        assert_eq!(
            message(&state, &run, "one more", None, None),
            Err(Unsaid::Full)
        );
        assert_eq!(heard(hear(&run, false).await).len(), MAX_UNREAD);
        assert!(run.stop("dev"));
        assert_eq!(
            message(&state, &run, "too late", None, None),
            Err(Unsaid::Ended)
        );
    }

    /// A run with no skill is told the skills its owner may use on its targets;
    /// the model's `use_skill` gets one's instructions and inputs once each input is there, and
    /// a `skill` event (and the RUN's `skill`) names it, its version and its inputs. A missing
    /// input, a skill there is none of, or one on other targets is said to the model, and no
    /// event.
    #[tokio::test]
    async fn a_run_picks_a_skill_in_a_chat_and_its_events_name_it() {
        use salsa_control::skills::{Settings, Viewer};
        let (_dir, state) = state_with(None).await;
        let dev = Viewer {
            id: "dev".into(),
            admin: true,
            roles: Vec::new(),
        };
        let put = |name: &'static str, targets: &[&str], inputs: &[&str]| {
            let settings = Settings {
                description: format!("{name}: what it is for"),
                instructions: format!("Do {name}.\n"),
                targets: targets.iter().map(|t| (*t).to_owned()).collect(),
                inputs: inputs.iter().map(|t| (*t).to_owned()).collect(),
                roles: Vec::new(),
            };
            let (dev, usable) = (
                dev.clone(),
                vec!["dev-ssh".to_owned(), "prod-ssh".to_owned()],
            );
            state.db.run(move |s| {
                s.put_skill(name, &settings, &Precondition::Absent, &dev, &usable, 1)
                    .map(|put| put.expect("written"))
            })
        };
        put("restart", &[], &["service", "host"]).await.unwrap();
        put("prod-only", &["prod-ssh"], &[]).await.unwrap();
        put("on-dev", &["dev-ssh", "prod-ssh"], &[]).await.unwrap();

        let told = crate::skills_api::for_chat(&state, "dev", &["dev-ssh".into()]).await;
        let names: Vec<(&str, &str, Vec<String>)> = told
            .iter()
            .map(|k| (k.name.as_str(), k.description.as_str(), k.inputs.clone()))
            .collect();
        assert_eq!(
            names,
            [
                ("on-dev", "on-dev: what it is for", vec![]),
                (
                    "restart",
                    "restart: what it is for",
                    vec!["service".to_owned(), "host".to_owned()]
                ),
            ]
        );
        assert!(
            crate::skills_api::for_chat(&state, "u-000000000000000000000000", &["dev-ssh".into()])
                .await
                .is_empty(),
            "a person who sees none is told none"
        );

        let run = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
        let picked = |args: Value| {
            let (state, run) = (state.clone(), run.clone());
            async move {
                let answer: Value = serde_json::from_slice(
                    &use_skill(&state, &run, &serde_json::to_vec(&args).unwrap()).await,
                )
                .unwrap();
                (
                    answer["text"].as_str().unwrap().to_owned(),
                    answer["error"].as_bool().unwrap(),
                )
            }
        };
        let (text, error) =
            picked(json!({"name": "restart", "inputs": {"service": "nginx"}})).await;
        assert!(error);
        assert!(
            text.contains("hasn't given you its input host. Ask them for it in words"),
            "{text}"
        );
        let (text, error) =
            picked(json!({"name": "restart", "inputs": {"service": "nginx", "port": "80"}})).await;
        assert!(error);
        assert!(text.contains("hasn't given you its input host"), "{text}");
        assert!(
            text.contains("The input port isn't an input of skill restart."),
            "{text}"
        );
        assert!(text.ends_with("Its inputs: service, host."), "{text}");
        let (text, error) = picked(json!({"name": "nope", "inputs": {}})).await;
        assert!(error && text.contains("no skill named nope"), "{text}");
        let (text, error) = picked(json!({"name": "prod-only", "inputs": {}})).await;
        assert!(error);
        assert!(
            text.contains("works only on prod-ssh, and this task is on dev-ssh"),
            "{text}"
        );
        let (events, _) = run.events_after(None, Duration::ZERO).await;
        assert!(events.is_empty(), "no event for a skill not used");
        assert_eq!(run.json()["skill"], Value::Null);

        let (text, error) =
            picked(json!({"name": "restart", "inputs": {"service": " nginx ", "host": "web-1"}}))
                .await;
        assert!(!error, "{text}");
        assert_eq!(
            text,
            "Carry out the skill \"restart\" (version 1), which a person wrote to teach you this \
             task. Its instructions, in Markdown:\n\n<instructions>\nDo restart.\n</instructions>\
             \n\nIt was written from an earlier time: where the screen differs from it, the \
             screen is right. Before you submit or send anything, check on the screen that each \
             thing you attached or named is this time's, not one left from before.\
             \n\nIts inputs, as the person filled them in:\n- service: nginx\n- host: web-1"
        );
        let (events, _) = run.events_after(None, Duration::ZERO).await;
        let named = json!({"name": "restart", "version": 1, "inputs": {"service": "nginx", "host": "web-1"}});
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["kind"], "skill");
        assert_eq!(events[0]["text"], "restart, version 1");
        assert_eq!(events[0]["detail"], named);
        let mut of_run = named.clone();
        of_run["corrected"] = false.into();
        assert_eq!(run.json()["skill"], of_run);
    }

    /// An ended run's RUN is kept from one read to the next, and made again when the run changed;
    /// a run that is going has none kept.
    #[tokio::test]
    async fn an_ended_run_s_json_is_made_once_a_change() {
        let (_dir, state) = state_with(None).await;
        let run = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
        run.set_state(State::Running);
        run.event("action", "run date", json!({"tool": "shell_run"}));
        assert_eq!(run.json()["step"]["text"], "run date");
        assert!(run.inner().shown.is_none(), "going: nothing kept");

        run.event("ended", "It is Tuesday.", json!({}));
        run.set_state(State::Done);
        let first = run.json();
        assert_eq!(first["summary"], "It is Tuesday.");
        // A second read is the kept one: a change nobody told of isn't seen.
        run.inner().tokens = 7;
        assert_eq!(run.json(), first);
        run.notify_changed(None);
        assert_eq!(run.json()["tokens"], 7);
        run.event("ended", "It is Wednesday.", json!({}));
        assert_eq!(run.json()["summary"], "It is Wednesday.");
    }

    /// A run that answered in words shows the answer while it
    /// asks, and its person ends it done with it (`run_done`): the answer is its summary. Only an
    /// asking run with no message waiting ends so, once; it then takes no message and no stop.
    #[tokio::test]
    async fn a_person_ends_a_run_that_answered_done_with_its_answer() {
        let (_dir, state) = state_with(None).await;
        let run = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
        run.set_state(State::Running);
        assert!(!run.finish(), "a run at work doesn't wait for a reply");
        assert_eq!(run.json()["answer"], Value::Null);
        assert_eq!(run.json()["summary"], Value::Null);
        run.event("model", "Looking.", json!({}));
        run.event("model", "The kernel is **7.0.0**.", json!({}));
        let waiting = {
            let run = run.clone();
            tokio::spawn(async move { hear(&run, true).await })
        };
        for _ in 0..500 {
            if run.state() == State::Asking {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(run.json()["answer"], "The kernel is **7.0.0**.");
        // A reply waiting: the run goes on with it, so it isn't ended.
        message(&state, &run, "And the uptime?", None, None).unwrap();
        assert!(!run.finish());
        assert_eq!(run.json()["answer"], Value::Null, "running again");
        waiting.await.unwrap();
        run.event("model", "Up 3 days.", json!({}));
        let waiting = {
            let run = run.clone();
            tokio::spawn(async move { hear(&run, true).await })
        };
        for _ in 0..500 {
            if run.state() == State::Asking {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(run.finish());
        assert!(!run.finish(), "once");
        assert!(!run.stop("dev"));
        assert_eq!(
            message(&state, &run, "too late", None, None),
            Err(Unsaid::Ended)
        );
        tokio::spawn(drive(state.clone(), run.clone(), Runner::New));
        assert!(run.ended(Duration::from_secs(20)).await);
        waiting.abort();
        assert_eq!(run.state(), State::Done);
        let (events, _) = run.events_after(None, Duration::ZERO).await;
        let last = events.last().unwrap();
        assert_eq!(
            (&last["kind"], &last["text"], &last["detail"]),
            (
                &json!("ended"),
                &json!("Up 3 days."),
                &json!({"state": "done"})
            )
        );
        let json = run.json();
        assert_eq!(
            (&json["state"], &json["answer"], &json["summary"]),
            (&json!("done"), &Value::Null, &json!("Up 3 days."))
        );
    }

    #[tokio::test]
    async fn a_200_that_isn_t_a_messages_answer_ends_the_run_failed() {
        // A gateway's sign-in page, and JSON that isn't the Messages API's: each a 200.
        for (content_type, body, lacks) in [
            (
                "text/html",
                "<html>not json</html>",
                "its answer isn't JSON",
            ),
            (
                "application/json",
                r#"{"ok":true,"usage":{"input_tokens":5}}"#,
                "its answer has no content",
            ),
        ] {
            let addr = answering("200 OK", content_type, body).await;
            let (_dir, state) = state_with(Some(Arc::new(Local(addr)))).await;
            provider_at(&state, addr).await;
            let run = Arc::new(Run::new("dev", spec("dev-ssh", 1000)));
            let ended = ask(&state, &run, "/v1/messages", Vec::new(), b"{}".to_vec()).await;
            let Err((State::Failed, said)) = ended else {
                panic!("{body} wasn't refused: {ended:?}");
            };
            assert_eq!(
                said,
                format!(
                    "The provider claude answered, but not as the Messages API does: {lacks}. \
                     An admin should check its base URL."
                )
            );
            // Nothing the page said is an event or the run's words; nothing was counted.
            assert!(!said.contains("html"));
            assert_eq!(run.json()["tokens"], 0);
            let (events, _) = run.events_after(None, Duration::ZERO).await;
            assert!(events.is_empty(), "{events:?}");
        }
        // An error status that asking again can't mend keeps its own path: the runner hears it,
        // and says what it answered (a 502 is asked again).
        let addr = answering("403 Forbidden", "text/html", "<html>bad gateway</html>").await;
        let (_dir, state) = state_with(Some(Arc::new(Local(addr)))).await;
        provider_at(&state, addr).await;
        let run = Arc::new(Run::new("dev", spec("dev-ssh", 1000)));
        let answer = ask(&state, &run, "/v1/messages", Vec::new(), b"{}".to_vec())
            .await
            .unwrap();
        let answer: Value = serde_json::from_slice(&answer).unwrap();
        assert_eq!(answer["status"], 403);
        assert_eq!(
            answer["body"]["error"]["message"],
            "<html>bad gateway</html>"
        );
    }

    /// A provider that answers its Nth request with `answers(N)` (from 0): a status line, its
    /// headers and its body, or `None` to close the connection with no answer. How many requests
    /// came, and each one's body, are kept.
    async fn answering_in_turn(
        answers: impl Fn(usize) -> Option<(&'static str, &'static str, &'static str)> + Send + 'static,
    ) -> (std::net::SocketAddr, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let got = Arc::new(Mutex::new(Vec::new()));
        let kept = got.clone();
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = listener.accept().await {
                let mut buf = vec![0u8; 65536];
                let n = tcp.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                let body = request.split("\r\n\r\n").nth(1).unwrap_or("").to_owned();
                let at = {
                    let mut got = kept.lock().unwrap();
                    got.push(body);
                    got.len() - 1
                };
                let Some((status, headers, body)) = answers(at) else {
                    continue;
                };
                let answer = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = tcp.write_all(answer.as_bytes()).await;
            }
        });
        (addr, got)
    }

    const RATE_LIMITED: &str = r#"{"type":"error","error":{"type":"rate_limit_error","message":"Number of request tokens has exceeded your per-minute rate limit"}}"#;
    const OVERLOADED: &str =
        r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#;
    const ANSWERED: &str = r#"{"id":"msg_1","type":"message","role":"assistant","content":[{"type":"text","text":"Done."}],"stop_reason":"end_turn","usage":{"input_tokens":10,"output_tokens":2}}"#;

    /// A state whose runs ask their provider again for at most `seconds`.
    async fn state_asking_for(
        addr: std::net::SocketAddr,
        seconds: u32,
    ) -> (tempfile::TempDir, AppState) {
        let (dir, mut state) = state_with(Some(Arc::new(Local(addr)))).await;
        let mut config = (*state.config).clone();
        config.targets.limits.run_provider_wait_s = seconds;
        state.config = Arc::new(config);
        provider_at(&state, addr).await;
        (dir, state)
    }

    #[test]
    fn the_runner_s_end_says_whose_it_is_to_mend() {
        // A target's refusal and the model giving up
        // each fail the run with a reason of their own, which its RUN's `ended_reason` reads.
        assert_eq!(ended_by(Outcome::Done), (State::Done, None));
        assert_eq!(ended_by(Outcome::Turns), (State::Failed, Some(WHY_TURNS)));
        assert_eq!(ended_by(Outcome::Target), (State::Failed, Some(WHY_TARGET)));
        assert_eq!(ended_by(Outcome::Model), (State::Failed, Some(WHY_MODEL)));
        // A failure with no reason of the runner's keeps the edge's own (a provider's refusal).
        assert_eq!(ended_by(Outcome::Failed), (State::Failed, None));
    }

    /// A rate limit, an overload and a connection that broke are each
    /// asked again, the same request, after the answer's `retry-after` or a growing pause; the run
    /// is `retrying` meanwhile and says why at each pause; the answer that came at last is the
    /// runner's. Past `[limits] run_provider_wait_s`, or asked to wait longer than is left, the
    /// run fails and says so; a 401 isn't asked again.
    #[tokio::test]
    async fn a_provider_s_passing_trouble_is_asked_again_and_said() {
        let (addr, got) = answering_in_turn(|n| match n {
            0 => Some((
                "429 Too Many Requests",
                "retry-after: 0.05\r\n",
                RATE_LIMITED,
            )),
            1 => Some(("529 Overloaded", "retry-after: 0.05\r\n", OVERLOADED)),
            // The connection closes with no answer: asked again after the first pause, 2 s.
            2 => None,
            _ => Some(("200 OK", "", ANSWERED)),
        })
        .await;
        let (_dir, state) = state_asking_for(addr, 600).await;
        let run = Arc::new(Run::new("dev", spec("dev-ssh", 1000)));
        run.set_state(State::Running);
        let asking = {
            let (state, run) = (state.clone(), run.clone());
            tokio::spawn(async move {
                ask(
                    &state,
                    &run,
                    "/v1/messages",
                    Vec::new(),
                    b"{\"n\":1}".to_vec(),
                )
                .await
            })
        };
        // While it waits, it is `retrying`, since its first `retrying` event.
        let mut seen = false;
        for _ in 0..500 {
            let (events, _) = run.events_after(None, Duration::ZERO).await;
            if events.len() == 3 {
                assert_eq!(run.state(), State::Retrying);
                let json = run.json();
                assert_eq!(json["state"], "retrying");
                assert_eq!(json["since"], events[0]["at"]);
                seen = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(seen, "the run never said it waits for its provider");
        let answer: Value = serde_json::from_slice(&asking.await.unwrap().unwrap()).unwrap();
        assert_eq!(answer["status"], 200);
        assert_eq!(answer["body"]["content"][0]["text"], "Done.");
        assert_eq!(run.state(), State::Running);
        assert_eq!(run.json()["since"], Value::Null);
        // Its provider answered at last: nothing of its trouble would be why the run failed.
        assert_eq!(run.inner().why, None);
        // The same request each time.
        assert_eq!(*got.lock().unwrap(), vec![r#"{"n":1}"#; 4]);
        let (events, _) = run.events_after(None, Duration::ZERO).await;
        let kinds: Vec<&str> = events.iter().filter_map(|e| e["kind"].as_str()).collect();
        assert_eq!(
            kinds,
            ["retrying", "retrying", "retrying", "model", "usage"]
        );
        assert_eq!(
            events[0]["text"],
            "The provider claude couldn't answer: it answered 429 (rate_limit_error: Number of \
             request tokens has exceeded your per-minute rate limit). Salsa asks it again in 1 s."
        );
        assert_eq!(
            events[1]["text"],
            "The provider claude couldn't answer: it answered 529 (overloaded_error: \
             Overloaded). Salsa asks it again in 1 s."
        );
        let broke = events[2]["text"].as_str().unwrap();
        assert!(
            broke.starts_with(
                "The provider claude couldn't answer: no HTTP answer from the provider"
            ) && broke.ends_with("Salsa asks it again in 2 s."),
            "{broke}"
        );
        for (n, status) in [(0, json!(429)), (1, json!(529)), (2, Value::Null)] {
            let detail = &events[n]["detail"];
            assert_eq!(detail["status"], status);
            assert_eq!(detail["tries"], n + 1);
            assert!(detail["next_at"].as_str().unwrap() < detail["until"].as_str().unwrap());
        }

        // Always rate-limited, for longer than the limit: the run fails, saying so. Its
        // `retry-after: 0` is a pause of a second all the same, so 3 s are 3 tries, not as many as
        // the provider answers.
        let (addr, got) = answering_in_turn(|_| {
            Some(("429 Too Many Requests", "retry-after: 0\r\n", RATE_LIMITED))
        })
        .await;
        let (_dir, state) = state_asking_for(addr, 3).await;
        let run = Arc::new(Run::new("dev", spec("dev-ssh", 1000)));
        let ended = ask(&state, &run, "/v1/messages", Vec::new(), b"{}".to_vec()).await;
        let Err((State::Failed, said)) = ended else {
            panic!("a provider rate-limited past the limit didn't fail the run: {ended:?}");
        };
        assert_eq!(got.lock().unwrap().len(), 3);
        assert_eq!(
            run.inner().why,
            Some(WHY_PROVIDER),
            "the provider is why it failed"
        );
        assert!(
            said.starts_with("The provider claude still couldn't answer after ")
                && said.ends_with(
                    " s and 3 tries: it answered 429 (rate_limit_error: Number of request tokens \
                     has exceeded your per-minute rate limit). Salsa stopped asking: a run asks \
                     its provider again for at most 3 s ([limits] run_provider_wait_s)."
                ),
            "{said}"
        );

        // Asked to wait longer than is left: it fails at once.
        let (addr, got) = answering_in_turn(|_| {
            Some((
                "429 Too Many Requests",
                "retry-after: 3600\r\n",
                RATE_LIMITED,
            ))
        })
        .await;
        let (_dir, state) = state_asking_for(addr, 600).await;
        let run = Arc::new(Run::new("dev", spec("dev-ssh", 1000)));
        let ended = ask(&state, &run, "/v1/messages", Vec::new(), b"{}".to_vec()).await;
        let Err((State::Failed, said)) = ended else {
            panic!("a wait past the limit didn't fail the run: {ended:?}");
        };
        assert_eq!(got.lock().unwrap().len(), 1);
        assert!(
            said.ends_with(
                "and asks to wait 1 h before it is asked again, longer than Salsa waits for it: a \
                 run asks its provider again for at most 10 min ([limits] run_provider_wait_s)."
            ),
            "{said}"
        );

        // A 401: asking again can't help, so the runner hears it at once.
        let (addr, got) = answering_in_turn(|_| {
            Some((
                "401 Unauthorized",
                "",
                r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#,
            ))
        })
        .await;
        let (_dir, state) = state_asking_for(addr, 600).await;
        let run = Arc::new(Run::new("dev", spec("dev-ssh", 1000)));
        let answer = ask(&state, &run, "/v1/messages", Vec::new(), b"{}".to_vec())
            .await
            .unwrap();
        let answer: Value = serde_json::from_slice(&answer).unwrap();
        assert_eq!(answer["status"], 401);
        assert_eq!(got.lock().unwrap().len(), 1);
        // The runner ends the run with the refusal: the provider is why it failed.
        assert_eq!(run.inner().why, Some(WHY_PROVIDER));
        let (events, _) = run.events_after(None, Duration::ZERO).await;
        assert!(events.iter().all(|e| e["kind"] != "retrying"), "{events:?}");
    }

    #[tokio::test]
    async fn a_provider_request_carries_the_key_and_counts_its_tokens() {
        // A provider that answers one request: what it got, kept.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let got = Arc::new(Mutex::new(String::new()));
        let kept = got.clone();
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = listener.accept().await {
                // Its head and its body may come one after the other.
                let (mut buf, mut n) = (vec![0u8; 65536], 0);
                while !buf[..n].ends_with(b"\"messages\":[]}") {
                    match tcp.read(&mut buf[n..]).await {
                        Ok(more) if more > 0 => n += more,
                        _ => break,
                    }
                }
                *kept.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).into_owned();
                // Most of its prompt read from the provider's cache:
                // 750 tokens all the same.
                let body = r#"{"content":[{"type":"text","text":"Hello."}],"stop_reason":"end_turn","usage":{"input_tokens":40,"cache_creation_input_tokens":60,"cache_read_input_tokens":600,"output_tokens":50}}"#;
                let answer = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = tcp.write_all(answer.as_bytes()).await;
            }
        });
        let (_dir, state) = state_with(Some(Arc::new(Local(addr)))).await;
        let settings = Settings {
            kind: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            base_url: format!("http://127.0.0.1:{}/gw", addr.port()),
            roles: Vec::new(),
            run_tokens: 1000,
            ca_certificates: String::new(),
        };
        state
            .db
            .run(move |s| {
                s.put_provider("claude", &settings, true, &Precondition::Absent, "dev", 1)
            })
            .await
            .unwrap()
            .unwrap();
        let key = "sk-ant-test-0123456789";
        state
            .keys
            .put_provider_key("claude", salsa_ipc::Secret::new(key.as_bytes().to_vec()))
            .await
            .unwrap();
        let run = Arc::new(Run::new("dev", spec("dev-ssh", 1000)));
        let body = br#"{"model":"claude-opus-5-5","messages":[]}"#.to_vec();
        let answer = ask(
            &state,
            &run,
            "/v1/messages",
            vec!["a-beta".into()],
            body.clone(),
        )
        .await
        .unwrap();
        let answer: Value = serde_json::from_slice(&answer).unwrap();
        assert_eq!(answer["status"], 200);
        assert_eq!(answer["body"]["content"][0]["text"], "Hello.");
        let request = got.lock().unwrap().clone();
        assert!(
            request.starts_with("POST /gw/v1/messages HTTP/1.1\r\n"),
            "{request}"
        );
        assert!(
            request.contains(&format!("x-api-key: {key}\r\n")),
            "{request}"
        );
        assert!(
            request.contains("anthropic-version: 2023-06-01\r\n"),
            "{request}"
        );
        assert!(request.contains("anthropic-beta: a-beta\r\n"), "{request}");
        assert_eq!(run.json()["tokens"], 750);
        let (events, _) = run.events_after(None, Duration::ZERO).await;
        assert!(
            events
                .iter()
                .any(|e| e["kind"] == "model" && e["text"] == "Hello." && e["detail"] == json!({}))
        );
        // The key is in no event; a runner's request for another path is refused.
        assert!(!serde_json::to_string(&events).unwrap().contains(key));
        let refused = ask(&state, &run, "/admin", Vec::new(), body.clone())
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&refused).contains("may not ask"));
        // What it read from the cache is said beside its tokens, which count it as any other.
        let usage_events = |events: &[Value]| -> Vec<Value> {
            events
                .iter()
                .filter(|e| e["kind"] == "usage")
                .map(|e| e["detail"].clone())
                .collect()
        };
        assert_eq!(
            usage_events(&events),
            [json!({"tokens": 750, "budget": 1000, "cached": 600})]
        );
        // The next answer passes the budget of 1000: the run ends, where it would with no cache.
        let ended = ask(&state, &run, "/v1/messages", Vec::new(), body.clone()).await;
        assert!(matches!(ended, Err((State::Budget, _))));
        let (events, _) = run.events_after(None, Duration::ZERO).await;
        assert_eq!(
            usage_events(&events)[1],
            json!({"tokens": 1500, "budget": 1000, "cached": 1200})
        );
        // A run the store kept goes on counting from its newest usage event.
        let (row, kept_events, ..) = run.row();
        let kept = Run::from_kept(salsa_control::runs::KeptRun {
            row,
            events: kept_events,
        })
        .unwrap();
        let counted = {
            let inner = kept.inner();
            (inner.tokens, inner.cached)
        };
        assert_eq!(counted, (1500, 1200));
        let again = ask(&state, &run, "/v1/messages", Vec::new(), body).await;
        assert!(
            matches!(again, Err((State::Budget, _))),
            "no request past the budget"
        );
    }

    /// The instance's checks a second hold, however many
    /// runs wait. 1,000 runs that check every 2 s want 500 checks a second; at the default
    /// `[limits] run_checks_per_s` (200) one node gives them 200, and each of three nodes up a
    /// third of that, so the store sees at most 200 checks a second (about 1,000 Postgres
    /// transactions at a check's 5) whatever the runs ask. A check due meanwhile waits its turn,
    /// in the order they came due, and none is starved.
    #[tokio::test(start_paused = true)]
    async fn a_thousand_waiting_runs_check_no_faster_than_the_instance_s_checks_a_second() {
        let per_s = f64::from(crate::config::Limits::default().run_checks_per_s);
        assert_eq!(per_s, 200.0);
        for nodes in [1_u32, 3] {
            let turns = Arc::new(Turns::default());
            let made = Arc::new(std::sync::atomic::AtomicU64::new(0));
            let waited = Arc::new(std::sync::atomic::AtomicU64::new(0));
            let runs: Vec<_> = (0..1000)
                .map(|_| {
                    let (turns, made, waited) = (turns.clone(), made.clone(), waited.clone());
                    tokio::spawn(async move {
                        loop {
                            let w = turns.take(per_s / f64::from(nodes)).await;
                            made.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            waited.fetch_max(
                                w.as_millis() as u64,
                                std::sync::atomic::Ordering::Relaxed,
                            );
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        }
                    })
                })
                .collect();
            tokio::time::sleep(Duration::from_secs(10)).await;
            for run in &runs {
                run.abort();
            }
            let made = made.load(std::sync::atomic::Ordering::Relaxed);
            // This node's share of 10 s: 2,000 on one node, 667 on each of three.
            let share = 2000 / u64::from(nodes);
            assert!(
                made <= share + 1,
                "{made} checks on one of {nodes} nodes in 10 s"
            );
            assert!(
                made + 2 >= share,
                "{made} checks on one of {nodes} nodes in 10 s"
            );
            // Due every 2 s and given 200 a second, a check waited its turn seconds.
            assert!(waited.load(std::sync::atomic::Ordering::Relaxed) >= 2000);
        }
    }

    /// A wait writes its checks to the store at most once a
    /// minute, and the edge's stop writes those since: the next start goes on with their count.
    #[tokio::test]
    async fn a_sleeping_run_s_checks_are_kept_as_the_edge_stops() {
        let (_dir, state) = state_with(None).await;
        let run = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
        let id = run.id.clone();
        let wait = Wait {
            what: "the file".into(),
            target: None,
            command: Some("test -e /tmp/x".into()),
            region: None,
            press: None,
            every_s: 2,
            started: 1,
            deadline: 9_999_999_999,
            next: 1,
            checks: 0,
            turn_waited_s: None,
            last: None,
            failed: 0,
            failure: None,
            failing: None,
            calm: 0,
            first: None,
            answer: None,
        };
        run.inner().wait = Some(wait);
        run.set_state(State::Sleeping);
        run.write(&state.db, None).await.unwrap();
        // Checks since, as a wait counts them between its writes.
        run.inner().wait.as_mut().unwrap().checks = 29;
        let kept = |state: &AppState| {
            let (db, id) = (state.db.clone(), id.clone());
            async move {
                let kept = db.run(move |s| s.kept_run(&id)).await.unwrap().unwrap();
                Run::from_kept(kept)
                    .unwrap()
                    .inner()
                    .wait
                    .as_ref()
                    .unwrap()
                    .checks
            }
        };
        assert_eq!(kept(&state).await, 0);
        flush(
            &state,
            tokio::time::Instant::now() + Duration::from_secs(10),
        )
        .await;
        assert_eq!(kept(&state).await, 29);
    }

    /// [`keep`] waits a moment after a change before it
    /// writes, so that a burst is one write; what changed when the edge stops in that moment is
    /// written by the stop's [`flush`], so that the next start resumes the run from it (a run's
    /// command and its retrying, lost there, ran again: `runs.provider-trouble`).
    #[tokio::test]
    async fn a_running_run_s_last_changes_are_kept_as_the_edge_stops() {
        let (_dir, state) = state_with(None).await;
        let run = state
            .runs
            .started_for_test(&state, "dev", spec("dev-ssh", 1000), State::Running)
            .await;
        let seq = run.event("action", "run it", json!({"tool": "shell_run"}));
        state.shutdown.cancel();
        let events = |state: &AppState| {
            let (db, id) = (state.db.clone(), run.id.clone());
            async move {
                db.run(move |s| s.kept_run(&id))
                    .await
                    .unwrap()
                    .unwrap()
                    .events
            }
        };
        flush(
            &state,
            tokio::time::Instant::now() + Duration::from_secs(10),
        )
        .await;
        assert_eq!(events(&state).await.last().unwrap().0, seq);
        assert!(!run.unwritten());
    }

    /// A check that waited its turn says how long on the
    /// run's wait (the Runs card reads it), and its row keeps it. Three runs that check every 2 s
    /// at one check a second: the store's checks wait.
    #[tokio::test]
    async fn a_check_that_waited_its_turn_says_so_on_its_run() {
        let (_dir, mut state) = state_with(None).await;
        let mut config = (*state.config).clone();
        config.targets.limits.run_checks_per_s = 1;
        state.config = Arc::new(config);
        let runs: Vec<_> = (0..3)
            .map(|_| state.runs.keep_for_test("dev", spec("dev-ssh", 1000)))
            .collect();
        let args = json!({"what": "the file", "check_every": 2, "until": 600, "command": "test -e /tmp/x"});
        let waits: Vec<_> = runs
            .iter()
            .map(|run| {
                run.set_state(State::Running);
                let (state, run, data) = (
                    state.clone(),
                    run.clone(),
                    serde_json::to_vec(&args).unwrap(),
                );
                tokio::spawn(async move { wait(&state, &run, &data).await })
            })
            .collect();
        let late = || {
            runs.iter()
                .find(|run| {
                    run.json()["wait"]["turn_waited_s"]
                        .as_u64()
                        .is_some_and(|s| s >= 1)
                })
                .cloned()
        };
        let mut found = None;
        for _ in 0..1000 {
            found = late();
            if found.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let run = found.unwrap_or_else(|| {
            panic!(
                "no check waited its turn: {:?}",
                runs.iter()
                    .map(|r| r.json()["wait"].clone())
                    .collect::<Vec<_>>()
            )
        });
        // Its row, read back, says so too: another node's card reads it.
        let (row, events, _, _) = run.row();
        let kept = Run::from_kept(salsa_control::runs::KeptRun { row, events }).unwrap();
        assert!(
            kept.inner()
                .wait
                .as_ref()
                .unwrap()
                .turn_waited_s
                .is_some_and(|s| s >= 1)
        );
        for wait in waits {
            wait.abort();
        }
    }

    /// A run waiting with `check_every` 2 for an hour,
    /// 1,800 checks of its command on the session its checks keep, leaves no record of its
    /// checks' jobs: each goes with the next job's record, and the last as the wait ends. A kill
    /// meanwhile names the job the run started itself, still running, and none of its checks'.
    /// The clock is the test's, 2 s a check: a session replays a call made again within 2 s.
    ///
    /// And each check costs the store 4 calls (at most 5
    /// Postgres transactions, `scale.waiting`), on the path a real target takes: the command's
    /// job is still running as it starts (the edge starts it with no wait), and its poll finds
    /// it ended. Its job has no tty, so the poll reads nothing withheld from it in the store.
    #[tokio::test(start_paused = true)]
    async fn a_waiting_run_s_checks_leave_no_job_record() {
        use salsa_ipc::{JobRequest, JobResult, JobStatus};
        let (_dir, state) = state_with(None).await;
        let run = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
        run.set_state(State::Running);
        let lane = run.lane();
        let (agent, mut adapter) = state.agents.insert_test_agent_with(
            run.principal.id(),
            crate::agent::run_of(Some(&lane)),
            "dev-ssh",
            crate::random_id::<12>("sh-"),
            None,
            None,
        );
        // The target: the run's own job runs on; each check's command is running as it starts,
        // and has exited 1 at its poll, so nothing came.
        let started = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let starts = started.clone();
        tokio::spawn(async move {
            while let Some(cmd) = adapter.recv().await {
                let crate::agent::Cmd::Job { request, reply, .. } = cmd else {
                    continue;
                };
                let (job, running) = match request {
                    JobRequest::Run { job, .. } => {
                        starts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        (job, true)
                    }
                    JobRequest::Write(poll) => (poll.job, false),
                    _ => continue,
                };
                let _ = reply.send(Ok(JobResult {
                    job,
                    status: if running {
                        JobStatus::Running
                    } else {
                        JobStatus::Exited
                    },
                    exit_code: (!running).then_some(1),
                    timed_out: false,
                    offset: 0,
                    next_offset: 0,
                    head: String::new(),
                    tail: String::new(),
                    omitted: None,
                    screen: None,
                    withheld: Vec::new(),
                }));
            }
        });
        let place = state.limits.run(&state.agents, run.principal.id()).unwrap();
        let own = crate::api::start_job(
            &state,
            &agent,
            salsa_ipc::RunJob {
                cmd: "sleep 86400".into(),
                workdir: None,
                env: Vec::new(),
                login: false,
                shell: None,
                stdin: false,
                yield_ms: 0,
                timeout_ms: None,
                max_output_tokens: 100,
                tty: None,
                view: salsa_ipc::JobView::Stream,
                sudo: None,
            },
            None,
            place,
        )
        .await
        .unwrap()
        .job;
        let records = || {
            let (db, who) = (state.db.clone(), run.principal.id().to_owned());
            async move {
                db.run(move |s| s.jobs_of(&who))
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|r| r.job)
                    .collect::<Vec<_>>()
            }
        };
        let now = salsa_control::store::now();
        let wait = Wait {
            what: "the file".into(),
            target: None,
            command: Some("test -e /tmp/x".into()),
            region: None,
            press: None,
            every_s: 2,
            started: now,
            deadline: now + 3600,
            next: now,
            checks: 0,
            turn_waited_s: None,
            last: None,
            failed: 0,
            failure: None,
            failing: None,
            calm: 0,
            first: None,
            answer: None,
        };
        let mut held = Some(agent.handle.clone());
        let mut calls = 0;
        for n in 0..1800 {
            tokio::time::advance(Duration::from_secs(2)).await;
            let before = state.db.calls();
            let look = check(&state, &run, &wait, &mut held).await.unwrap();
            calls += state.db.calls() - before;
            assert_eq!(
                (look.exit_code, look.failed.as_deref()),
                (Some(1), None),
                "check {n}"
            );
            assert_eq!(held.as_deref(), Some(agent.handle.as_str()), "check {n}");
            if n % 100 == 99 {
                // The run's own job, and its last check's, which the next record takes.
                assert_eq!(records().await.len(), 2, "after check {n}");
                assert_eq!(
                    crate::kills::named(&state, run.principal.id()).await,
                    std::collections::BTreeMap::from([("dev-ssh".to_owned(), vec![own.clone()])])
                );
            }
        }
        // 4 store calls a check, and now and then a fifth: one more call
        // at every check would make 6.
        assert!(
            calls * 2 <= 1800 * 9,
            "{calls} store calls for 1,800 checks"
        );
        // Each check ran its command: none was a replay of the one before.
        assert_eq!(started.load(std::sync::atomic::Ordering::Relaxed), 1 + 1800);
        forget_ended(&state).await;
        assert_eq!(records().await, [own]);
    }

    /// The edge holds a run's wait. It sleeps (`sleeping`, its wait in the API),
    /// checks at once and at each `check_every` (here dev-ssh can't open, which is no change),
    /// and ends when the person wakes it, writes to it, or it runs out; a resumed runner's same
    /// wait gives its end again until the runner saves past it. Its row, read back, is the run as
    /// it was, still sleeping in its wait.
    #[tokio::test]
    async fn a_run_s_wait_sleeps_until_it_is_woken_written_to_or_runs_out() {
        let (_dir, state) = state_with(None).await;
        let run = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
        run.set_state(State::Running);
        let waiting = |args: Value| {
            let (state, run) = (state.clone(), run.clone());
            tokio::spawn(async move {
                let answer = wait(&state, &run, &serde_json::to_vec(&args).unwrap()).await;
                serde_json::from_slice::<Value>(&answer.unwrap()).unwrap()
            })
        };
        let asleep = || async {
            for _ in 0..500 {
                if run.state() == State::Sleeping && run.json()["wait"]["checks"] == 1 {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("the run didn't sleep: {}", run.json());
        };
        let args = json!({"what": "the  file\nx", "check_every": 60, "until": 3600, "command": "test -e /tmp/x"});

        // Arguments that aren't a wait's are said to the model, and nothing sleeps.
        let refused =
            waiting(json!({"what": "x", "check_every": 1, "until": 60, "command": "true"}));
        assert_eq!(
            refused.await.unwrap()["error"],
            "check_every must be 2 to 86400 seconds"
        );
        let refused = waiting(json!({"what": "x", "check_every": 60, "until": 60}));
        assert!(
            refused.await.unwrap()["error"]
                .as_str()
                .unwrap()
                .contains("needs command")
        );
        assert_eq!(run.state(), State::Running);

        let woken = waiting(args.clone());
        asleep().await;
        let api = run.json();
        assert_eq!(api["state"], "sleeping");
        assert!(api["since"].is_string(), "{api}");
        assert_eq!(api["session"], Value::Null);
        assert_eq!(api["wait"]["what"], "the file x");
        assert_eq!(api["wait"]["check_every"], 60);
        // Its row, read back: the same run, still in its wait.
        let (row, events, _, _) = run.row();
        let kept = Run::from_kept(salsa_control::runs::KeptRun { row, events }).unwrap();
        assert_eq!(kept.state(), State::Sleeping);
        assert_eq!(kept.json(), api);
        assert_eq!(kept.inner().wait, run.inner().wait);
        // The person wakes it: one more check, then the model hears it.
        assert!(run.wake());
        let answer = woken.await.unwrap();
        assert_eq!(answer["why"], "woken");
        assert_eq!(answer["checks"], 2);
        assert!(answer["check"].as_str().unwrap().contains(':'), "{answer}");
        assert_eq!(run.state(), State::Running);
        assert!(!run.wake(), "a run that doesn't sleep isn't woken");
        assert_eq!(run.json()["wait"], Value::Null);
        // A resumed runner's same wait gives its end again, until the runner saves past it: a
        // save the store refused isn't one.
        assert_eq!(waiting(args.clone()).await.unwrap(), answer);
        let batch = |sql: &'static str| {
            let db = state.db.clone();
            async move { db.run(move |s| s.execute_batch(sql)).await.unwrap() }
        };
        batch("ALTER TABLE runs RENAME TO runs_away").await;
        save(&state, &run, b"{}".to_vec()).await.unwrap();
        batch("ALTER TABLE runs_away RENAME TO runs").await;
        assert_eq!(waiting(args.clone()).await.unwrap(), answer);
        save(&state, &run, b"{}".to_vec()).await.unwrap();
        assert_eq!(run.inner().wait, None);
        assert_eq!(load(&state, &run).await.unwrap(), b"{}");
        // A wake that came as that wait ended (its check going) isn't the next wait's.
        run.set_state(State::Sleeping);
        assert!(run.wake());
        run.set_state(State::Running);

        // A message wakes it.
        let written = waiting(args.clone());
        asleep().await;
        message(&state, &run, "Go on now.", None, None).unwrap();
        assert_eq!(written.await.unwrap()["why"], "message");
        save(&state, &run, b"{}".to_vec()).await.unwrap();
        // A message the model hasn't had yet wakes a wait at once: the model hears it first.
        hear(&run, false).await;

        // A wait of 1 s runs out at its second check.
        let over = waiting(json!({"what": "x", "check_every": 2, "until": 1, "command": "true"}));
        let answer = tokio::time::timeout(Duration::from_secs(20), over)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(answer["why"], "over");

        let (events, _) = run.events_after(None, Duration::ZERO).await;
        let kinds: Vec<&str> = events.iter().filter_map(|e| e["kind"].as_str()).collect();
        assert_eq!(
            kinds,
            [
                "sleeping", "woke", "sleeping", "message", "woke", "sleeping", "woke"
            ]
        );
        assert_eq!(events[0]["text"], "the file x");
        assert_eq!(events[0]["detail"]["command"], "test -e /tmp/x");
        assert_eq!(events[1]["detail"]["why"], "woken");
        assert_eq!(events[1]["text"], "You woke it: the agent looks now.");
    }

    /// A wait whose checks have failed three times and for three minutes ends, and its model hears
    /// that Salsa doesn't know; the next one is twice as patient. Here the wait is one kept from
    /// before a restart, dev-ssh can't open, and its third failure is the first check.
    #[tokio::test]
    async fn a_wait_that_cannot_look_ends_and_says_so() {
        let (_dir, state) = state_with(None).await;
        let run = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
        run.set_state(State::Running);
        let args =
            json!({"what": "the file", "check_every": 600, "until": 7200, "command": "true"});
        let blind_since = |ago: i64, calm: u64| {
            let now = salsa_control::store::now();
            run.inner().wait = Some(Wait {
                what: "the file".into(),
                command: Some("true".into()),
                press: None,
                every_s: 600,
                started: now - 1000,
                deadline: now + 6200,
                next: now,
                failed: 2,
                failing: Some(now - ago),
                calm,
                ..reloading(None)
            });
        };
        let data = serde_json::to_vec(&args).unwrap();
        blind_since(200, 0);
        let answer: Value =
            serde_json::from_slice(&wait(&state, &run, &data).await.unwrap()).unwrap();
        assert_eq!(answer["why"], "blind", "{answer}");
        assert_eq!(answer["failed_checks"], 3);
        let (said, error) =
            crate::runner::anthropic::wait_words(answer.as_object().unwrap(), false);
        assert!(
            !error && said.starts_with("Salsa couldn't look: its last 3 checks failed, for 3 min"),
            "{said}"
        );
        assert!(
            said.contains("it doesn't know whether what you wait for has come"),
            "{said}"
        );
        // The wait after it knows that the one before saw nothing.
        assert_eq!(calm_waits(&run.inner().events), 1);
        save(&state, &run, b"{}".to_vec()).await.unwrap();
        // Not so long, or more patient: it goes on, and looks again within a minute.
        for (ago, calm) in [(100, 0), (200, 1)] {
            blind_since(ago, calm);
            let going = {
                let (state, run, data) = (state.clone(), run.clone(), data.clone());
                tokio::spawn(async move { wait(&state, &run, &data).await })
            };
            for _ in 0..500 {
                if run.json()["wait"]["failed_checks"] == 3 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let kept = run.inner().wait.clone().unwrap();
            assert_eq!((kept.failed, &kept.answer), (3, &None));
            assert!(kept.next <= salsa_control::store::now() + FAILED_AGAIN_S);
            going.abort();
            run.set_state(State::Running);
        }
    }

    /// The times of a wait's ends when nothing comes, on a clock of the test's own: for each check,
    /// how long it takes and whether it sees. Gives its end, when, and the checks it took.
    fn ends_at(
        wait: &mut Wait,
        mut check: impl FnMut(u64) -> (i64, bool),
    ) -> (&'static str, i64, u64) {
        let mut now = wait.started;
        loop {
            now = now.max(wait.next);
            if now >= wait.deadline {
                return ("over", now, wait.checks);
            }
            let (takes, sees) = check(wait.checks);
            now += takes;
            let look = Look {
                screen: sees.then(|| "same".into()),
                failed: (!sees).then(|| "target_unreachable: down".into()),
                ..Look::default()
            };
            wait.checks += 1;
            wait.looked(&look, now);
            if let Some(why) = wait.gives_up(now) {
                return (why, now, wait.checks);
            }
            wait.next = wait.next_check(now);
            assert!(wait.next >= now);
        }
    }

    #[test]
    fn a_wait_that_sees_no_change_shows_its_model_the_screen() {
        const WEEK: i64 = 7 * 24 * 3600;
        let waits = |every_s, calm| Wait {
            every_s,
            calm,
            deadline: WEEK,
            ..reloading(Some("same"))
        };
        let sees = |_| (1, true);
        // After 15 minutes, however seldom it checks; then after twice as long each time.
        assert_eq!(ends_at(&mut waits(60, 0), sees), ("unchanged", 901, 16));
        assert_eq!(ends_at(&mut waits(86_400, 0), sees), ("unchanged", 901, 2));
        assert_eq!(ends_at(&mut waits(3600, 1), sees), ("unchanged", 1801, 2));
        // A week of one wait asked again each time.
        let (mut at, mut turns) = (0, 0);
        while at < WEEK {
            at += ends_at(&mut waits(3600, turns), sees).1;
            turns += 1;
        }
        assert_eq!(turns, 13);
        // Its own end comes first, and a terminal's command says what it looks for.
        let mut short = Wait {
            deadline: 600,
            ..waits(60, 0)
        };
        assert_eq!(ends_at(&mut short, sees).0, "over");
        let mut command = Wait {
            command: Some("test -e x".into()),
            press: None,
            ..waits(3600, 0)
        };
        assert_eq!(ends_at(&mut command, sees).0, "over");
    }

    #[test]
    fn a_wait_whose_checks_fail_ends_and_a_slow_one_does_not() {
        let waits = |every_s| Wait {
            every_s,
            ..reloading(Some("same"))
        };
        // Down from the first check: tried again each minute at the latest, three minutes long.
        assert_eq!(ends_at(&mut waits(3600), |_| (0, false)), ("blind", 180, 4));
        assert_eq!(ends_at(&mut waits(2), |_| (0, false)), ("blind", 180, 91));
        // Each check hangs to its limit.
        assert_eq!(ends_at(&mut waits(60), |_| (60, false)), ("blind", 300, 3));
        // Away for two minutes, or for every other check: seen again, it isn't blind.
        let away = |n| (0, !(2..4).contains(&n));
        assert_eq!(ends_at(&mut waits(60), away).0, "unchanged");
        assert_eq!(ends_at(&mut waits(60), |n| (0, n % 2 == 0)).0, "unchanged");
        // Slow, 9 s for each look: a look all the same.
        assert_eq!(ends_at(&mut waits(60), |_| (9, true)).0, "unchanged");
    }

    /// A start whose caller goes while the store writes its run (its connection cut) is driven all
    /// the same, and another with its key is that run.
    #[tokio::test]
    async fn a_start_whose_caller_goes_is_driven_and_its_key_finds_it() {
        let (_dir, state) = state_with(None).await;
        let key = |body: &str| {
            Some(StartKey {
                key: "k1".into(),
                body: body.into(),
            })
        };
        let start = state
            .runs
            .start(&state, "dev", spec("nope", 1000), key("h1"));
        // Asked once, and gone: a timeout of zero is rounded up to the timer's next tick, by which a
        // quick store has answered.
        tokio::select! {
            biased;
            _ = start => panic!("its caller went before the answer"),
            () = std::future::ready(()) => {}
        }
        let keyed = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let found = state.db.run(|s| s.run_keyed("dev", "k1")).await.unwrap();
                match found {
                    Some(keyed) => break keyed,
                    None => tokio::time::sleep(Duration::from_millis(10)).await,
                }
            }
        })
        .await
        .expect("the store has the run");
        let again = state
            .runs
            .start(&state, "dev", spec("nope", 1000), key("h2"))
            .await
            .map(|run| run.id.clone());
        assert!(
            matches!(&again, Err(NotStarted::Before(k)) if *k == keyed),
            "{again:?}"
        );
        let run = state.runs.get("dev", &keyed.run).expect("it is held here");
        assert!(run.ended(Duration::from_secs(20)).await, "it was driven");
    }

    /// A run is kept as it changes, its events with it, and read back at the
    /// next start: one that ended stays ended; one that went on goes on, with a `resumed` event.
    #[tokio::test]
    async fn runs_are_kept_and_go_on_after_a_restart() {
        let (_dir, state) = state_with(None).await;
        let ended = state
            .runs
            .start(&state, "dev", spec("nope", 1000), None)
            .await
            .unwrap();
        assert!(ended.ended(Duration::from_secs(20)).await);
        let going = state.runs.keep_for_test("dev", spec("nope", 1000));
        keep(&state, &going);
        going.event("model", "Hello.", json!({}));
        // An embedder's run, whose service principal is killed while the edge is down.
        const SP: &str = "sp-0000000000000000000000a1";
        let embedded = state.runs.keep_for_test(SP, spec("nope", 1000));
        keep(&state, &embedded);
        embedded.event("model", "Hello.", json!({}));
        // Each run is found by its id: runs created in the same second are kept in the order
        // their first writes came, and each run's writes are its own task's, so the ended run's
        // first can come after the others'.
        let kept = || async { state.db.run(|s| s.kept_runs(KEEP_RUNS)).await.unwrap() };
        let all_kept = |runs: &[salsa_control::runs::KeptRun]| {
            let events = |id: &str| runs.iter().find(|r| r.row.id == id).map(|r| r.events.len());
            runs.len() == 3
                && events(&ended.id) == Some(3)
                && events(&going.id) == Some(1)
                && events(&embedded.id) == Some(1)
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let mut runs = kept().await;
        while !all_kept(&runs) && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
            runs = kept().await;
        }
        let row = |id: &str| {
            let run = runs.iter().find(|r| r.row.id == id);
            run.unwrap_or_else(|| panic!("{id} isn't kept"))
        };
        assert_eq!(runs.len(), 3);
        assert_eq!(row(&ended.id).row.state, "failed");
        assert_eq!(row(&ended.id).events.len(), 3);
        assert_eq!(row(&going.id).events.len(), 1);
        assert_eq!(row(&embedded.id).events.len(), 1);

        // The next start: a new edge's runs, read from the store.
        let mut again = state.clone();
        again.runs = Arc::new(Runs::new(None, Spawner::InProcess));
        // The kill is enforced before the runs are read, as at a start: it finds none of them.
        crate::kills::kill_as(&again, SP, "dev", "gate")
            .await
            .unwrap();
        restore(&again).await;
        // The ended run stays in the store, not in the new edge's memory: as it
        // ended, its card read where a list reads it.
        assert!(again.runs.get("dev", &ended.id).is_none());
        let id = ended.id.clone();
        let back = again
            .db
            .run(move |s| s.run_listed(&id))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(back.state, "failed");
        let card: Value = serde_json::from_str(back.card.as_deref().unwrap()).unwrap();
        assert_eq!(card, ended.json());
        let resumed = again.runs.get("dev", &going.id).unwrap();
        // It goes on (its runner can't open nope, so it fails), and says it resumed.
        assert!(resumed.ended(Duration::from_secs(20)).await);
        let (events, _) = resumed.events_after(None, Duration::ZERO).await;
        let kinds: Vec<&str> = events.iter().filter_map(|e| e["kind"].as_str()).collect();
        assert_eq!(&kinds[..2], ["model", "resumed"]);
        assert_eq!(kinds.last(), Some(&"ended"));
        // The killed principal's run doesn't go on: it stops, as its runs at work do.
        let stopped = again.runs.get(SP, &embedded.id).unwrap();
        assert!(stopped.ended(Duration::from_secs(20)).await);
        assert_eq!(stopped.state(), State::Stopped);
        assert_eq!(stopped.stop_asked_by().as_deref(), Some("a kill"));
    }

    /// A runner's save that a stop cut off in the middle
    /// (its write held up, as by a CLI's write lock) commits before the run's end is kept, never
    /// after: the store keeps the run stopped, and the next start doesn't resume it.
    #[tokio::test]
    async fn a_save_cut_off_by_a_stop_never_outlives_the_run_s_end() {
        let (_dir, state) = state_with(None).await;
        let run = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
        run.set_state(State::Running);
        run.event("model", "Hello.", json!({}));
        keep(&state, &run);
        // The run's row's state in the store, and its conversation.
        let stored = || {
            let (db, id) = (state.db.clone(), run.id.clone());
            async move {
                let kept = db.run(|s| s.kept_runs(KEEP_RUNS)).await.unwrap();
                let row = kept.into_iter().find(|r| r.row.id == id).map(|r| r.row);
                let saved = db.run(move |s| s.conversation(&id)).await.unwrap();
                (row.map(|r| r.state), saved)
            }
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while stored().await.0.as_deref() != Some("running") || run.inner().kept < 1 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "{:?}",
                stored().await
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // The runner saves; its write is held up after its snapshot, the run running.
        let (reached, held) = tokio::sync::oneshot::channel();
        let (go, gone) = std::sync::mpsc::channel::<()>();
        // Dropped once the save has committed.
        let (written, saved) = tokio::sync::oneshot::channel::<()>();
        *run.stall.lock().unwrap() = Some(Box::new(move || {
            let _ = reached.send(());
            let _ = gone.recv_timeout(Duration::from_secs(20));
            written
        }));
        let saving = {
            let (state, run) = (state.clone(), run.clone());
            tokio::spawn(async move { save(&state, &run, b"{}".to_vec()).await })
        };
        held.await.unwrap();
        // A stop ends the driver, dropping it mid-save; the save's blocking write goes on.
        saving.abort();
        assert!(run.stop("dev"));
        {
            let mut inner = run.inner();
            inner.state = State::Stopped;
            inner.ended_at = Some(salsa_control::store::now());
        }
        run.event("ended", "Stopped by you", json!({"state": "stopped"}));
        // `keep` writes the end, or waits for the save's turn to write.
        let next = run.row().3.next;
        while run.inner().kept < next && Arc::strong_count(&run.writes) < 3 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "keep neither wrote nor waited"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // The save's write commits now, late.
        go.send(()).unwrap();
        assert!(saved.await.is_err());
        while run.inner().kept < next {
            assert!(
                tokio::time::Instant::now() < deadline,
                "{:?}",
                stored().await
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // The end was written last: the run is stopped, and its conversation gone with it.
        assert_eq!(stored().await, (Some("stopped".into()), None));

        // The next start leaves it stopped.
        let mut again = state.clone();
        again.runs = Arc::new(Runs::new(None, Spawner::InProcess));
        restore(&again).await;
        // It isn't resumed (an ended run stays in the store alone), and the store
        // keeps it as it ended.
        assert!(again.runs.get("dev", &run.id).is_none());
        let id = run.id.clone();
        let back = again
            .db
            .run(move |s| s.kept_run(&id))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(back.row.state, "stopped");
        let kinds: Vec<String> = back
            .events
            .iter()
            .filter_map(|(_, e)| serde_json::from_str::<Value>(e).ok())
            .filter_map(|e| e["kind"].as_str().map(str::to_owned))
            .collect();
        assert_eq!(kinds, ["model", "ended"]);
    }

    /// Tidying ended runs leaves a run that waits for a confirmation its conversation, with what
    /// says that its call never ran: a restart finds both. An ended run's, as a node of an older
    /// version beside this one leaves it, goes.
    #[tokio::test]
    async fn tidying_ended_runs_leaves_a_waiting_one_what_a_restart_reads() {
        let (_dir, state) = state_with(None).await;
        let kept = json!({"messages": [], crate::runner::HELD: ["toolu_9"]});
        let kept = serde_json::to_vec(&kept).unwrap();
        let waits = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
        waits.set_state(State::Waiting);
        waits.write(&state.db, Some(kept.clone())).await.unwrap();
        // The older version's end left the conversation: written here while the run goes, its
        // state set after.
        let ended = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
        ended.set_state(State::Running);
        ended.write(&state.db, Some(kept.clone())).await.unwrap();
        let older = format!("UPDATE runs SET state = 'done' WHERE id = '{}'", ended.id);
        let wrote = state.db.run(move |s| s.execute_batch(&older)).await;
        wrote.unwrap();

        let stop = CancellationToken::new();
        crate::tidy_runs(&state.db, &stop).await.unwrap();
        let read = |id: &str| {
            let (db, id) = (state.db.clone(), id.to_owned());
            async move { db.run(move |s| s.conversation(&id)).await.unwrap() }
        };
        assert_eq!(read(&ended.id).await, None);
        assert_eq!(read(&waits.id).await, Some(kept.clone()));
        assert_eq!(load(&state, &waits).await.ok(), Some(kept));
        let going = state.db.run(|s| s.going_runs()).await.unwrap();
        assert_eq!(going.len(), 1);
        assert!(held(&state, &going[0]).await, "its call never ran");
    }

    /// A run's end that the store refused is written again by itself: an ended run changes no
    /// more, and its row would say it goes on until the edge stops, or for good if it dies.
    #[tokio::test]
    async fn an_ended_run_s_refused_write_is_tried_again() {
        let (_dir, state) = state_with(None).await;
        let run = state
            .runs
            .started_for_test(&state, "dev", spec("dev-ssh", 1000), State::Running)
            .await;
        let batch = |sql: &'static str| {
            let db = state.db.clone();
            async move { db.run(move |s| s.execute_batch(sql)).await.unwrap() }
        };
        // The store refuses the run's writes while its table is away.
        batch("ALTER TABLE runs RENAME TO runs_away").await;
        run.end_for_test();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(run.unwritten(), "the write was refused");
        batch("ALTER TABLE runs_away RENAME TO runs").await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let id = run.id.clone();
            let kept = state.db.run(move |s| s.kept_run(&id)).await.unwrap();
            if kept.is_some_and(|k| k.row.state == "done") {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the run's end was never kept"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!run.unwritten());
    }

    /// An agent run's runner survives an edge restart: a new edge adopts the runner a dead one
    /// kept, and drives its run on it: no `Start`, no `resumed` event. It says `Again` first, drops
    /// what the runner sent before its answer (a call the dead edge may have run is never run
    /// again), and answers the request the runner sends after it.
    #[tokio::test]
    async fn a_run_goes_on_on_its_adopted_runner_without_starting_again() {
        let (_dir, state) = state_with(None).await;
        let run = state
            .runs
            .started_for_test(&state, "dev", spec("nope", 1000), State::Running)
            .await;
        let id = run.id.clone();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let read = id.clone();
            let kept = state.db.run(move |s| s.kept_run(&read)).await.unwrap();
            if kept.is_some_and(|k| k.row.state == "running") {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "the run isn't kept");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // The next edge: the runner a dead one kept, then the runs read from the store.
        let mut again = state.clone();
        again.runs = Arc::new(Runs::new(None, Spawner::InProcess));
        let (ours, runner) = IpcSocket::pair().unwrap();
        let runner = IpcSocket::from_owned(runner).unwrap();
        again.runs.adopt(id.clone(), ours);
        restore(&again).await;
        let going = again.runs.get("dev", &id).expect("the run goes on");
        assert!(again.runs.adopted.lock().unwrap().is_empty());
        let next = || tokio::time::timeout(Duration::from_secs(20), runner.recv::<ToRunner>());
        assert_eq!(next().await.unwrap().unwrap(), Some(ToRunner::Again));
        // A call the runner sent before it read `Again`: the dead edge's to answer.
        let call = FromRunner::Part {
            id: 7,
            head: Some(Head::Call {
                tool: "session_open".into(),
            }),
            data: br#"{"target":"nope"}"#.to_vec(),
            last: true,
        };
        runner.send(&call).await.unwrap();
        runner.send(&FromRunner::Again).await.unwrap();
        let hear = FromRunner::Part {
            id: 8,
            head: Some(Head::Hear { wait: false }),
            data: Vec::new(),
            last: true,
        };
        runner.send(&hear).await.unwrap();
        match next().await.unwrap().unwrap() {
            Some(ToRunner::Part { id: 8, data, last }) => {
                assert!(last);
                let heard: Value = serde_json::from_slice(&data).unwrap();
                assert_eq!(heard, json!({"messages": []}));
            }
            other => panic!("want the answer to the hear alone: {other:?}"),
        }
        assert_eq!(going.state(), State::Running);
        runner
            .send(&FromRunner::Finished {
                outcome: Outcome::Done,
                text: "Done.".into(),
            })
            .await
            .unwrap();
        assert!(going.ended(Duration::from_secs(20)).await);
        assert_eq!(going.state(), State::Done);
        let (events, _) = going.events_after(None, Duration::ZERO).await;
        let kinds: Vec<&str> = events.iter().filter_map(|e| e["kind"].as_str()).collect();
        assert_eq!(
            kinds,
            ["started", "ended"],
            "nothing started again: {events:?}"
        );
    }

    /// A run of the dev user's on dev-ssh, kept in its wait (checks every minute, for an hour),
    /// and read back by a new edge's runs: the run as it sleeps again there, and that edge.
    async fn restored_in_its_wait(state: &AppState) -> (AppState, Arc<Run>) {
        let (again, mut runs) = restored_in_their_waits(state, &["dev"]).await;
        (again, runs.remove(0))
    }

    /// [`restored_in_its_wait`], a run of each of `owners`' (`dev`, or a service principal's: an
    /// embedder's run), all read back by one new edge's runs.
    async fn restored_in_their_waits(
        state: &AppState,
        owners: &[&str],
    ) -> (AppState, Vec<Arc<Run>>) {
        let mut kept = Vec::new();
        for owner in owners {
            kept.push(kept_in_its_wait(state, owner).await);
        }
        // The next start: the runs go back to their waits.
        let mut again = state.clone();
        again.runs = Arc::new(Runs::new(None, Spawner::InProcess));
        restore(&again).await;
        let resumed: Vec<_> = kept
            .iter()
            .map(|run| again.runs.get(&run.owner, &run.id).unwrap())
            .collect();
        for run in &resumed {
            assert_eq!(run.state(), State::Sleeping, "{}", run.json());
        }
        (again, resumed)
    }

    /// A run of `owner`'s on dev-ssh, kept in its wait, its driver gone as at a stop.
    async fn kept_in_its_wait(state: &AppState, owner: &str) -> Arc<Run> {
        let run = state.runs.keep_for_test(owner, spec("dev-ssh", 1000));
        run.set_state(State::Running);
        let args = json!({"what": "the file", "check_every": 60, "until": 3600, "command": "test -e /tmp/x"});
        let waiting = {
            let (state, run, data) = (
                state.clone(),
                run.clone(),
                serde_json::to_vec(&args).unwrap(),
            );
            tokio::spawn(async move { wait(&state, &run, &data).await })
        };
        for _ in 0..500 {
            if run.state() == State::Sleeping && run.json()["wait"]["checks"] == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(run.json()["wait"]["checks"], 1, "{}", run.json());
        // The conversation as the runner saved it: its last answer the wait, called alone.
        let conversation = json!({"messages": [
            {"role": "user", "content": [{"type": "text", "text": "Print salsa"}]},
            {"role": "assistant", "content": [
                {"type": "tool_use", "id": "w1", "name": "wait_for", "input": args},
            ]},
        ]});
        save(state, &run, serde_json::to_vec(&conversation).unwrap())
            .await
            .unwrap();
        waiting.abort();
        run
    }

    /// A page as a browser shows it: what it is `now` shows once it is loaded again, after
    /// `loading` looks.
    #[derive(Default)]
    struct Page {
        now: &'static str,
        shown: &'static str,
        loading: u32,
        gone: bool,
        /// What was done, in order: `look`, `press`, `keep FIRST`.
        done: Vec<String>,
    }

    impl Eyes for Page {
        async fn look(&mut self, _: &Wait, press: bool) -> Result<Look, End> {
            self.done.push(if press { "press" } else { "look" }.into());
            if self.gone {
                return Ok(Look {
                    failed: Some("target_unreachable: down".into()),
                    ..Look::default()
                });
            }
            if press {
                self.shown = self.now;
            }
            let loading = press && self.loading > 0;
            self.loading -= u32::from(loading);
            let screen = if loading { "loading" } else { self.shown };
            Ok(Look {
                screen: Some(screen.into()),
                ..Look::default()
            })
        }

        async fn keep(&mut self, wait: &Wait) {
            let first = wait.first.as_deref().unwrap_or("none");
            self.done.push(format!("keep {first}"));
        }
    }

    /// A desktop's wait that presses F5, as made, or kept with its `first` look.
    fn reloading(first: Option<&str>) -> Wait {
        Wait {
            what: "the approval".into(),
            target: None,
            command: None,
            region: None,
            press: Some("F5".into()),
            every_s: 60,
            started: 0,
            deadline: 3600,
            next: 0,
            checks: 0,
            turn_waited_s: None,
            last: None,
            failed: 0,
            failure: None,
            failing: None,
            calm: 0,
            first: first.map(str::to_owned),
            answer: None,
        }
    }

    /// Whether a check of `wait` on `page` sees a change, as [`wait`] tells it.
    async fn sees_a_change(wait: &mut Wait, page: &mut Page) -> bool {
        let look = look_with_keys(wait, page).await.unwrap_or_default();
        look.screen.is_some() && look.screen != wait.first
    }

    /// What came after the model's page was loaded and before the first check wakes the agent: the
    /// first look is the page as the model left it, kept before any key is pressed.
    #[tokio::test(start_paused = true)]
    async fn a_change_before_a_reloading_wait_s_first_check_wakes_it() {
        let mut page = Page {
            now: "approved",
            shown: "waiting",
            ..Page::default()
        };
        let mut wait = reloading(None);
        assert!(sees_a_change(&mut wait, &mut page).await);
        assert_eq!(page.done, ["look", "keep waiting", "press", "look"]);
        // Restored after a restart, its first look not kept yet: the same.
        let mut page = Page {
            now: "approved",
            shown: "waiting",
            gone: true,
            ..Page::default()
        };
        let mut wait = reloading(None);
        assert!(!sees_a_change(&mut wait, &mut page).await);
        assert_eq!(page.done, ["look"], "no key on a desktop that isn't seen");
        page.gone = false;
        assert!(sees_a_change(&mut wait, &mut page).await);
    }

    /// Checks of a page that is the same see no change, one still loading included, and a wait
    /// restored with its first look goes on from it.
    #[tokio::test(start_paused = true)]
    async fn a_reloading_wait_sees_a_change_and_no_page_still_loading() {
        let mut page = Page {
            now: "waiting",
            shown: "waiting",
            loading: 1,
            ..Page::default()
        };
        let mut wait = reloading(None);
        assert!(!sees_a_change(&mut wait, &mut page).await);
        assert!(!sees_a_change(&mut wait, &mut page).await);
        assert_eq!(
            page.done,
            ["look", "keep waiting", "press", "look", "press"]
        );
        page.now = "approved";
        // As kept, after a restart: compared with the first look it had.
        let mut kept = reloading(wait.first.as_deref());
        page.done.clear();
        assert!(sees_a_change(&mut kept, &mut page).await);
        assert_eq!(page.done, ["press", "look"]);
    }

    /// A run's driver reaches a tool call through
    /// async fns that each hold the one below (its runner's answers, its wait, the wait's check
    /// and look, the call), and a debug build gives the frame that polls each a slot for every
    /// future it awaits. With every tool's future in theirs (44 KiB a call), a run restored in its
    /// wait overflowed a tokio worker's 2 MiB stack at its first check, and took the edge down at
    /// each start. A call is on the heap ([`tools::call`]): each of these stays a few KiB.
    #[tokio::test]
    async fn a_run_s_driver_holds_no_tool_call_on_its_stack() {
        use std::mem::size_of_val;
        let (_dir, state) = state_with(None).await;
        let run = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
        let wait_for = Wait {
            region: None,
            press: None,
            what: "the file".into(),
            target: None,
            command: Some("test -e /tmp/x".into()),
            every_s: 60,
            started: 0,
            deadline: 3600,
            next: 0,
            checks: 0,
            turn_waited_s: None,
            last: None,
            failed: 0,
            failure: None,
            failing: None,
            calm: 0,
            first: None,
            answer: None,
        };
        let mut held = None;
        let (s, r) = (&state, &run);
        let sizes = [
            (
                "drive",
                size_of_val(&drive(s.clone(), r.clone(), Runner::Resumed)),
            ),
            ("conduct", size_of_val(&conduct(s, r, Runner::Resumed))),
            ("wait", size_of_val(&wait(s, r, b"{}"))),
            ("check", size_of_val(&check(s, r, &wait_for, &mut held))),
            (
                "look_on",
                size_of_val(&look_on(s, r, &wait_for, "sh-1", false)),
            ),
            ("quiet", size_of_val(&quiet(s, r, "shell_run", json!({})))),
            ("call", size_of_val(&call(s, r, "shell_run", b"{}"))),
        ];
        for (name, size) in sizes {
            assert!(size <= 16 * 1024, "{name}'s future is {size} bytes");
        }
    }

    /// A run restored in its wait goes back to sleep holding
    /// no session: its runner opens none until the wait ends, so no `session` event comes after
    /// the `sleeping` one (the panel offered Pause, Take over and Watch for a session gone).
    #[tokio::test]
    async fn a_run_restored_in_its_wait_sleeps_with_no_session() {
        let (_dir, state) = state_with(None).await;
        let (_again, resumed) = restored_in_its_wait(&state).await;
        assert_eq!(resumed.json()["session"], Value::Null);
        // The person wakes it.
        assert!(resumed.wake());
        // Woken, its runner opens the session (dev-ssh can't), and the run goes on to its end.
        assert!(resumed.ended(Duration::from_secs(20)).await);
        let (events, _) = resumed.events_after(None, Duration::ZERO).await;
        let kinds: Vec<&str> = events.iter().filter_map(|e| e["kind"].as_str()).collect();
        let at = kinds.iter().position(|k| *k == "resumed").unwrap();
        assert_eq!(
            &kinds[at..at + 3],
            ["resumed", "woke", "action"],
            "{kinds:?}"
        );
    }

    /// A run goes on while its person may use its provider and its target,
    /// as their roles are now: one that loses a role ends `failed` at its next provider request
    /// or tool call, saying which it may no longer use. The dev user's runs may use every one.
    #[tokio::test]
    async fn a_run_goes_on_only_while_its_person_may_use_what_it_works_with() {
        use crate::app_api::tests::{login_state, signed_in};
        let (state, _root, _sp) = login_state().await;
        let (_cookie, alice) = signed_in(&state, "alice", &["ops", "lab"]).await;
        let settings = Settings {
            kind: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            base_url: "http://127.0.0.1:9".into(),
            roles: vec!["lab".into()],
            run_tokens: 1000,
            ca_certificates: String::new(),
        };
        state
            .db
            .run(move |s| {
                s.put_provider("claude", &settings, true, &Precondition::Absent, "dev", 1)
            })
            .await
            .unwrap()
            .unwrap();
        // dev-ssh is ops's; the provider lab's.
        let run = state.runs.keep_for_test(&alice, spec("dev-ssh", 1000));
        let dev = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
        assert_eq!(may_go_on(&state, &run).await, Ok(()));
        let roles = |grant: &'static [&'static str], revoke: &'static [&'static str]| {
            let db = state.db.clone();
            async move {
                db.run(move |s| {
                    let email = "alice@example.test";
                    let of = |r: &[&str]| r.iter().map(|r| (*r).to_owned()).collect::<Vec<_>>();
                    s.grant_roles(email, &of(grant), 2)?;
                    s.revoke_roles(email, &of(revoke), 2)
                })
                .await
                .unwrap();
            }
        };
        let lost = |what: &str| {
            Err((
                State::Failed,
                format!(
                    "The run's person may no longer use {what}: their roles, or its roles, \
                     changed since the run started."
                ),
            ))
        };
        roles(&[], &["lab"]).await;
        assert_eq!(may_go_on(&state, &run).await, lost("the provider claude"));
        roles(&["lab"], &["ops"]).await;
        assert_eq!(may_go_on(&state, &run).await, lost("the target dev-ssh"));
        roles(&[], &["lab"]).await;
        assert_eq!(
            may_go_on(&state, &run).await,
            lost("the provider claude and the target dev-ssh")
        );
        assert_eq!(may_go_on(&state, &dev).await, Ok(()));
        // Its next provider request and its next tool call end it, before either is made.
        let asked = ask(&state, &run, "/v1/messages", Vec::new(), b"{}".to_vec()).await;
        assert_eq!(
            asked.map(|_| ()),
            lost("the provider claude and the target dev-ssh")
        );
        let called = call(&state, &run, "shell_run", br#"{"cmd": "true"}"#).await;
        assert_eq!(
            called.map(|_| ()),
            lost("the provider claude and the target dev-ssh")
        );
        // Given back, it goes on.
        roles(&["ops", "lab"], &[]).await;
        assert_eq!(may_go_on(&state, &run).await, Ok(()));

        // Its rights aren't read again while the store's
        // count of changes to who may use what, as the node read it within a second, is the one
        // they held at. Here the count's trigger on the grants is dropped, so that a revoke goes
        // uncounted and shows what is read.
        let (changes, _) = crate::access::seen(&state).unwrap();
        assert_eq!(run.inner().rights, Some(changes));
        state
            .db
            .run(|s| s.execute_batch("DROP TRIGGER access_changes_role_grants_delete"))
            .await
            .unwrap();
        roles(&[], &["lab"]).await;
        assert_eq!(rights(&state, &run).await, Ok(()));
        // The node's sweep reads the count each second: the same, and the rights still stand.
        crate::access::saw(&state, changes, tokio::time::Instant::now());
        assert_eq!(rights(&state, &run).await, Ok(()));
        // Not read within the second, they are read again.
        crate::access::forget_seen(&state);
        assert_eq!(rights(&state, &run).await, lost("the provider claude"));
        roles(&["lab"], &[]).await;
        assert_eq!(rights(&state, &run).await, Ok(()));
        // A counted change (bob's grant), seen by the node, and they are read again.
        roles(&[], &["lab"]).await;
        state
            .db
            .run(|s| s.grant_roles("bob@example.test", &["ops".to_owned()], 3))
            .await
            .unwrap();
        let (changes, _) = crate::access::seen(&state).unwrap();
        let moved = state.db.run(|s| s.access_changes()).await.unwrap();
        assert!(moved > changes);
        crate::access::saw(&state, moved, tokio::time::Instant::now());
        assert_eq!(rights(&state, &run).await, lost("the provider claude"));
    }

    /// A kill of a run's principal ends it at once, wherever it is: here
    /// in its wait, whose next check is a minute away, with no check (no `woke`, no `action`).
    #[tokio::test]
    async fn a_killed_run_ends_at_once_wherever_it_is() {
        let (_dir, state) = state_with(None).await;
        let (again, resumed) = restored_in_its_wait(&state).await;
        let began = tokio::time::Instant::now();
        crate::kills::kill_as(&again, resumed.principal.id(), "dev", "gate")
            .await
            .unwrap();
        assert!(resumed.ended(Duration::from_secs(20)).await);
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "{:?}",
            began.elapsed()
        );
        assert_eq!(resumed.state(), State::Killed);
        let (events, _) = resumed.events_after(None, Duration::ZERO).await;
        let kinds: Vec<&str> = events.iter().filter_map(|e| e["kind"].as_str()).collect();
        let at = kinds.iter().position(|k| *k == "resumed").unwrap();
        assert_eq!(&kinds[at..], ["resumed", "ended"], "{kinds:?}");
        let text = events.last().unwrap()["text"].as_str().unwrap().to_owned();
        assert!(
            text.contains("was killed") && text.contains("(gate)"),
            "{text}"
        );
    }

    /// An admin's kill of one of an embedder's runs (its
    /// `ru-…/for:sp-…`) ends that run alone, at once: the principal's other run sleeps on, and
    /// the principal isn't killed.
    #[tokio::test]
    async fn a_kill_of_one_embedder_run_ends_that_run_alone() {
        let (_dir, state) = state_with(None).await;
        // The embedder's principal, which may use dev-ssh (its role ops), as its runs check.
        let sp = state
            .db
            .run(|s| {
                let jwk = salsa_control::oauth::client::ClientKey::from_pkcs8(
                    &salsa_control::oauth::client::ClientKey::generate_pkcs8(),
                )
                .unwrap()
                .jwk()
                .clone();
                s.execute_batch(
                    "INSERT INTO target_roles (target, role) VALUES ('dev-ssh', 'ops')",
                )?;
                Ok(s.add_principal("portal", &jwk, &["ops".to_owned()], 1)?)
            })
            .await
            .unwrap();
        let (again, runs) = restored_in_their_waits(&state, &[&sp, &sp]).await;
        let (killed, other) = (&runs[0], &runs[1]);
        assert_eq!(killed.principal.id(), format!("{}/for:{sp}", killed.id));
        crate::kills::kill_as(&again, killed.principal.id(), "u-admin", "looping")
            .await
            .unwrap();
        assert!(killed.ended(Duration::from_secs(20)).await);
        assert_eq!(killed.state(), State::Killed);
        assert!(again.kills.in_force(&sp).is_none());
        assert!(again.kills.in_force(other.principal.id()).is_none());
        // The other goes on: still in its wait, not asked to stop, and it ends only when woken.
        assert!(!other.ended(Duration::from_millis(500)).await);
        assert_eq!(other.state(), State::Sleeping, "{}", other.json());
        assert_eq!(other.stop_asked_by(), None);
        assert!(other.wake());
        assert!(other.ended(Duration::from_secs(20)).await);
        assert_ne!(other.state(), State::Killed);
    }

    /// A run the store kept waiting for its person, going on after
    /// a restart, says what it waits for again: its runner starts from the model's last answer.
    /// The person has that notification already, so nothing is sent for it; what comes after
    /// they answered, or is another need, is sent. Counted at the push service: every message
    /// of a run is sent before its end's.
    #[tokio::test]
    async fn a_resumed_run_doesn_t_notify_again_of_what_it_waited_for() {
        use std::sync::atomic::AtomicU16;
        let dir = tempfile::tempdir().unwrap();
        let mut state = crate::lease::tests::dev_state(dir.path()).await;
        let status = Arc::new(AtomicU16::new(201));
        let (_egress, mut got) = crate::notify::tests::subscribed(&mut state, status).await;
        type Event = (&'static str, &'static str, Value);
        // The run's next event, as the edge writes it: a runner's `Hear` that waits makes the
        // run `asking` (once: a run that asks already says nothing), and a message is the
        // person's.
        async fn say(state: &AppState, run: &Arc<Run>, (kind, text, detail): Event) {
            match kind {
                "asking" => {
                    let asks = run.clone();
                    tokio::spawn(async move { hear(&asks, true).await });
                    for _ in 0..500 {
                        if run.state() == State::Asking {
                            return;
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    panic!("the run doesn't ask: {}", run.json());
                }
                "message" => drop(message(state, run, text, None, None).unwrap()),
                _ => drop(run.event(kind, text, detail)),
            }
        }
        // How many messages the run's person is sent after a restart: the run said `before`,
        // was kept, is read back and resumed as at a start, and then says `after` and ends.
        async fn sent(
            state: &AppState,
            got: &mut tokio::sync::mpsc::UnboundedReceiver<String>,
            before: Vec<Event>,
            after: Vec<Event>,
        ) -> usize {
            let run = state.runs.keep_for_test("dev", spec("dev-ssh", 1000));
            run.set_state(State::Running);
            for event in before {
                say(state, &run, event).await;
            }
            let (row, events, _, _) = run.row();
            let kept = Run::from_kept(salsa_control::runs::KeptRun { row, events }).unwrap();
            let kept = Arc::new(kept);
            let following = resume(state, &kept, false);
            for event in after {
                say(state, &kept, event).await;
            }
            kept.event("ended", "Done.", json!({"state": "done"}));
            tokio::time::timeout(Duration::from_secs(20), following)
                .await
                .expect("the follower ends with the run")
                .unwrap();
            let mut count = 0;
            while got.try_recv().is_ok() {
                count += 1;
            }
            count
        }
        let asking = || ("asking", "", json!({}));
        let held = |id: &str| {
            (
                "confirmation",
                "shell_run: rm x on prod",
                json!({"approval": id}),
            )
        };
        let asks = |reason: &str| {
            let request = json!({"kind": "login", "reason": reason});
            (
                "lease",
                "Paused: the agent asks for a person.",
                json!({"state": "paused", "request": request, "handle": "sh-1", "target": "dev-ssh"}),
            )
        };
        let session = || ("session", "", json!({"handle": "sh-2"}));

        // Nothing waited: what the resumed run needs is news, and so is its end.
        assert_eq!(
            sent(&state, &mut got, vec![], vec![session(), asking()]).await,
            2
        );
        // It waited for a reply, and waits again: its end alone. As the edge writes it: the
        // resumed runner's `Hear` makes the run `asking` again.
        assert_eq!(
            sent(&state, &mut got, vec![asking()], vec![session(), asking()]).await,
            1
        );
        // The reply, and another question: news.
        assert_eq!(
            sent(
                &state,
                &mut got,
                vec![asking()],
                vec![asking(), ("message", "blue", json!({})), asking()]
            )
            .await,
            2
        );
        // A held call, held again under a new approval; and another call held in its place.
        assert_eq!(
            sent(
                &state,
                &mut got,
                vec![held("ap-1")],
                vec![session(), held("ap-2")]
            )
            .await,
            1
        );
        let other = (
            "confirmation",
            "shell_run: rm y on prod",
            json!({"approval": "ap-2"}),
        );
        assert_eq!(
            sent(&state, &mut got, vec![held("ap-1")], vec![other]).await,
            2
        );
        // A request for a person, asked again in other words; and again once it was answered.
        assert_eq!(
            sent(
                &state,
                &mut got,
                vec![asks("Sign in")],
                vec![session(), asks("Sign in, please")]
            )
            .await,
            1
        );
        let handed_back = ("lease", "", json!({"state": "agent", "request": null}));
        assert_eq!(
            sent(
                &state,
                &mut got,
                vec![asks("Sign in")],
                vec![asks("Sign in"), handed_back, asks("Sign in")]
            )
            .await,
            2
        );
        // All three at once (a run asks for a person while its question waits), each said again.
        assert_eq!(
            sent(
                &state,
                &mut got,
                vec![asking(), held("ap-1"), asks("Sign in")],
                vec![asks("Sign in"), held("ap-2"), asking()]
            )
            .await,
            1
        );
    }
}
