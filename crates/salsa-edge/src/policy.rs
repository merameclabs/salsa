//! Decisions at the edge: every agent call that acts on a target
//! is of one action class ([`Action`]), decided by the policy in force over the agent, the target
//! and the call.
//!
//! - **One store call per decision** ([`salsa_control::Store::decision_facts`]): the newest policy version and its
//!   hash, the target's tags, and the agent's names. A policy set with `salsa policy set`, or a tag
//!   added, applies to the next decision, with no restart.
//! - **The parse is lazy:** the first decision parses the schema and the policy, never the start
//!   (Cedar costs the edge about 4 MB). The edge keeps the parsed version it last saw, and
//!   parses again when the newest version changes.
//! - **Fail closed:** a stored version that doesn't parse or validate denies every decision, and is
//!   logged once (`policy unusable`).
//! - **Every decision is audited** (`policy.decided`), through the audit queue, with the hash of
//!   the policy that made it. No entry holds a command, a path or a justification.
//!
//! The caps (a connector token's tools, `sudo_secret_ref` from a hosted principal) stay fixed
//! checks before the decision: a policy adds limits, never lifts them.
//!
//! **`require_observer`:** a decision whose determining permits include one annotated
//! `@require_observer` lets a call on a session go only while a person watches that session in a
//! visible tab ([`crate::lease::Lease::observed`]); otherwise it is `observer_required`, audited
//! `unobserved`, before any hold asks anyone. It is checked at each call, a held call's retries
//! too. `session.open` has no session yet for anyone to watch, so it asks for no one.
//!
//! **An approver** (approver role): a hold by a permit annotated `@hold("approver")` waits for an
//! approver who isn't the user the agent acts for ([`decider`]), not for that user; so does every
//! hold of a service principal's, which acts for no one. `--dev` has no other person, so its
//! agents' holds for an approver are `no_approver`.
//!
//! **`model_safety`** is a fixed rule beside the policy: an act that
//! carries a model's safety checks is held for confirmation whatever the policy allows. It only
//! adds a hold: a deny stays a deny, and a policy's hold keeps its policies, `model_safety` last.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use salsa_control::Principal;
use salsa_control::audit::Event;
use salsa_control::policy::{self, Action, Facts, Policy, Verdict};

use crate::AppState;
use crate::api::{ApiError, Code};

/// The policy the edge last parsed.
#[derive(Clone)]
struct Parsed {
    version: i64,
    sha256: String,
    /// The policy, or why it can't be used.
    policy: Result<Arc<Policy>, String>,
}

/// The stack a policy is parsed on. Cedar's parser recurses deeply: on the caller's thread (a
/// runtime worker's 2 MiB, under the futures it is polling) a debug build overflowed it.
const PARSE_STACK: usize = 16 * 1024 * 1024;

/// Runs `parse` on a thread of its own with [`PARSE_STACK`], and waits for it: a parse happens
/// once per policy version, and takes milliseconds.
pub(crate) fn on_parse_stack<T: Send>(parse: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| {
        let parsing = std::thread::Builder::new()
            .name("policy-parse".into())
            .stack_size(PARSE_STACK)
            .spawn_scoped(s, parse)
            .expect("a thread for the policy's parse");
        parsing
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// The edge's policy cache.
#[derive(Default)]
pub(crate) struct Policies {
    parsed: Mutex<Option<Parsed>>,
    /// The versions whose `policy unusable` has been logged.
    unusable: Mutex<HashSet<(i64, String)>>,
}

impl std::fmt::Debug for Policies {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Policies").finish_non_exhaustive()
    }
}

impl Policies {
    /// The policy the cache holds, whose text a decision needn't read.
    fn known(&self) -> Option<Parsed> {
        lock(&self.parsed).clone()
    }

    /// The parsed policy in force, by the facts' version: `known` when it is that one, or what a
    /// decision racing this one parsed, else parsed now, from the text the facts then have.
    fn policy(&self, known: Option<Parsed>, facts: &Facts) -> Result<Arc<Policy>, String> {
        let current = |p: &Parsed| p.version == facts.version && p.sha256 == facts.sha256;
        if let Some(p) = known.filter(current) {
            return p.policy;
        }
        // Held while parsing, so that decisions racing this one reuse its parse.
        let mut parsed = lock(&self.parsed);
        if let Some(p) = parsed.as_ref().filter(|p| current(p)) {
            return p.policy.clone();
        }
        let policy = match (facts.version, &facts.text) {
            (0, _) => Ok(Arc::new(on_parse_stack(Policy::built_in))),
            (_, Some(text)) => on_parse_stack(|| Policy::parse(text.as_bytes()))
                .map(Arc::new)
                .map_err(|problems| problems.join("; ")),
            (_, None) => Err("its text wasn't read".into()),
        };
        match &policy {
            Ok(_) => tracing::info!(
                version = facts.version,
                sha256 = %facts.sha256,
                "policy loaded"
            ),
            Err(error) => {
                if lock(&self.unusable).insert((facts.version, facts.sha256.clone())) {
                    tracing::error!(
                        version = facts.version,
                        sha256 = %facts.sha256,
                        error = %error,
                        "policy unusable"
                    );
                }
            }
        }
        *parsed = Some(Parsed {
            version: facts.version,
            sha256: facts.sha256.clone(),
            policy: policy.clone(),
        });
        policy
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a call asks to do, for its decision and its approval.
#[derive(Debug, Clone)]
pub(crate) struct Asked {
    pub(crate) action: Action,
    pub(crate) target: String,
    /// The session's handle; `None` for `session.open`.
    pub(crate) handle: Option<String>,
    pub(crate) call: policy::Call,
    /// What a `shell_run` sets besides its command; empty for every other call.
    pub(crate) setup: Setup,
    /// Whether a `shell.write` writes input (characters or EOF), not only a signal.
    pub(crate) input: bool,
    /// A `shell.write`'s job.
    pub(crate) job: Option<String>,
    /// The SHA-256 of the canonical arguments, in hex: the execute-once one.
    pub(crate) args: String,
    /// The agent's own words: untrusted text.
    pub(crate) justification: Option<String>,
    /// The tool (MCP) or the route's tool name (REST), and the call's run: what an approval
    /// binds, with the principal, the handle and `args`.
    pub(crate) tool: &'static str,
    pub(crate) run: String,
    /// An act's `model_safety` items: untrusted text.
    pub(crate) safety: Option<Vec<crate::desktop::SafetyCheck>>,
    /// An act's targets in screen pixels (its plan's), which [`Asked::bound`] binds whatever
    /// the summary's length; empty for every other call.
    pub(crate) targets: Vec<(u16, u16)>,
    /// The session's lease, which says whether a person watches it (require_observer); `None`
    /// for `session.open`.
    pub(crate) lease: Option<std::sync::Arc<crate::lease::Lease>>,
}

/// The id `model_safety`'s holds go by, in MESSAGE's IDS and in `policies`.
pub(crate) const MODEL_SAFETY: &str = "model_safety";

impl Asked {
    /// A `session_open` (REST's `POST /sessions`) on `target`, in `run`.
    pub(crate) fn open(target: &str, args: String, run: &str) -> Self {
        Self {
            action: Action::SessionOpen,
            target: target.to_owned(),
            handle: None,
            call: policy::Call::default(),
            setup: Setup::default(),
            input: false,
            job: None,
            args,
            justification: None,
            tool: "session_open",
            run: run.to_owned(),
            safety: None,
            targets: Vec::new(),
            lease: None,
        }
    }

    /// A call by `tool` on `agent`'s session; [`Asked::run`], [`Asked::write`] or [`Asked::file`]
    /// says what it does.
    pub(crate) fn new(tool: &'static str, agent: &crate::agent::Agent, args: String) -> Self {
        Self {
            handle: Some(agent.handle.clone()),
            tool,
            run: agent.run.clone(),
            lease: Some(agent.lease.clone()),
            ..Self::open(&agent.target, args, "")
        }
    }

    /// `shell_run`: `shell.run`, or `secret.sudo` with `sudo`.
    pub(crate) fn run(mut self, run: &crate::api::Run) -> Self {
        self.justification.clone_from(&run.justification);
        self.setup = Setup {
            shell: run.job.shell.clone(),
            workdir: run.job.workdir.clone(),
            env: run.job.env.clone(),
            writes: None,
        };
        if run.job.sudo.is_some() {
            self.action = Action::SecretSudo;
            self.call = policy::Call {
                command: run.job.cmd.clone(),
                secret_ref: run.sudo_secret_ref.clone().unwrap_or_default(),
                ..policy::Call::default()
            };
        } else {
            self.action = Action::ShellRun;
            self.call = policy::Call {
                command: run.job.cmd.clone(),
                tty: run.job.tty.is_some(),
                ..policy::Call::default()
            };
        }
        self
    }

    /// `shell_write` that writes: `shell.write`, with its signal only when it writes no input
    /// (characters or EOF), so that input with a signal is decided as input.
    pub(crate) fn write(mut self, write: &salsa_ipc::WriteJob) -> Self {
        self.action = Action::ShellWrite;
        self.input = write.writes_input();
        self.setup.writes = (!write.chars.is_empty()).then(|| Writes::of(write.chars.as_bytes()));
        self.job = Some(write.job.clone());
        self.call = policy::Call {
            signal: match (self.input, write.signal) {
                (false, Some(signal)) => signal.as_str().to_owned(),
                _ => String::new(),
            },
            ..policy::Call::default()
        };
        self
    }

    /// `observe`: `observe`, whose command is `""`.
    pub(crate) fn observe(mut self) -> Self {
        self.action = Action::Observe;
        self.call = policy::Call::default();
        self
    }

    /// `annotate`: `annotate`, whose command is the marks' summary in
    /// screen pixels.
    pub(crate) fn annotate(mut self, placed: &crate::marks::Placed) -> Self {
        self.action = Action::Annotate;
        self.call = policy::Call {
            command: placed.summary(),
            ..policy::Call::default()
        };
        self
    }

    /// A person's Ask on their own desktop session `handle` of `target`:
    /// `guide.ask`, whose command is the question, for the guide run `run` that answers it.
    pub(crate) fn guide(target: &str, handle: &str, question: &str, run: &str) -> Self {
        Self {
            action: Action::GuideAsk,
            handle: Some(handle.to_owned()),
            call: policy::Call {
                command: question.to_owned(),
                ..policy::Call::default()
            },
            tool: "live_session_ask",
            ..Self::open(target, String::new(), run)
        }
    }

    /// `act`: `keyboard` when it presses a key or types, else `pointer`; its command is its
    /// summary, which the approval shows.
    /// An act that types a vault secret is `secret.type`, with the secret's name and its field.
    pub(crate) fn act(mut self, plan: &crate::desktop::Plan, justification: Option<&str>) -> Self {
        self.action = action_of(plan.class);
        self.call = policy::Call {
            command: plan.summary.clone(),
            ..policy::Call::default()
        };
        if let Some(field) = &plan.secret {
            self.call.secret_ref.clone_from(&field.name);
            self.call.region = policy::Area {
                x: field.region.x.into(),
                y: field.region.y.into(),
                width: field.region.width.into(),
                height: field.region.height.into(),
            };
        }
        self.targets.clone_from(&plan.targets);
        self.justification = justification.map(str::to_owned);
        self
    }

    /// An act's window: the title of the window it is in as it is decided ([`crate::xwindow`]),
    /// `""` when it can't be read.
    pub(crate) fn window(mut self, title: String) -> Self {
        self.call.window = title;
        self
    }

    /// A `type_secret`'s field template: the target's template that matched its field and the
    /// screen as it is decided, `""` for none.
    pub(crate) fn template(mut self, name: &str) -> Self {
        name.clone_into(&mut self.call.template);
        self
    }

    /// An act's `model_safety` items, which hold it.
    pub(crate) fn safety(mut self, checks: Option<&[crate::desktop::SafetyCheck]>) -> Self {
        self.safety = checks.map(<[_]>::to_vec);
        self
    }

    /// The arguments hash an approval and a `requestState` bind. An act's is the hash of its
    /// arguments hash, its summary, its targets and its window: an act without x, y acts where
    /// the pointer is when it is checked, so the same arguments can name another position later,
    /// and a confirmation is for the summary the person saw, the places marked on its screen and
    /// the window it named. The targets are bound apart from the summary's words.
    pub(crate) fn bound(&self) -> String {
        match self.action {
            Action::Pointer | Action::Keyboard | Action::SecretType => {
                use sha2::{Digest, Sha256};
                let mut h = Sha256::new();
                h.update(self.args.as_bytes());
                h.update([0]);
                h.update(self.call.command.as_bytes());
                h.update([0]);
                h.update((self.targets.len() as u64).to_be_bytes());
                for &(x, y) in &self.targets {
                    h.update(x.to_be_bytes());
                    h.update(y.to_be_bytes());
                }
                // Only a window that was read: an act's hash is as it was where none is.
                if !self.call.window.is_empty() {
                    h.update([0]);
                    h.update(self.call.window.as_bytes());
                }
                salsa_ipc::hex(&h.finalize())
            }
            _ => self.args.clone(),
        }
    }

    /// `message_person`: `person.message`, whose command is the message as the
    /// person confirms it: `to EMAIL: TEXT`, and its link on a line of its own.
    pub(crate) fn message(mut self, to: &str, text: &str, link: Option<&str>) -> Self {
        self.action = Action::PersonMessage;
        let mut command = format!("to {to}: {text}");
        if let Some(link) = link {
            command.push_str(&format!("\nlink: {link}"));
        }
        self.call = policy::Call {
            command,
            ..policy::Call::default()
        };
        self
    }

    /// `fs_write`: `file.write` on its path, with what it writes there.
    pub(crate) fn write_file(self, write: &salsa_ipc::FsWrite) -> Self {
        let mut asked = self.file(Action::FileWrite, &write.path);
        asked.setup.writes = Some(match &write.change {
            salsa_ipc::FsChange::Content(content) => Writes::of(content),
            salsa_ipc::FsChange::Edit {
                old,
                new,
                replace_all,
            } => Writes {
                replaces: Some(old.clone()),
                every: *replace_all,
                ..Writes::of(new.as_bytes())
            },
        });
        asked
    }

    /// `fs_read` or `fs_write`: `action` (`file.read` or `file.write`) on `path`.
    pub(crate) fn file(mut self, action: Action, path: &str) -> Self {
        self.action = action;
        self.call = policy::Call {
            path: path.to_owned(),
            ..policy::Call::default()
        };
        self
    }
}

/// What a call writes, which no policy reads and its approver does: a `shell_write`'s characters,
/// or an `fs_write`'s text. Untrusted, and it may be a secret: it is kept sealed with its approval,
/// as long as that is ([`salsa_control::approvals::KEEP_MS`] past its end), and goes to who decides
/// it alone: the approval's item, their client's form, and their linked chat where it is short. It
/// is in no run's event (`runs::held_event`; typed characters are in the run's `action` event, as
/// they were), recording's event, audit entry or log line.
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Writes {
    /// Its length.
    pub(crate) bytes: usize,
    /// `None` for bytes that aren't UTF-8.
    pub(crate) text: Option<String>,
    /// What an edit puts it in the place of.
    pub(crate) replaces: Option<String>,
    /// Whether an edit replaces every one, not the only one.
    pub(crate) every: bool,
}

impl std::fmt::Debug for Writes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Writes({} bytes)", self.bytes)
    }
}

impl Writes {
    fn of(bytes: &[u8]) -> Self {
        Self {
            bytes: bytes.len(),
            text: std::str::from_utf8(bytes).ok().map(str::to_owned),
            ..Self::default()
        }
    }
}

/// What a call sets besides what its policy reads. A `shell_run`'s changes what runs: its shell,
/// its working directory and its environment (a `BASH_ENV` runs code before the command). The
/// approver sees it with the command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Setup {
    /// `None` is `/bin/sh`.
    pub(crate) shell: Option<String>,
    /// `None` is the account's home.
    pub(crate) workdir: Option<String>,
    pub(crate) env: Vec<(String, String)>,
    /// What a `shell_write` or an `fs_write` writes.
    pub(crate) writes: Option<Writes>,
}

/// The agent as a decision and an approval see it.
#[derive(Debug, Clone)]
pub(crate) struct Who {
    pub(crate) agent: policy::Agent,
    /// The name people see: `dev`, the service principal's, the client's display name, or the
    /// connector token's.
    pub(crate) display: String,
    /// The user it acts for, as a message names them: their email, else their id, or `the dev
    /// user`. `None` for a service principal.
    pub(crate) user_label: Option<String>,
    /// Who confirms its held calls: the user's `u-…` id, or `dev`. `None` for a service
    /// principal, which acts for no one.
    pub(crate) approver: Option<String>,
}

/// A decision, with what it was made of.
#[derive(Debug, Clone)]
pub(crate) struct Decided {
    pub(crate) verdict: Verdict,
    /// The determining policies' ids, sorted, once each.
    pub(crate) policies: Vec<String>,
    /// The holding ones among them.
    pub(crate) holds: Vec<String>,
    /// Whether one of them holds it for an approver (`@hold("approver")`: approver role).
    pub(crate) for_approver: bool,
    /// A grace hold's grace in milliseconds: the call is held that long
    /// for a person to stop it, and then runs. `None` for a confirmation.
    pub(crate) grace_ms: Option<u64>,
    /// Those among them that allow only while a person watches the session (require_observer).
    pub(crate) observers: Vec<String>,
    /// The policy's hash.
    pub(crate) sha256: String,
    /// The target's tags.
    pub(crate) tags: Vec<String>,
    pub(crate) who: Who,
    /// Why every decision denies, when it does: the message.
    pub(crate) refusal: Option<String>,
}

/// The agent's attributes, from its principal (its token's and its row's) and the store's names:
/// never from the call's arguments.
fn who(principal: &Principal, facts: &Facts) -> Who {
    let name = facts.name.clone().unwrap_or_default();
    // The user's email, else their id.
    let label = |user: &str| Some(if name.is_empty() { user } else { &name }.to_owned());
    match principal {
        // A signed-in browser is never an agent: only `dev` reaches here.
        Principal::Dev | Principal::User(_) => Who {
            agent: policy::Agent {
                id: principal.id().to_owned(),
                kind: "dev",
                name: "dev".into(),
                user: String::new(),
                assurance: String::new(),
            },
            display: "dev".into(),
            user_label: Some("the dev user".into()),
            approver: Some("dev".into()),
        },
        Principal::Service(id) => Who {
            agent: policy::Agent {
                id: id.clone(),
                kind: "service",
                name: name.clone(),
                user: String::new(),
                assurance: String::new(),
            },
            display: name,
            user_label: None,
            approver: None,
        },
        Principal::Client(client) => Who {
            agent: policy::Agent {
                id: principal.id().to_owned(),
                kind: "client",
                name: client.subject.client_id.clone(),
                user: name.clone(),
                assurance: client.subject.assurance.as_str().to_owned(),
            },
            display: facts
                .client_name
                .clone()
                .unwrap_or_else(|| client.subject.client_id.clone()),
            user_label: label(&client.subject.user),
            approver: Some(client.subject.user.clone()),
        },
        Principal::Connector(connector) => Who {
            agent: policy::Agent {
                id: principal.id().to_owned(),
                kind: "connector",
                name: connector.name.clone(),
                user: name.clone(),
                assurance: String::new(),
            },
            display: connector.name.clone(),
            user_label: label(&connector.user),
            approver: Some(connector.user.clone()),
        },
        // A run (Agents in the app) is its user's: they confirm what it holds.
        Principal::Run(run) => Who {
            agent: policy::Agent {
                id: principal.id().to_owned(),
                kind: "run",
                name: run.run.clone(),
                user: name.clone(),
                assurance: String::new(),
            },
            display: format!("agent run {}", run.run),
            user_label: if run.user == "dev" {
                Some("the dev user".into())
            } else {
                label(&run.user)
            },
            approver: Some(run.user.clone()),
        },
    }
}

/// Decides `asked` for `principal`: one store call, then Cedar. A store failure is `internal`,
/// and decides nothing.
async fn decide(
    state: &AppState,
    principal: &Principal,
    asked: &Asked,
) -> Result<Decided, ApiError> {
    let known = state.policies.known();
    let (caller, target) = (principal.clone(), asked.target.clone());
    let held = known.as_ref().map(|p| (p.version, p.sha256.clone()));
    let facts = state
        .db
        .run(move |s| {
            let held = held.as_ref().map(|(v, sha)| (*v, sha.as_str()));
            s.decision_facts(&caller, &target, held)
        })
        .await
        .map_err(|e| {
            ApiError::store_or(&e, || {
                tracing::error!(error = %format!("{e:#}"), "reading a decision's facts failed");
                ApiError::new(Code::Internal, "reading the policy and the target failed")
            })
        })?;
    let policy = state.policies.policy(known, &facts);
    let who = who(principal, &facts);
    let deny = |tags: Vec<String>, refusal: String| Decided {
        verdict: Verdict::Deny,
        policies: Vec::new(),
        holds: Vec::new(),
        for_approver: false,
        grace_ms: None,
        observers: Vec::new(),
        sha256: facts.sha256.clone(),
        tags,
        who: who.clone(),
        refusal: Some(refusal),
    };
    let Some((kind, tags, group)) = facts.target.clone() else {
        return Ok(deny(
            Vec::new(),
            format!("target {} isn't in the inventory any more", asked.target),
        ));
    };
    let policy = match policy {
        Ok(policy) => policy,
        Err(error) => {
            return Ok(deny(
                tags,
                format!(
                    "the policy in force (version {}) can't be used: {error}; set one with salsa \
                     policy set",
                    facts.version
                ),
            ));
        }
    };
    let resource = policy::Resource {
        name: asked.target.clone(),
        kind,
        tags: tags.clone(),
        group,
    };
    let mut decision = policy
        .decide(&who.agent, asked.action, &resource, &asked.call)
        .map_err(|e| {
            tracing::error!(error = %format!("{e:#}"), "a decision failed");
            ApiError::new(Code::Internal, "the policy couldn't decide")
        })?;
    // A model's safety checks add a hold, last, which a person confirms; a deny stays a deny.
    if asked.safety.is_some() && decision.verdict != Verdict::Deny {
        decision.verdict = Verdict::Hold;
        decision.grace_ms = None;
        decision.policies.push(MODEL_SAFETY.to_owned());
        decision.holds.push(MODEL_SAFETY.to_owned());
    }
    Ok(Decided {
        verdict: decision.verdict,
        policies: decision.policies,
        holds: decision.holds,
        for_approver: decision.for_approver,
        grace_ms: decision.grace_ms,
        observers: decision.observers,
        sha256: facts.sha256,
        tags,
        who,
        refusal: None,
    })
}

/// How a decision ended, as `policy.decided` records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Allow,
    Confirmed,
    Held,
    Denied,
    Declined,
    NoApprover,
    /// A confirmed act that ran nothing: its screen or step changed.
    Stale,
    /// Allowed only while a person watches the session, and no one did (require_observer).
    Unobserved,
    /// A grace hold no one stopped in its grace: it runs.
    GraceElapsed,
}

impl Outcome {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Confirmed => "confirmed",
            Self::Held => "held",
            Self::Denied => "denied",
            Self::Declined => "declined",
            Self::NoApprover => "no_approver",
            Self::Stale => "stale",
            Self::Unobserved => "unobserved",
            Self::GraceElapsed => "grace_elapsed",
        }
    }
}

/// Audits a decision (`policy.decided`), and logs `policy denied` for the refusals.
pub(crate) fn record(
    state: &AppState,
    asked: &Asked,
    decided: &Decided,
    outcome: Outcome,
    approval: Option<&str>,
) {
    if matches!(
        outcome,
        Outcome::Denied | Outcome::Declined | Outcome::NoApprover | Outcome::Unobserved
    ) {
        tracing::warn!(
            principal = %decided.who.agent.id,
            action = asked.action.as_str(),
            target = %asked.target,
            handle = asked.handle.as_deref().unwrap_or(""),
            decision = outcome.as_str(),
            policies = %decided.policies.join(","),
            "policy denied"
        );
    }
    state.audit.append(
        &decided.who.agent.id,
        &asked.target,
        Event::PolicyDecided {
            action: asked.action.as_str(),
            handle: asked.handle.clone(),
            decision: outcome.as_str(),
            policy: decided.sha256.clone(),
            policies: decided.policies.clone(),
            args: asked.args.clone(),
            approval: approval.map(str::to_owned),
        },
    );
}

/// A deny's `policy_denied`: the policy's refusal, or which policies denied.
fn denied(asked: &Asked, decided: &Decided) -> ApiError {
    let message = match &decided.refusal {
        Some(refusal) => refusal.clone(),
        None if decided.policies.is_empty() => format!(
            "no policy permits {} on {}",
            asked.action.as_str(),
            asked.target
        ),
        None => format!(
            "policy denies {} on {} ({})",
            asked.action.as_str(),
            asked.target,
            decided.policies.join(", ")
        ),
    };
    ApiError::new(Code::PolicyDenied, message)
}

impl Decided {
    /// Whether it is held for an approver (approver role): by `@hold("approver")`, or for a
    /// service principal, which acts for no one.
    pub(crate) fn for_approvers(&self) -> bool {
        self.for_approver || self.who.approver.is_none()
    }
}

/// Who decides a held call (approver role): the user the agent acts for, or, held for an
/// approver, [`salsa_control::approvals::for_approvers`] that user's (`""` for a service
/// principal): any approver but them. `None` under `--dev`, whose user (its agent's, or its run's)
/// is the only person there is.
pub(crate) fn decider(decided: &Decided) -> Option<String> {
    let user = decided.who.approver.as_deref().unwrap_or_default();
    if !decided.for_approvers() {
        return Some(user.to_owned());
    }
    (user != "dev").then(|| salsa_control::approvals::for_approvers(user))
}

/// A hold no one can confirm: one for an approver under `--dev`, which has no other person.
fn no_one_confirms(decided: &Decided) -> ApiError {
    ApiError::new(
        Code::PolicyDenied,
        format!(
            "this action needs the confirmation of an approver other than the user the agent \
             acts for (held by {}), and --dev has no other person",
            decided.holds.join(", ")
        ),
    )
}

/// Whether `asked` waits for an observer (require_observer): its decision allows it only while
/// a person watches its session, and no one does. `session.open`, which has no session, never
/// waits.
async fn unobserved(asked: &Asked, decided: &Decided) -> bool {
    if decided.verdict == Verdict::Deny || decided.observers.is_empty() {
        return false;
    }
    match &asked.lease {
        Some(lease) => !lease.observed().await,
        None => false,
    }
}

/// Why a call that waits for an observer doesn't go, and what to do: `again` says what to send
/// once a person watches.
fn observer_required(asked: &Asked, decided: &Decided, again: &str) -> String {
    format!(
        "Salsa's policy lets {} on {} go only while a person watches session {} in a visible \
         tab, and no one does (required by {}): ask a person to watch it in Salsa (a desktop, or \
         one of a shell session's tty jobs, from their Inbox) and keep that tab in view, then \
         {again}",
        asked.action.as_str(),
        asked.target,
        asked.handle.as_deref().unwrap_or(""),
        decided.observers.join(", ")
    )
}

/// REST's hold: it can't ask.
fn rest_cant_ask() -> ApiError {
    ApiError::new(
        Code::PolicyDenied,
        "this action needs confirmation, which only the MCP tools can ask for",
    )
}

/// Decides `asked`, and records the decision unless someone can confirm it: `None` when it is
/// allowed, `policy_denied` when it is denied or held with no approver, `observer_required` when
/// it needs a person watching and no one is, else the held decision and its approver.
pub(crate) async fn settle(
    state: &AppState,
    principal: &Principal,
    asked: &Asked,
) -> Result<Option<(Decided, String)>, ApiError> {
    let decided = decide(state, principal, asked).await?;
    if unobserved(asked, &decided).await {
        record(state, asked, &decided, Outcome::Unobserved, None);
        return Err(ApiError::new(
            Code::ObserverRequired,
            observer_required(asked, &decided, "send this again"),
        ));
    }
    match decided.verdict {
        Verdict::Allow => {
            record(state, asked, &decided, Outcome::Allow, None);
            Ok(None)
        }
        Verdict::Deny => {
            record(state, asked, &decided, Outcome::Denied, None);
            Err(denied(asked, &decided))
        }
        Verdict::Hold => match decider(&decided) {
            Some(approver) => Ok(Some((decided, approver))),
            None => {
                record(state, asked, &decided, Outcome::NoApprover, None);
                Err(no_one_confirms(&decided))
            }
        },
    }
}

/// Whether `asked` is allowed for `principal` as the policy stands, recording nothing: what a
/// person may be offered (the Ask control). A hold isn't: REST can't ask.
pub(crate) async fn allows(
    state: &AppState,
    principal: &Principal,
    asked: &Asked,
) -> Result<bool, ApiError> {
    Ok(decide(state, principal, asked).await?.verdict == Verdict::Allow)
}

/// A REST call's decision, after its body, its session and its job's owner were checked and
/// before it acts: allowed, or `policy_denied`. REST can't ask, so a hold is `no_approver`.
pub(crate) async fn rest_gate(
    state: &AppState,
    principal: &Principal,
    asked: &Asked,
) -> Result<(), ApiError> {
    match settle(state, principal, asked).await? {
        None => Ok(()),
        Some((decided, _)) => {
            record(state, asked, &decided, Outcome::NoApprover, None);
            Err(rest_cant_ask())
        }
    }
}

/// `text` cut to `max` characters, its last one `…` when it was longer: the approver sees that
/// there is more.
pub(crate) fn cut(text: &str, max: usize) -> String {
    if text.chars().nth(max).is_none() {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// Agent text in a message: control characters as spaces, cut to `max` characters.
pub(crate) fn untrusted(text: &str, max: usize) -> String {
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    cut(&text, max)
}

/// A `shell_run`'s setup, for a message: ` (shell "SHELL", in "DIR", env NAME="VALUE" …)`, or
/// `""` when it sets none.
fn setup_text(setup: &Setup) -> String {
    let mut parts = Vec::new();
    if let Some(shell) = &setup.shell {
        parts.push(format!("shell \"{}\"", untrusted(shell, 100)));
    }
    if let Some(dir) = &setup.workdir {
        parts.push(format!("in \"{}\"", untrusted(dir, 100)));
    }
    if !setup.env.is_empty() {
        let env: Vec<String> = setup
            .env
            .iter()
            .map(|(name, value)| format!("{name}=\"{}\"", untrusted(value, 100)))
            .collect();
        parts.push(format!("env {}", env.join(" ")));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join(", "))
    }
}

/// ` in the window "TITLE"` for an act whose window was read, else `""`. The title is the
/// desktop's: untrusted text.
fn in_window(title: &str) -> String {
    if title.is_empty() {
        String::new()
    } else {
        format!(" in the window \"{}\"", untrusted(title, 100))
    }
}

/// An act's action, by its plan's class.
fn action_of(class: crate::desktop::Class) -> Action {
    match class {
        crate::desktop::Class::Pointer => Action::Pointer,
        crate::desktop::Class::Keyboard => Action::Keyboard,
        crate::desktop::Class::Secret => Action::SecretType,
    }
}

/// What the action does, for a message: `run "CMD"`, `write "PATH"`…
pub(crate) fn description(asked: &Asked) -> String {
    let job = asked.job.as_deref().unwrap_or("");
    match asked.action {
        Action::SessionOpen => "open a session".into(),
        Action::ShellRun => format!(
            "run \"{}\"{}",
            untrusted(&asked.call.command, 200),
            setup_text(&asked.setup)
        ),
        Action::SecretSudo => format!(
            "run \"{}\" with sudo{}",
            untrusted(&asked.call.command, 200),
            setup_text(&asked.setup)
        ),
        Action::ShellWrite if asked.input => format!("type into job {job}"),
        Action::ShellWrite => format!("send {} to job {job}", asked.call.signal),
        Action::FileRead => format!("read \"{}\"", untrusted(&asked.call.path, 200)),
        Action::FileWrite => format!("write \"{}\"", untrusted(&asked.call.path, 200)),
        // The act's summary, as text.
        Action::Observe => "see the screen".into(),
        Action::Pointer => format!(
            "use the pointer: \"{}\"{}",
            untrusted(&asked.call.command, 300),
            in_window(&asked.call.window)
        ),
        Action::Keyboard => format!(
            "use the keyboard: \"{}\"{}",
            untrusted(&asked.call.command, 300),
            in_window(&asked.call.window)
        ),
        // The message, "to EMAIL: TEXT".
        Action::PersonMessage => format!(
            "send a message: \"{}\"",
            untrusted(&asked.call.command, 300)
        ),
        // The marks' summary.
        Action::Annotate => format!(
            "draw over the screen: \"{}\"",
            untrusted(&asked.call.command, 300)
        ),
        // The person's question.
        Action::GuideAsk => format!(
            "ask about the screen: \"{}\"",
            untrusted(&asked.call.command, 200)
        ),
        // The act's summary, which names the secret and its field, never the value.
        Action::SecretType => format!(
            "type a vault secret into a field: \"{}\"{}",
            untrusted(&asked.call.command, 300),
            in_window(&asked.call.window)
        ),
    }
}

/// The most characters a held call's message has.
const MAX_MESSAGE: usize = 600;

/// The most characters of each model safety check's message in a held call's message.
const MAX_FLAGGED: usize = 150;

/// A held call's message: one line. An act's model safety checks follow:
/// ` The model flagged: "M1"; "M2".`, each as untrusted text.
pub(crate) fn hold_message(asked: &Asked, decided: &Decided) -> String {
    let mut message = format!(
        "{}: {} ({}) wants to {} on {} (held by {}).",
        if decided.for_approvers() {
            "Held for an approver"
        } else {
            "Confirm"
        },
        untrusted(&decided.who.display, 100),
        decided.who.agent.kind,
        description(asked),
        asked.target,
        decided.holds.join(", ")
    );
    if let Some(checks) = &asked.safety {
        let flagged: Vec<String> = checks
            .iter()
            .map(|c| format!("\"{}\"", untrusted(&c.message, MAX_FLAGGED)))
            .collect();
        message.push_str(&format!(" The model flagged: {}.", flagged.join("; ")));
    }
    cut(&message, MAX_MESSAGE)
}

/// An act's rest, decided again where the window it is in may have changed.
/// An act is decided by the window it starts in;
/// its plan's `points` are where one of its actions may have moved the page or the focus (a
/// click, a key, a typed Return), or where it acts at a point of its own. There the window is
/// read again, for the rest's start as for an act's ([`crate::xwindow::of_agent`]); when it
/// isn't the one last decided, the rest is decided as an act of its own in it (no `model_safety`:
/// the act's were decided, and a person confirmed them). Allowed, it goes on; held or denied, the
/// act ends there, and its result says why. A hold makes no approval: the agent acts again with
/// what didn't run, and that act is held as any is.
pub(crate) struct ActRest {
    state: AppState,
    agent: std::sync::Arc<crate::agent::Agent>,
    principal: Principal,
    asked: Asked,
    steps: Vec<crate::desktop::Step>,
    targets: Vec<(u16, u16)>,
}

impl ActRest {
    /// The rest of the act `asked` of the session `agent`, as decided, of `plan`; `None` when
    /// its target's windows aren't read (`[x_displays]`): its window is `""` throughout.
    pub(crate) fn new(
        state: &AppState,
        agent: &std::sync::Arc<crate::agent::Agent>,
        principal: &Principal,
        asked: &Asked,
        plan: &crate::desktop::Plan,
    ) -> Option<Self> {
        if plan.points.is_empty() || !state.config.targets.x_displays.contains_key(&asked.target) {
            return None;
        }
        Some(Self {
            state: state.clone(),
            agent: agent.clone(),
            principal: principal.clone(),
            asked: Asked {
                safety: None,
                ..asked.clone()
            },
            steps: plan.steps.clone(),
            targets: plan.targets.clone(),
        })
    }

    /// As a [`crate::desktop::Redecide`], for `act_with`.
    pub(crate) fn boxed(self) -> Box<dyn crate::desktop::Redecide> {
        Box::new(self)
    }

    /// Reads the window the rest from action `from` is in, and decides it there.
    async fn decide_rest(&mut self, from: usize) -> Option<String> {
        let rest = crate::desktop::Plan::rest_of(&self.steps, &self.targets, from);
        let window = crate::xwindow::of_agent(&self.state, &self.agent, rest.start).await;
        self.decide_at(from, rest, window).await
    }

    /// [`ActRest::decide_at`] in `window`, as if read there: the tests'.
    #[cfg(test)]
    pub(crate) async fn decide_in(&mut self, from: usize, window: String) -> Option<String> {
        let rest = crate::desktop::Plan::rest_of(&self.steps, &self.targets, from);
        self.decide_at(from, rest, window).await
    }

    /// Decides `rest`, the act from action `from` on, in `window`, unless it is the one last
    /// decided: why it doesn't go on, else `None`.
    async fn decide_at(
        &mut self,
        from: usize,
        rest: crate::desktop::Rest,
        window: String,
    ) -> Option<String> {
        if window == self.asked.call.window {
            return None;
        }
        let mut asked = self.asked.clone();
        asked.action = action_of(rest.class);
        asked.call.command = rest.summary;
        asked.call.window = window;
        asked.targets = rest.targets;
        let changed = if asked.call.window.is_empty() {
            "the window changed to one whose title can't be read".to_owned()
        } else {
            format!(
                "the window changed to \"{}\"",
                untrusted(&asked.call.window, 100)
            )
        };
        let decided = match decide(&self.state, &self.principal, &asked).await {
            Ok(decided) => decided,
            Err(e) => return Some(format!("{changed}, and {}", e.message)),
        };
        let unobserved = unobserved(&asked, &decided).await;
        let (outcome, why) = match (decided.verdict, decider(&decided)) {
            _ if unobserved => (
                Outcome::Unobserved,
                Some(format!(
                    "{changed}, where {}",
                    observer_required(&asked, &decided, "send the actions that didn't run again")
                )),
            ),
            (Verdict::Allow, _) => (Outcome::Allow, None),
            (Verdict::Hold, Some(_)) => (
                Outcome::Held,
                Some(format!(
                    "{changed}, where Salsa's policy holds the rest of the act for a person's \
                     confirmation (held by {}): send the actions that didn't run again to ask \
                     for it",
                    decided.holds.join(", ")
                )),
            ),
            (Verdict::Hold, None) => (
                Outcome::NoApprover,
                Some(format!(
                    "{changed}, and {}",
                    no_one_confirms(&decided).message
                )),
            ),
            (Verdict::Deny, _) => (
                Outcome::Denied,
                Some(format!(
                    "{changed}, where {}: don't send the rest again",
                    denied(&asked, &decided).message
                )),
            ),
        };
        record(&self.state, &asked, &decided, outcome, None);
        if why.is_none() {
            self.asked = asked;
        } else {
            tracing::info!(
                principal = %decided.who.agent.id,
                target = %asked.target,
                from,
                decision = outcome.as_str(),
                "an act stopped where its window changed"
            );
        }
        why.map(|w| cut(&w, MAX_MESSAGE))
    }
}

impl crate::desktop::Redecide for ActRest {
    fn rest(
        &mut self,
        from: usize,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send + '_>> {
        Box::pin(self.decide_rest(from))
    }
}
