//! Per-action policy: a Cedar policy decides each agent call that acts on a target.
//!
//! - **What a decision knows** is [`SCHEMA`]: the agent (its kind, name, user and assurance), the
//!   target (its kind and tags) and the call (its command, path, secret, signal, tty and, for a
//!   desktop act, its window's title). The
//!   agent's and the target's attributes come from the store and the agent's token, never from
//!   the call's arguments; only [`Call`] does.
//! - **A decision** ([`Policy::decide`]) is Cedar's, read three ways: `Deny` is deny; `Allow`
//!   with a determining permit annotated `@hold("confirm")`, `@hold("approver")` or
//!   `@hold("grace")` is hold; any other `Allow` is allow. A hold by `@hold("approver")`
//!   (approver role) waits for an approver who isn't the user the agent acts for
//!   ([`Decision::for_approver`]); `@hold("confirm")`'s for that user.
//!   The determining policies are reported by their `@id`, else Cedar's id, sorted, once each.
//! - **A grace hold**: a hold whose determining holds are all
//!   `@hold("grace")` is one a person may stop but needn't confirm ([`Decision::grace_ms`]): the
//!   edge holds the call for its grace, `@grace("Ns")` (1 to [`MAX_GRACE_S`] seconds,
//!   [`DEFAULT_GRACE_S`] without one), then lets it run. Of several, the longest; a
//!   `@hold("confirm")` or `@hold("approver")` among them makes it a confirmation, as before.
//! - **`@require_observer`** (require_observer) on a determining permit of an `Allow` makes the
//!   decision one for a watched session only ([`Decision::observers`]): the edge lets the call go
//!   only while a person watches its session in a visible tab. Like a hold, it adds a limit to
//!   what a permit allows, and a forbid still wins.
//! - **A policy file** ([`Policy::parse`]) is refused unless it is UTF-8, at most
//!   [`MAX_POLICY_BYTES`], parses with no template, validates strictly against the schema, holds
//!   only `@hold("confirm")`, `@hold("approver")` or `@hold("grace")` on permits, `@grace` only
//!   beside the latter, has `@require_observer` only on permits and without a value, and gives
//!   no two policies one `@id`.
//! - **The built-in policy** ([`BUILT_IN`], version 0) is in force until `salsa policy set` stores
//!   a version ([`Store::set_policy`]). A policy's hash is the SHA-256 of its text.
//!
//! Nothing here parses at start: the schema is parsed at its first use (Cedar costs about
//! 4 MB of the edge's memory).

use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use std::sync::OnceLock;

use crate::db::{OptionalExtension, params};
use anyhow::{Context as _, Result, anyhow};
use cedar_policy as cedar;
use salsa_ipc::hex;

use crate::Store;

/// The schema, as `salsa policy schema` prints it.
pub const SCHEMA: &str = include_str!("policy/schema.cedarschema");

/// The built-in policy, version 0, as `salsa policy show --built-in` prints it.
pub const BUILT_IN: &str = include_str!("policy/built-in.cedar");

/// The largest policy file, in bytes.
pub const MAX_POLICY_BYTES: usize = 65_536;

/// The values `@hold` takes: the confirmation of the user the agent acts for, an approver's
/// (below), or a grace a person may stop it in.
const HOLD: &str = "confirm";
const GRACE: &str = "grace";

/// A grace hold's grace without `@grace`, and the longest `@grace`, in seconds.
pub const DEFAULT_GRACE_S: u64 = 5;
pub const MAX_GRACE_S: u64 = 30;

/// `@grace`'s value, `"Ns"` with N from 1 to [`MAX_GRACE_S`], in milliseconds.
fn grace_of(value: &str) -> Option<u64> {
    let n = value.strip_suffix('s')?;
    if n.is_empty() || n.len() > 2 || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u64 = n.parse().ok()?;
    (1..=MAX_GRACE_S).contains(&n).then_some(n * 1000)
}

/// The value of `@hold` that holds a call for an approver who isn't that user (approver role).
const HOLD_APPROVER: &str = "approver";

/// The annotation of a permit that allows only while a person watches the session. It takes no
/// value.
const REQUIRE_OBSERVER: &str = "require_observer";

/// A policy's hash: the SHA-256 of its text's bytes, as 64 lowercase hex characters.
pub fn sha256_hex(text: &[u8]) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, text).as_ref())
}

/// [`BUILT_IN`]'s hash, made at its first use.
pub fn built_in_sha256() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| sha256_hex(BUILT_IN.as_bytes()))
}

/// The stack a decision needs free: Cedar's 100 KiB, and room for its own frames.
pub const DECIDE_STACK: usize = 512 * 1024;

/// The parsed schema, made at its first use.
fn schema() -> &'static cedar::Schema {
    static SCHEMA_PARSED: OnceLock<cedar::Schema> = OnceLock::new();
    SCHEMA_PARSED.get_or_init(|| {
        cedar::Schema::from_cedarschema_str(SCHEMA)
            .expect("the built-in schema parses")
            .0
    })
}

/// An action class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    SessionOpen,
    ShellRun,
    SecretSudo,
    ShellWrite,
    FileRead,
    FileWrite,
    /// A desktop's screen, seen.
    Observe,
    /// An act with the pointer only.
    Pointer,
    /// An act that presses a key or types.
    Keyboard,
    /// A message to a person, in their chat: a run's `message_person`.
    PersonMessage,
    /// A vault secret typed into a desktop's field (an act's `type_secret`).
    SecretType,
    /// The agent's marks over a watched desktop, for the person who watches it (`annotate`):
    /// never in the target's pixels.
    Annotate,
    /// A person's question about their own desktop's screen, answered by an agent that marks
    /// where (`guide.ask`): the Ask, with the pictures they share.
    GuideAsk,
}

impl Action {
    pub const ALL: [Self; 13] = [
        Self::SessionOpen,
        Self::ShellRun,
        Self::SecretSudo,
        Self::ShellWrite,
        Self::FileRead,
        Self::FileWrite,
        Self::Observe,
        Self::Pointer,
        Self::Keyboard,
        Self::PersonMessage,
        Self::SecretType,
        Self::Annotate,
        Self::GuideAsk,
    ];

    /// The action's id in the schema: `session.open`, `shell.run`…
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SessionOpen => "session.open",
            Self::ShellRun => "shell.run",
            Self::SecretSudo => "secret.sudo",
            Self::ShellWrite => "shell.write",
            Self::FileRead => "file.read",
            Self::FileWrite => "file.write",
            Self::Observe => "observe",
            Self::Pointer => "pointer",
            Self::Keyboard => "keyboard",
            Self::PersonMessage => "person.message",
            Self::SecretType => "secret.type",
            Self::Annotate => "annotate",
            Self::GuideAsk => "guide.ask",
        }
    }
}

/// The agent, as a decision sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    /// Its principal id: `dev`, `sp-…`, `mc-…/for:u-…` or `ct-…/for:u-…`.
    pub id: String,
    /// `dev`, `service`, `client` or `connector`.
    pub kind: &'static str,
    /// The service principal's name, the client's `client_id`, the connector token's name, or
    /// `dev`.
    pub name: String,
    /// The email of the user it acts for, or `""`.
    pub user: String,
    /// A hosted client's assurance, or `""`.
    pub assurance: String,
}

/// The target, as a decision sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resource {
    pub name: String,
    pub kind: String,
    /// Sorted.
    pub tags: Vec<String>,
    /// The folder it is in, or `""`.
    pub group: String,
}

impl Resource {
    /// Its folder and each folder above it: the target's `groups`.
    pub fn groups(&self) -> Vec<String> {
        let mut groups = Vec::new();
        let mut at = self.group.as_str();
        while !at.is_empty() {
            groups.push(at.to_owned());
            at = crate::groups::parent(at);
        }
        groups
    }
}

/// The call: members that don't apply to the action are `""` or false.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Call {
    pub command: String,
    pub path: String,
    pub secret_ref: String,
    pub signal: String,
    pub tty: bool,
    /// pointer and keyboard: the title of the window the act is in as it is decided (at its first
    /// point when it starts with the pointer, else with the focus), where the server can read it
    /// (`[x_displays]`: a desktop's X display here, or over an SSH target there); else `""`.
    pub window: String,
    /// secret.type: the field `type_secret` types into, in screen pixels; all 0 otherwise.
    pub region: Area,
    /// secret.type: the target's field template that matched the field and the screen as it is
    /// decided; else `""`.
    pub template: String,
}

/// A rectangle in screen pixels: a call's `region`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// What a decision says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    /// Allowed once the user the agent acts for confirms it, or an approver who isn't them
    /// ([`Decision::for_approver`]).
    Hold,
    Deny,
}

/// A decision: the verdict and the determining policies' ids, sorted, once each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub verdict: Verdict,
    pub policies: Vec<String>,
    /// Those of them that hold the action: the permits annotated `@hold`.
    pub holds: Vec<String>,
    /// Whether one of them is `@hold("approver")`: the call waits for an approver who isn't the
    /// user the agent acts for (approver role), whatever the others say.
    pub for_approver: bool,
    /// A hold's grace, in milliseconds, when every one of its holds is a grace hold: the longest.
    /// `None` for a confirmation, an allow and a deny.
    pub grace_ms: Option<u64>,
    /// Those of them that allow it only while a person watches the session: the permits
    /// annotated `@require_observer`. Empty for a deny.
    pub observers: Vec<String>,
}

/// A policy file that passed the checks, parsed.
#[derive(Debug, Clone)]
pub struct Policy {
    set: cedar::PolicySet,
    /// Each policy's id as Salsa reports it: its `@id`, else Cedar's.
    names: HashMap<cedar::PolicyId, String>,
    /// The permits annotated `@hold`.
    holds: HashSet<cedar::PolicyId>,
    /// Those of them annotated `@hold("approver")`.
    approver_holds: HashSet<cedar::PolicyId>,
    /// Of them, the grace holds, with their grace in milliseconds.
    graces: HashMap<cedar::PolicyId, u64>,
    /// The permits annotated `@require_observer`.
    observers: HashSet<cedar::PolicyId>,
    /// The reported ids, in file order.
    order: Vec<String>,
}

/// Cedar's id's place in the file: `policy7` is 7.
fn file_index(id: &cedar::PolicyId) -> usize {
    AsRef::<str>::as_ref(id)
        .strip_prefix("policy")
        .and_then(|n| n.parse().ok())
        .unwrap_or(usize::MAX)
}

/// One line of a Cedar error: its message and help, after its first label's place in `text`.
fn cedar_line(e: &dyn miette::Diagnostic, text: &str) -> String {
    let mut line = e.to_string();
    if let Some(help) = e.help() {
        line.push_str(&format!(" ({help})"));
    }
    if let Some(label) = e.labels().and_then(|mut l| l.next()) {
        let before = &text[..label.offset().min(text.len())];
        let row = before.matches('\n').count() + 1;
        let column = before[before.rfind('\n').map_or(0, |i| i + 1)..]
            .chars()
            .count()
            + 1;
        line = format!("line {row}, column {column}: {line}");
    }
    line.replace(['\n', '\r'], " ")
}

impl Policy {
    /// The built-in policy, parsed.
    pub fn built_in() -> Self {
        Self::parse(BUILT_IN.as_bytes()).expect("the built-in policy passes its checks")
    }

    /// Parses and checks a policy file: each problem is a line of the refusal.
    pub fn parse(bytes: &[u8]) -> Result<Self, Vec<String>> {
        if bytes.len() > MAX_POLICY_BYTES {
            return Err(vec![format!(
                "the policy is {} bytes; at most {MAX_POLICY_BYTES} are allowed",
                bytes.len()
            )]);
        }
        let text = std::str::from_utf8(bytes).map_err(|_| vec!["the policy isn't UTF-8".into()])?;
        let set = cedar::PolicySet::from_str(text).map_err(|errors| {
            errors
                .iter()
                .map(|e| cedar_line(e, text))
                .collect::<Vec<_>>()
        })?;
        let name = |id: &cedar::PolicyId, annotation: Option<&str>| {
            annotation.map_or_else(|| id.to_string(), str::to_owned)
        };
        let mut problems = Vec::new();
        let mut templates: Vec<_> = set.templates().collect();
        templates.sort_by_key(|t| file_index(t.id()));
        for t in templates {
            problems.push(format!(
                "policy {}: templates aren't supported",
                name(t.id(), t.annotation("id"))
            ));
        }
        let mut policies: Vec<_> = set.policies().collect();
        policies.sort_by_key(|p| file_index(p.id()));
        let mut names = HashMap::new();
        let mut holds = HashSet::new();
        let mut approver_holds = HashSet::new();
        let mut graces = HashMap::new();
        let mut observers = HashSet::new();
        let mut order = Vec::new();
        let mut seen = HashSet::new();
        for p in &policies {
            let reported = name(p.id(), p.annotation("id"));
            let hold = p.annotation("hold");
            if let Some(hold) = hold {
                if ![HOLD, HOLD_APPROVER, GRACE].contains(&hold)
                    || p.effect() != cedar::Effect::Permit
                {
                    problems.push(format!(
                        "policy {reported}: @hold must be \"{HOLD}\" or \"{HOLD_APPROVER}\", on a \
                         permit (or \"{GRACE}\")"
                    ));
                } else {
                    holds.insert(p.id().clone());
                    if hold == HOLD_APPROVER {
                        approver_holds.insert(p.id().clone());
                    }
                }
            }
            match (p.annotation(GRACE), hold == Some(GRACE)) {
                (Some(_), false) => problems.push(format!(
                    "policy {reported}: @grace goes only with @hold(\"{GRACE}\")"
                )),
                (Some(value), true) => match grace_of(value) {
                    Some(ms) => {
                        graces.insert(p.id().clone(), ms);
                    }
                    None => problems.push(format!(
                        "policy {reported}: @grace must be a number of seconds from 1 to \
                         {MAX_GRACE_S}, as \"{DEFAULT_GRACE_S}s\""
                    )),
                },
                (None, true) => {
                    graces.insert(p.id().clone(), DEFAULT_GRACE_S * 1000);
                }
                (None, false) => {}
            }
            if let Some(value) = p.annotation(REQUIRE_OBSERVER) {
                if !value.is_empty() || p.effect() != cedar::Effect::Permit {
                    problems.push(format!(
                        "policy {reported}: @{REQUIRE_OBSERVER} takes no value, on a permit"
                    ));
                } else {
                    observers.insert(p.id().clone());
                }
            }
            if !seen.insert(reported.clone()) {
                problems.push(format!("two policies have @id \"{reported}\""));
            }
            names.insert(p.id().clone(), reported.clone());
            order.push(reported);
        }
        let validated =
            cedar::Validator::new(schema().clone()).validate(&set, cedar::ValidationMode::Strict);
        for e in validated.validation_errors() {
            let id = e.policy_id();
            let reported = names
                .get(id)
                .cloned()
                .or_else(|| set.template(id).map(|t| name(id, t.annotation("id"))))
                .unwrap_or_else(|| id.to_string());
            let line = cedar_line(e, text).replace(&format!("for policy `{id}`, "), "");
            problems.push(format!("policy {reported}: {line}"));
        }
        if !problems.is_empty() {
            return Err(problems);
        }
        Ok(Self {
            set,
            names,
            holds,
            approver_holds,
            graces,
            observers,
            order,
        })
    }

    /// The policies' ids (each one's `@id`, else Cedar's), in file order.
    pub fn ids(&self) -> &[String] {
        &self.order
    }

    /// Decides `action` by `agent` on `target` with `call`.
    ///
    /// Cedar skips a policy whose evaluation finds less than 100 KiB of stack left ("recursion
    /// limit reached"): a hold or a forbid would then go unheeded. The evaluation runs where at
    /// least [`DECIDE_STACK`] is free, on a stack of its own when the caller's is short, as a
    /// deep async task's can be.
    pub fn decide(
        &self,
        agent: &Agent,
        action: Action,
        target: &Resource,
        call: &Call,
    ) -> Result<Decision> {
        stacker::maybe_grow(DECIDE_STACK, 4 * DECIDE_STACK, || {
            self.decide_here(agent, action, target, call)
        })
    }

    fn decide_here(
        &self,
        agent: &Agent,
        action: Action,
        target: &Resource,
        call: &Call,
    ) -> Result<Decision> {
        let schema = schema();
        let uid = |kind: &str, id: &str| -> Result<cedar::EntityUid> {
            Ok(cedar::EntityUid::from_type_name_and_id(
                cedar::EntityTypeName::from_str(kind).map_err(|e| anyhow!("{e}"))?,
                cedar::EntityId::new(id),
            ))
        };
        let string = |s: &str| cedar::RestrictedExpression::new_string(s.to_owned());
        let long = |n: u32| cedar::RestrictedExpression::new_long(n.into());
        let principal = uid("Salsa::Agent", &agent.id)?;
        let resource = uid("Salsa::Target", &target.name)?;
        let action_uid = uid("Salsa::Action", action.as_str())?;
        let agent_entity = cedar::Entity::new(
            principal.clone(),
            HashMap::from([
                ("kind".to_owned(), string(agent.kind)),
                ("name".to_owned(), string(&agent.name)),
                ("user".to_owned(), string(&agent.user)),
                ("assurance".to_owned(), string(&agent.assurance)),
            ]),
            HashSet::new(),
        )
        .context("the agent's entity")?;
        let target_entity = cedar::Entity::new(
            resource.clone(),
            HashMap::from([
                ("kind".to_owned(), string(&target.kind)),
                (
                    "tags".to_owned(),
                    cedar::RestrictedExpression::new_set(target.tags.iter().map(|t| string(t))),
                ),
                ("group".to_owned(), string(&target.group)),
                (
                    "groups".to_owned(),
                    cedar::RestrictedExpression::new_set(target.groups().iter().map(|g| string(g))),
                ),
            ]),
            HashSet::new(),
        )
        .context("the target's entity")?;
        let entities = cedar::Entities::from_entities([agent_entity, target_entity], Some(schema))
            .context("the decision's entities")?;
        let context = cedar::Context::from_pairs([
            ("command".to_owned(), string(&call.command)),
            ("path".to_owned(), string(&call.path)),
            ("secret_ref".to_owned(), string(&call.secret_ref)),
            ("signal".to_owned(), string(&call.signal)),
            (
                "tty".to_owned(),
                cedar::RestrictedExpression::new_bool(call.tty),
            ),
            ("window".to_owned(), string(&call.window)),
            (
                "region".to_owned(),
                cedar::RestrictedExpression::new_record([
                    ("x".to_owned(), long(call.region.x)),
                    ("y".to_owned(), long(call.region.y)),
                    ("width".to_owned(), long(call.region.width)),
                    ("height".to_owned(), long(call.region.height)),
                ])
                .context("the call's region")?,
            ),
            ("template".to_owned(), string(&call.template)),
        ])
        .context("the call's context")?;
        let request = cedar::Request::new(principal, action_uid, resource, context, Some(schema))
            .context("the decision's request")?;
        let response = cedar::Authorizer::new().is_authorized(&request, &self.set, &entities);
        let reasons: Vec<&cedar::PolicyId> = response.diagnostics().reason().collect();
        let name = |id: &&cedar::PolicyId| {
            self.names
                .get(*id)
                .cloned()
                .unwrap_or_else(|| id.to_string())
        };
        let sorted = |mut ids: Vec<String>| {
            ids.sort();
            ids.dedup();
            ids
        };
        let policies = sorted(reasons.iter().map(name).collect());
        let among = |set: &HashSet<cedar::PolicyId>| {
            sorted(
                reasons
                    .iter()
                    .filter(|id| set.contains(**id))
                    .map(name)
                    .collect(),
            )
        };
        let holds = among(&self.holds);
        let for_approver = reasons.iter().any(|id| self.approver_holds.contains(*id));
        let observers = among(&self.observers);
        let verdict = match response.decision() {
            cedar::Decision::Deny => Verdict::Deny,
            cedar::Decision::Allow if !holds.is_empty() => Verdict::Hold,
            cedar::Decision::Allow => Verdict::Allow,
        };
        // A grace only when no determining hold is a confirmation.
        let grace_ms = (verdict == Verdict::Hold)
            .then(|| {
                reasons
                    .iter()
                    .filter(|id| self.holds.contains(**id))
                    .map(|id| self.graces.get(*id).copied())
                    .collect::<Option<Vec<u64>>>()
            })
            .flatten()
            .and_then(|graces| graces.into_iter().max());
        Ok(Decision {
            verdict,
            policies,
            holds,
            for_approver: for_approver && verdict == Verdict::Hold,
            grace_ms,
            observers,
        })
    }
}

/// A stored policy version (a `policies` row).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub version: i64,
    pub sha256: String,
    pub text: String,
    pub set_at: i64,
    pub set_by: String,
}

/// What one decision reads from the store, in one call: the policy in
/// force, the target's kind and tags, and the agent's names. A change made with `salsa policy
/// set` or `salsa target add --tag` applies to the next decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// The policy in force: its version, 0 for the built-in.
    pub version: i64,
    pub sha256: String,
    /// Its text, unless it is the built-in or the version the caller already holds.
    pub text: Option<String>,
    /// The target's kind, tags (sorted) and folder (`""` for none); `None` when it is gone.
    pub target: Option<(String, Vec<String>, String)>,
    /// A service principal's name, or the email of the user a hosted client or a connector token
    /// acts for (`None` when the user has none).
    pub name: Option<String>,
    /// A hosted client's display name, which its CIMD document or its registration chose.
    pub client_name: Option<String>,
}

impl Store {
    /// The newest stored policy version, the policy in force: `None` when the built-in is.
    pub fn policy(&self) -> Result<Option<Stored>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT version, sha256, text, set_at, set_by FROM policies \
                 ORDER BY version DESC LIMIT 1",
            )?
            .query_row([], |r| {
                Ok(Stored {
                    version: r.get(0)?,
                    sha256: r.get(1)?,
                    text: r.get(2)?,
                    set_at: r.get(3)?,
                    set_by: r.get(4)?,
                })
            })
            .optional()?)
    }

    /// [`Facts`] for a decision by `principal` on `target`. `known` is the policy version and
    /// hash the caller has parsed: its text isn't read again.
    pub fn decision_facts(
        &mut self,
        principal: &crate::Principal,
        target: &str,
        known: Option<(i64, &str)>,
    ) -> Result<Facts> {
        use crate::Principal;
        // One statement: one snapshot, in one round trip on Postgres. `?4` is the id whose name
        // it reads, `?5` a hosted client's.
        let email = "(SELECT email FROM users WHERE id = ?4)";
        let service = "(SELECT name FROM service_principals WHERE id = ?4)";
        let (name, client): (Option<(&str, &str)>, Option<&str>) = match principal {
            Principal::Dev | Principal::User(_) => (None, None),
            Principal::Service(id) => (Some((service, id)), None),
            Principal::Client(client) => (
                Some((email, &client.subject.user)),
                Some(&client.subject.client),
            ),
            Principal::Connector(connector) => (Some((email, &connector.user)), None),
            Principal::Run(run) if run.for_service() => (Some((service, &run.user)), None),
            Principal::Run(run) => (Some((email, &run.user)), None),
        };
        let mut args: Vec<crate::db::Value> = vec![
            known.map_or(crate::db::Value::Null, |k| k.0.into()),
            known.map_or(crate::db::Value::Null, |k| k.1.into()),
            target.into(),
        ];
        if let Some((_, id)) = name {
            args.push(id.into());
        }
        if let Some(client) = client {
            args.push(client.into());
        }
        let sql = format!(
            "SELECT p.version, p.sha256, \
               CASE WHEN p.version = ?1 AND p.sha256 = ?2 THEN NULL ELSE p.text END, \
               t.kind, t.tags, (SELECT path FROM target_group_members WHERE target = ?3), {}, {} \
             FROM (SELECT 1 AS one) one \
             LEFT JOIN (SELECT version, sha256, text FROM policies ORDER BY version DESC LIMIT 1) p \
               ON 1 = 1 \
             LEFT JOIN targets t ON t.name = ?3",
            name.map_or("NULL", |n| n.0),
            client.map_or("NULL", |_| "(SELECT name FROM oauth_clients WHERE id = ?5)"),
        );
        type Row = (
            Option<i64>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        );
        let row: Row =
            self.conn
                .prepare_cached(&sql)?
                .query_row(crate::db::params_from_iter(args), |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                    ))
                })?;
        let (version, sha256, text, kind, tags, group, name, client_name) = row;
        let (version, sha256, text) = match (version, sha256) {
            (Some(version), Some(sha256)) => (version, sha256, text),
            _ => (0, built_in_sha256().to_owned(), None),
        };
        let target = match (kind, tags) {
            (Some(kind), Some(tags)) => Some((
                kind,
                serde_json::from_str(&tags).context("a target's tags in the store")?,
                group.unwrap_or_default(),
            )),
            _ => None,
        };
        Ok(Facts {
            version,
            sha256,
            text,
            target,
            name,
            client_name,
        })
    }

    /// `salsa policy set`: stores `text`, which passed [`Policy::parse`], as the next version,
    /// and appends `policy.set` in the same transaction. Returns the version and its hash.
    pub fn set_policy(&mut self, text: &str, now: i64) -> Result<(i64, String)> {
        let actor = self
            .actor
            .clone()
            .ok_or_else(|| anyhow!("setting a policy needs an audited store"))?;
        self.put_policy(text, None, &actor, now)?
            .map_err(|()| anyhow!("the policy changed while it was set"))
    }

    /// `admin_policy_put` (Agents' access): stores `text`, which passed [`Policy::parse`], as the next
    /// version if the tag in force is `expected` (any, for `None`), audited as `actor`, in one
    /// transaction with the check. The version and its hash, or `Err(())` for a stale tag.
    pub fn put_policy(
        &mut self,
        text: &str,
        expected: Option<&str>,
        actor: &str,
        now: i64,
    ) -> Result<Result<(i64, String), ()>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let put = put_policy_in(&tx, text, expected, actor, now)?;
        if put.is_ok() {
            tx.commit()?;
        }
        Ok(put)
    }
}

/// [`Store::put_policy`] in the transaction `tx`.
fn put_policy_in(
    tx: &crate::db::Transaction<'_>,
    text: &str,
    expected: Option<&str>,
    actor: &str,
    now: i64,
) -> Result<Result<(i64, String), ()>> {
    let (current, previous) = match newest(tx)? {
        Some((v, hash, _)) => (v, hash),
        None => (0, built_in_sha256().to_owned()),
    };
    if expected.is_some_and(|tag| tag != policy_etag(current, &previous)) {
        return Ok(Err(()));
    }
    let version = current + 1;
    let sha256 = sha256_hex(text.as_bytes());
    tx.execute(
        "INSERT INTO policies (version, sha256, text, set_at, set_by) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![version, sha256, text, now, actor],
    )?;
    let event = crate::audit::Event::PolicySet {
        version,
        sha256: sha256.clone(),
        previous,
    };
    crate::audit::append(tx, actor, "policy", &event, now)?;
    Ok(Ok((version, sha256)))
}

/// The newest stored policy version, its hash and its text; `None` while the built-in is in force.
fn newest(tx: &crate::db::Transaction<'_>) -> Result<Option<(i64, String, String)>> {
    Ok(tx
        .query_row(
            "SELECT version, sha256, text FROM policies ORDER BY version DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?)
}

/// The target `name` renamed `to`, inside the rename's transaction: when the
/// policy in force names it (`Salsa::Target::"NAME"`), the same policy naming `to` in its place
/// is stored as the next version, audited as `actor` (`policy.set`). The version, if one was
/// stored. The built-in names no target.
pub(crate) fn rename_target(
    tx: &crate::db::Transaction<'_>,
    name: &str,
    to: &str,
    actor: &str,
    now: i64,
) -> Result<Option<i64>> {
    let Some((_, _, text)) = newest(tx)? else {
        return Ok(None);
    };
    let Some(renamed) = renamed_target(&text, name, to) else {
        return Ok(None);
    };
    Policy::parse(renamed.as_bytes()).map_err(|errors| {
        anyhow!(
            "the policy naming {to} doesn't parse: {}",
            errors.join("; ")
        )
    })?;
    let (version, _) = put_policy_in(tx, &renamed, None, actor, now)?
        .map_err(|()| anyhow!("the policy changed while it was renamed"))?;
    Ok(Some(version))
}

/// `text` with each `Salsa::Target::"NAME"` naming `to` instead, its spacing and comments as they
/// were; `None` when it names no target `name`. Cedar's tokens are read far enough for that:
/// identifiers, `::`, string literals (escapes kept as written) and `//` comments.
fn renamed_target(text: &str, name: &str, to: &str) -> Option<String> {
    #[derive(PartialEq)]
    enum Token<'a> {
        Ident(&'a str),
        Path,
        Str(std::ops::Range<usize>),
        Other,
    }
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if bytes[i..].starts_with(b"//") {
            i = bytes[i..]
                .iter()
                .position(|&b| b == b'\n')
                .map_or(bytes.len(), |n| i + n);
        } else if c == b'"' {
            let start = i + 1;
            i = start;
            while i < bytes.len() && bytes[i] != b'"' {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            tokens.push(Token::Str(start..i.min(bytes.len())));
            i += 1;
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            tokens.push(Token::Ident(&text[start..i]));
        } else if bytes[i..].starts_with(b"::") {
            tokens.push(Token::Path);
            i += 2;
        } else {
            tokens.push(Token::Other);
            i += 1;
        }
    }
    let mut spans = Vec::new();
    for w in tokens.windows(5) {
        if let [
            Token::Ident("Salsa"),
            Token::Path,
            Token::Ident("Target"),
            Token::Path,
            Token::Str(span),
        ] = w
            && &text[span.clone()] == name
        {
            spans.push(span.clone());
        }
    }
    if spans.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for span in spans {
        out.push_str(&text[at..span.start]);
        out.push_str(to);
        at = span.end;
    }
    out.push_str(&text[at..]);
    Some(out)
}

/// The policy in force's tag (Agents' access): the first 32 hex digits of SHA-256 over
/// `{"version", "sha256"}`, so that each version has its own, even one of the same text.
pub fn policy_etag(version: i64, sha256: &str) -> String {
    crate::settings::etag(&serde_json::json!({"version": version, "sha256": sha256}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(extra: &str) -> String {
        format!("{BUILT_IN}\n{extra}\n")
    }

    fn refusal(text: &str) -> Vec<String> {
        Policy::parse(text.as_bytes()).expect_err(text)
    }

    #[test]
    fn policy_files_are_checked() {
        // The built-in and the schema parse and validate, with the built-in's ids.
        let built_in = Policy::built_in();
        assert_eq!(
            built_in.ids(),
            [
                "allow",
                "confirm-prod",
                "confirm-prod-input",
                "confirm-message",
                "confirm-secret-type"
            ]
        );
        assert!(cedar::Schema::from_cedarschema_str(SCHEMA).is_ok());
        // The hash is the text's SHA-256.
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(sha256_hex(BUILT_IN.as_bytes()).len(), 64);
        // An empty file is valid.
        assert!(Policy::parse(b"").unwrap().ids().is_empty());

        // Each refusal.
        let big = format!("{BUILT_IN}{}", "/".repeat(MAX_POLICY_BYTES));
        assert_eq!(
            refusal(&big),
            [format!(
                "the policy is {} bytes; at most 65536 are allowed",
                big.len()
            )]
        );
        assert_eq!(
            Policy::parse(b"\xff\xfe permit (principal, action, resource);").unwrap_err(),
            ["the policy isn't UTF-8"]
        );
        let syntax = refusal("permit (principal action resource);");
        assert_eq!(syntax.len(), 1);
        assert!(syntax[0].starts_with("line 1, column 19: "), "{syntax:?}");
        let typo = refusal(&with(
            "@id(\"typo\") forbid (principal, action, resource) when { resource.tag.contains(\"x\") };",
        ));
        assert_eq!(typo.len(), 1);
        assert!(
            // The line after the built-in's own and `with`'s blank one.
            typo[0].starts_with(&format!(
                "policy typo: line {}, column ",
                BUILT_IN.lines().count() + 2
            )) && typo[0].contains("attribute `tag` on entity type `Salsa::Target` not found"),
            "{typo:?}"
        );
        let role = refusal(&with(
            "@id(\"role\") forbid (principal, action, resource) when { principal.role == \"x\" };",
        ));
        assert!(
            role[0].starts_with("policy role: ") && role[0].contains("`role`"),
            "{role:?}"
        );
        let act = refusal(&with(
            "@id(\"act\") forbid (principal, action == Salsa::Action::\"shell.exec\", resource);",
        ));
        assert!(
            act[0].starts_with("policy act: ") && act[0].contains("shell.exec"),
            "{act:?}"
        );
        assert_eq!(
            refusal(&with(
                "@id(\"h1\") @hold(\"approve\") permit (principal, action, resource);"
            )),
            ["policy h1: @hold must be \"confirm\" or \"approver\", on a permit (or \"grace\")"]
        );
        assert_eq!(
            refusal(&with(
                "@id(\"h2\") @hold(\"confirm\") forbid (principal, action, resource);"
            )),
            ["policy h2: @hold must be \"confirm\" or \"approver\", on a permit (or \"grace\")"]
        );
        assert_eq!(
            refusal(&with(
                "@id(\"t1\") permit (principal == ?principal, action, resource);"
            )),
            ["policy t1: templates aren't supported"]
        );
        assert_eq!(
            refusal(&with(
                "@id(\"allow\") permit (principal, action == Salsa::Action::\"file.read\", resource);"
            )),
            ["two policies have @id \"allow\""]
        );
        // Each problem is a line of its own, and a policy without @id is named by Cedar's id.
        assert_eq!(
            refusal(
                "@hold(\"x\") permit (principal, action, resource);\n\
                 @id(\"a\") permit (principal, action, resource);\n\
                 @id(\"a\") permit (principal, action, resource);"
            ),
            [
                "policy policy0: @hold must be \"confirm\" or \"approver\", on a permit (or \"grace\")",
                "two policies have @id \"a\""
            ]
        );

        // @ids, else Cedar's ids, in file order.
        let mixed = Policy::parse(
            b"permit (principal, action, resource);\n\
              @id(\"second\") forbid (principal, action, resource) when { false };\n\
              permit (principal, action, resource);",
        )
        .unwrap();
        assert_eq!(mixed.ids(), ["policy0", "second", "policy2"]);
    }

    fn agent(kind: &'static str) -> Agent {
        Agent {
            id: match kind {
                "dev" => "dev".into(),
                "service" => "sp-0123456789abcdef01234567".into(),
                "client" => "mc-0123456789abcdef01234567/for:u-0123456789abcdef01234567".into(),
                _ => "ct-0123456789abcdef01234567/for:u-0123456789abcdef01234567".into(),
            },
            kind,
            name: match kind {
                "dev" => "dev".into(),
                "service" => "ci-bot".into(),
                "client" => "https://claude.ai/oauth/claude-code-client-metadata".into(),
                _ => "demo".into(),
            },
            user: match kind {
                "client" | "connector" => "alice@example.test".into(),
                _ => String::new(),
            },
            assurance: if kind == "client" {
                "cimd".into()
            } else {
                String::new()
            },
        }
    }

    fn target(tags: &[&str]) -> Resource {
        Resource {
            name: "prod-ssh".into(),
            kind: "ssh".into(),
            tags: tags.iter().map(|t| (*t).to_owned()).collect(),
            group: String::new(),
        }
    }

    fn decide(
        policy: &Policy,
        agent: &Agent,
        action: Action,
        tags: &[&str],
        call: &Call,
    ) -> (Verdict, Vec<String>) {
        let d = policy.decide(agent, action, &target(tags), call).unwrap();
        (d.verdict, d.policies)
    }

    fn ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|i| (*i).to_owned()).collect()
    }

    /// A policy names a target's folder (`group`), or a folder with every folder
    /// below it (`groups`), and a folder that starts the same isn't it.
    #[test]
    fn a_policy_names_a_target_s_folder() {
        let policy = Policy::parse(
            with(
                "@id(\"floor-3-no-shell\") forbid (principal, action == Salsa::Action::\"shell.run\", resource)
                   when { resource.groups.contains(\"floor-3\") };
                 @id(\"east-read\") @hold(\"confirm\") permit (principal, action == Salsa::Action::\"file.read\", resource)
                   when { resource.group == \"floor-3/east\" };",
            )
            .as_bytes(),
        )
        .unwrap();
        let in_group = |group: &str| Resource {
            group: group.into(),
            ..target(&[])
        };
        assert_eq!(in_group("a/b/c").groups(), ["a/b/c", "a/b", "a"]);
        assert!(in_group("").groups().is_empty());
        let a = agent("connector");
        let ls = Call {
            command: "ls".into(),
            ..Call::default()
        };
        for (group, verdict) in [
            ("floor-3", Verdict::Deny),
            ("floor-3/east", Verdict::Deny),
            ("floor-30", Verdict::Allow),
            ("", Verdict::Allow),
        ] {
            let d = policy
                .decide(&a, Action::ShellRun, &in_group(group), &ls)
                .unwrap();
            assert_eq!(d.verdict, verdict, "{group:?}");
        }
        let read = |group: &str| {
            policy
                .decide(&a, Action::FileRead, &in_group(group), &Call::default())
                .unwrap()
                .verdict
        };
        assert_eq!(read("floor-3/east"), Verdict::Hold);
        assert_eq!(read("floor-3"), Verdict::Allow);
    }

    /// Approver role: a determining permit annotated `@hold("approver")` holds the call for an
    /// approver, beside a `@hold("confirm")` too; a hold by `confirm` alone is the user's, and an
    /// allow or a deny asks for no one.
    #[test]
    fn a_hold_for_an_approver_is_told_apart() {
        let policy = Policy::parse(
            with(
                "@id(\"second-person\") @hold(\"approver\")
                 permit (principal, action == Salsa::Action::\"shell.run\", resource)
                   when { resource.tags.contains(\"db\") };
                 @id(\"no-drop\") forbid (principal, action == Salsa::Action::\"shell.run\", resource)
                   when { context.command like \"drop *\" };",
            )
            .as_bytes(),
        )
        .unwrap();
        let a = agent("connector");
        let decided = |tags: &[&str], command: &str| {
            let call = Call {
                command: command.into(),
                ..Call::default()
            };
            let d = policy
                .decide(&a, Action::ShellRun, &target(tags), &call)
                .unwrap();
            (d.verdict, d.holds, d.for_approver)
        };
        assert_eq!(
            decided(&["db"], "ls"),
            (Verdict::Hold, ids(&["second-person"]), true)
        );
        assert_eq!(
            decided(&["db", "prod"], "ls"),
            (Verdict::Hold, ids(&["confirm-prod", "second-person"]), true),
            "an approver's hold wins over the user's"
        );
        assert_eq!(
            decided(&["prod"], "ls"),
            (Verdict::Hold, ids(&["confirm-prod"]), false)
        );
        assert_eq!(decided(&[], "ls"), (Verdict::Allow, Vec::new(), false));
        assert_eq!(
            decided(&["db"], "drop all"),
            (Verdict::Deny, Vec::new(), false)
        );
    }

    /// require_observer: a determining permit annotated `@require_observer` makes an allow, or a
    /// hold, one for a watched session only, and names itself; a deny names none. The annotation
    /// takes no value, and goes on a permit.
    #[test]
    fn a_permit_requires_an_observer() {
        let policy = Policy::parse(
            with(
                "@id(\"watched-prod\") @require_observer
                 permit (principal, action in [Salsa::Action::\"pointer\", Salsa::Action::\"shell.run\"], resource)
                   when { resource.tags.contains(\"prod\") };
                 @id(\"no-rm\") forbid (principal, action == Salsa::Action::\"shell.run\", resource)
                   when { context.command like \"rm *\" };",
            )
            .as_bytes(),
        )
        .unwrap();
        let a = agent("connector");
        let decided = |action, tags: &[&str], command: &str| {
            let call = Call {
                command: command.into(),
                ..Call::default()
            };
            let d = policy.decide(&a, action, &target(tags), &call).unwrap();
            (d.verdict, d.observers)
        };
        // Allowed, and held (the built-in holds a command on prod): both for a watched session.
        assert_eq!(
            decided(Action::Pointer, &["prod"], ""),
            (Verdict::Hold, ids(&["watched-prod"]))
        );
        assert_eq!(
            decided(Action::ShellRun, &["prod"], "ls"),
            (Verdict::Hold, ids(&["watched-prod"]))
        );
        // Another action, or a target the permit doesn't match: no observer.
        assert_eq!(
            decided(Action::Observe, &["prod"], ""),
            (Verdict::Allow, Vec::new())
        );
        assert_eq!(
            decided(Action::Pointer, &[], ""),
            (Verdict::Allow, Vec::new())
        );
        // A forbid wins, and its decision asks for no one.
        assert_eq!(
            decided(Action::ShellRun, &["prod"], "rm -rf /"),
            (Verdict::Deny, Vec::new())
        );

        assert_eq!(
            refusal(&with(
                "@id(\"o1\") @require_observer(\"admin\") permit (principal, action, resource);"
            )),
            ["policy o1: @require_observer takes no value, on a permit"]
        );
        assert_eq!(
            refusal(&with(
                "@id(\"o2\") @require_observer forbid (principal, action, resource);"
            )),
            ["policy o2: @require_observer takes no value, on a permit"]
        );
    }

    /// A decision on a thread with little stack left still evaluates every policy: Cedar skips
    /// one that finds less than 100 KiB free, which would drop a hold.
    #[test]
    fn decisions_hold_on_a_short_stack() {
        let decided = std::thread::Builder::new()
            .stack_size(160 * 1024)
            .spawn(|| {
                let built_in = Policy::built_in();
                decide(
                    &built_in,
                    &agent("dev"),
                    Action::ShellRun,
                    &["prod"],
                    &Call::default(),
                )
            })
            .unwrap()
            .join()
            .unwrap();
        assert_eq!(decided, (Verdict::Hold, ids(&["allow", "confirm-prod"])));
    }

    /// `@hold("grace")` holds with a grace (`@grace`, 5 s without one,
    /// the longest of several), a confirmation among the holds makes it one, and a bad `@grace`
    /// is refused.
    #[test]
    fn a_grace_hold_holds_for_its_grace() {
        let policy = Policy::parse(
            with(
                "@id(\"grace-mail\") @hold(\"grace\") @grace(\"12s\")
                 permit (principal, action == Salsa::Action::\"keyboard\", resource)
                 when { resource.tags.contains(\"mail\") };
                 @id(\"grace-any-key\") @hold(\"grace\")
                 permit (principal, action == Salsa::Action::\"keyboard\", resource);
                 @id(\"grace-click\") @hold(\"grace\") @grace(\"30s\")
                 permit (principal, action == Salsa::Action::\"pointer\", resource);",
            )
            .as_bytes(),
        )
        .unwrap();
        let held = |action, tags: &[&str]| {
            let d = policy
                .decide(&agent("client"), action, &target(tags), &Call::default())
                .unwrap();
            (d.verdict, d.holds, d.grace_ms)
        };
        assert_eq!(
            held(Action::Keyboard, &[]),
            (Verdict::Hold, ids(&["grace-any-key"]), Some(5_000))
        );
        assert_eq!(
            held(Action::Keyboard, &["mail"]),
            (
                Verdict::Hold,
                ids(&["grace-any-key", "grace-mail"]),
                Some(12_000)
            )
        );
        assert_eq!(
            held(Action::Pointer, &[]),
            (Verdict::Hold, ids(&["grace-click"]), Some(30_000))
        );
        // A confirmation among the holds: no grace.
        assert_eq!(
            held(Action::Keyboard, &["prod"]),
            (Verdict::Hold, ids(&["confirm-prod", "grace-any-key"]), None)
        );
        // An approver's hold among them (approver role) is one too, an approver's.
        let both = Policy::parse(
            with(
                "@id(\"grace-any-key\") @hold(\"grace\")
                 permit (principal, action == Salsa::Action::\"keyboard\", resource);
                 @id(\"second-person\") @hold(\"approver\")
                 permit (principal, action == Salsa::Action::\"keyboard\", resource)
                 when { resource.tags.contains(\"db\") };",
            )
            .as_bytes(),
        )
        .unwrap();
        let d = both
            .decide(
                &agent("client"),
                Action::Keyboard,
                &target(&["db"]),
                &Call::default(),
            )
            .unwrap();
        assert_eq!(
            (d.verdict, d.holds, d.grace_ms, d.for_approver),
            (
                Verdict::Hold,
                ids(&["grace-any-key", "second-person"]),
                None,
                true
            )
        );
        // An allow and a deny have none; a confirmation alone neither.
        assert_eq!(held(Action::Observe, &[]), (Verdict::Allow, ids(&[]), None));
        let built_in = Policy::built_in();
        let d = built_in
            .decide(
                &agent("dev"),
                Action::ShellRun,
                &target(&["prod"]),
                &Call::default(),
            )
            .unwrap();
        assert_eq!((d.verdict, d.grace_ms), (Verdict::Hold, None));

        for (bad, problem) in [
            (
                "@grace(\"0s\")",
                "@grace must be a number of seconds from 1 to 30, as \"5s\"",
            ),
            (
                "@grace(\"31s\")",
                "@grace must be a number of seconds from 1 to 30, as \"5s\"",
            ),
            (
                "@grace(\"5\")",
                "@grace must be a number of seconds from 1 to 30, as \"5s\"",
            ),
            (
                "@grace(\"+5s\")",
                "@grace must be a number of seconds from 1 to 30, as \"5s\"",
            ),
        ] {
            assert_eq!(
                refusal(&with(&format!(
                    "@id(\"g\") @hold(\"grace\") {bad} permit (principal, action, resource);"
                ))),
                [format!("policy g: {problem}")]
            );
        }
        assert_eq!(
            refusal(&with(
                "@id(\"g\") @grace(\"5s\") permit (principal, action, resource);"
            )),
            ["policy g: @grace goes only with @hold(\"grace\")"]
        );
        assert_eq!(
            refusal(&with(
                "@id(\"g\") @hold(\"confirm\") @grace(\"5s\") permit (principal, action, resource);"
            )),
            ["policy g: @grace goes only with @hold(\"grace\")"]
        );
        assert_eq!(
            refusal(&with(
                "@id(\"g\") @hold(\"grace\") forbid (principal, action, resource);"
            )),
            ["policy g: @hold must be \"confirm\" or \"approver\", on a permit (or \"grace\")"]
        );
    }

    /// A desktop act's window is `context.window`, so a
    /// hold by the window's title holds a click and a key alike there, and nothing elsewhere.
    #[test]
    fn a_hold_by_window_holds_any_act_in_it() {
        let policy = Policy::parse(
            with(
                "@id(\"confirm-submit\") @hold(\"confirm\")
                 permit (principal, action in [Salsa::Action::\"pointer\", Salsa::Action::\"keyboard\"], resource)
                 when { context.window like \"Submit CHG* · Change desk*\" };",
            )
            .as_bytes(),
        )
        .unwrap();
        let act = |command: &str, window: &str| Call {
            command: command.into(),
            window: window.into(),
            ..Call::default()
        };
        let a = agent("client");
        let submit = "Submit CHG0001 for approval · Change desk - Chromium";
        for (action, command) in [
            (Action::Pointer, "click 640,500 left x1"),
            (Action::Keyboard, "key ctrl+Return"),
        ] {
            assert_eq!(
                decide(&policy, &a, action, &[], &act(command, submit)),
                (Verdict::Hold, ids(&["allow", "confirm-submit"])),
                "{command}"
            );
            for elsewhere in [
                "CHG0001: Deploy payments 4.2.0 · Change desk - Chromium",
                "",
            ] {
                assert_eq!(
                    decide(&policy, &a, action, &[], &act(command, elsewhere)),
                    (Verdict::Allow, ids(&["allow"])),
                    "{command} in {elsewhere:?}"
                );
            }
        }
        // Only an act has a window.
        assert_eq!(
            decide(&policy, &a, Action::ShellRun, &[], &act("ls", submit)),
            (Verdict::Allow, ids(&["allow"]))
        );
    }

    /// The admins' guide's policy for sign-in pages, as it is written there: it is valid, and on
    /// such a page typing is denied and a press waits for the person, alone and beside the
    /// built-in's permits.
    #[test]
    fn the_guide_s_sign_in_policy_holds_a_press_and_denies_typing() {
        let guide = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/guides/admin.md"
        ))
        .unwrap();
        let recipe = guide
            .split_once("### Sign-in pages")
            .and_then(|(_, rest)| rest.split_once("```cedar\n"))
            .and_then(|(_, rest)| rest.split_once("```"))
            .unwrap()
            .0;
        let policy = Policy::parse(with(recipe).as_bytes()).unwrap();
        let a = agent("run");
        let on = |action: Action, window: &str| {
            let call = Call {
                command: "click 640,500 left x1".into(),
                window: window.into(),
                ..Call::default()
            };
            decide(&policy, &a, action, &[], &call).0
        };
        for page in [
            "Sign in · Stock - Chromium",
            "Log in to Mail — Mozilla Firefox",
        ] {
            assert_eq!(on(Action::Keyboard, page), Verdict::Deny, "{page}");
            assert_eq!(on(Action::Pointer, page), Verdict::Hold, "{page}");
        }
        for elsewhere in ["Items · Stock - Chromium", ""] {
            assert_eq!(on(Action::Keyboard, elsewhere), Verdict::Allow);
            assert_eq!(on(Action::Pointer, elsewhere), Verdict::Allow);
        }
    }

    #[test]
    fn policy_matrix_decides_by_class_tag_and_principal() {
        let built_in = Policy::built_in();
        let input = Call::default();
        let signal = Call {
            signal: "INT".into(),
            ..Call::default()
        };
        // The built-in's table, for every kind of agent.
        for kind in ["dev", "service", "client", "connector"] {
            let a = agent(kind);
            // A desktop's pointer and keyboard too.
            for action in [
                Action::ShellRun,
                Action::SecretSudo,
                Action::FileWrite,
                Action::Pointer,
                Action::Keyboard,
            ] {
                assert_eq!(
                    decide(&built_in, &a, action, &["prod"], &input),
                    (Verdict::Hold, ids(&["allow", "confirm-prod"])),
                    "{kind} {action:?}"
                );
            }
            assert_eq!(
                decide(&built_in, &a, Action::ShellWrite, &["eu", "prod"], &input),
                (Verdict::Hold, ids(&["allow", "confirm-prod-input"]))
            );
            for (action, call) in [
                (Action::ShellWrite, &signal),
                (Action::FileRead, &input),
                (Action::SessionOpen, &input),
                (Action::Observe, &input),
            ] {
                assert_eq!(
                    decide(&built_in, &a, action, &["prod"], call),
                    (Verdict::Allow, ids(&["allow"])),
                    "{kind} {action:?}"
                );
            }
            // On any other target, every action is allow, but a message to a person,
            // which is held everywhere.
            for action in Action::ALL {
                for tags in [&[][..], &["staging"][..], &["prod"][..]] {
                    if action == Action::PersonMessage {
                        assert_eq!(
                            decide(&built_in, &a, action, tags, &input),
                            (Verdict::Hold, ids(&["allow", "confirm-message"])),
                            "{kind} {tags:?}"
                        );
                    } else if action == Action::SecretType {
                        // A vault secret typed into a desktop is held everywhere.
                        assert_eq!(
                            decide(&built_in, &a, action, tags, &input),
                            (Verdict::Hold, ids(&["allow", "confirm-secret-type"])),
                            "{kind} {tags:?}"
                        );
                    } else if tags.is_empty() || tags == ["staging"] {
                        assert_eq!(
                            decide(&built_in, &a, action, tags, &input),
                            (Verdict::Allow, ids(&["allow"]))
                        );
                    }
                }
            }
        }

        // A custom policy.
        let custom = Policy::parse(
            with(
                "@id(\"no-rm\") forbid (principal, action == Salsa::Action::\"shell.run\", resource)
                   when { context.command like \"*rm -rf*\" };
                 @id(\"etc\") @hold(\"confirm\") permit (principal, action == Salsa::Action::\"file.read\", resource)
                   when { context.path like \"/etc/*\" };
                 @id(\"no-svc\") forbid (principal, action == Salsa::Action::\"file.write\", resource)
                   when { principal.kind == \"service\" };
                 @id(\"no-ci\") forbid (principal, action == Salsa::Action::\"secret.sudo\", resource)
                   when { principal.name == \"ci-bot\" };
                 @id(\"no-mallory\") forbid (principal, action, resource)
                   when { principal.user == \"mallory@example.test\" };
                 @id(\"cimd-read-only\") forbid (principal, action == Salsa::Action::\"file.write\", resource)
                   when { principal.assurance == \"cimd\" };
                 @id(\"no-pci\") forbid (principal, action, resource)
                   when { resource.tags.contains(\"pci\") && action != Salsa::Action::\"session.open\" };
                 @id(\"no-tty\") forbid (principal, action == Salsa::Action::\"shell.run\", resource)
                   when { context.tty && context.command == \"top\" };
                 @id(\"no-vault\") forbid (principal, action, resource) when { context.secret_ref == \"root\" };",
            )
            .as_bytes(),
        )
        .unwrap();
        let run = |cmd: &str| Call {
            command: cmd.into(),
            ..Call::default()
        };
        let path = |p: &str| Call {
            path: p.into(),
            ..Call::default()
        };
        let connector = agent("connector");
        // A forbid by command pattern.
        assert_eq!(
            decide(
                &custom,
                &connector,
                Action::ShellRun,
                &[],
                &run("sudo rm -rf /")
            ),
            (Verdict::Deny, ids(&["no-rm"]))
        );
        assert_eq!(
            decide(&custom, &connector, Action::ShellRun, &[], &run("ls")),
            (Verdict::Allow, ids(&["allow"]))
        );
        // A forbid wins over a hold: the forbids are the determining policies.
        assert_eq!(
            decide(
                &custom,
                &connector,
                Action::ShellRun,
                &["prod"],
                &run("rm -rf /x")
            ),
            (Verdict::Deny, ids(&["no-rm"]))
        );
        // A hold by path.
        assert_eq!(
            decide(
                &custom,
                &connector,
                Action::FileRead,
                &[],
                &path("/etc/shadow")
            ),
            (Verdict::Hold, ids(&["allow", "etc"]))
        );
        assert_eq!(
            decide(&custom, &connector, Action::FileRead, &[], &path("/home/a")),
            (Verdict::Allow, ids(&["allow"]))
        );
        // By the principal's kind, name, user and assurance.
        assert_eq!(
            decide(
                &custom,
                &agent("service"),
                Action::FileWrite,
                &[],
                &path("/tmp/x")
            ),
            (Verdict::Deny, ids(&["no-svc"]))
        );
        assert_eq!(
            decide(
                &custom,
                &agent("service"),
                Action::SecretSudo,
                &[],
                &run("id")
            ),
            (Verdict::Deny, ids(&["no-ci"]))
        );
        assert_eq!(
            decide(&custom, &agent("dev"), Action::SecretSudo, &[], &run("id")),
            (Verdict::Allow, ids(&["allow"]))
        );
        let mut mallory = agent("connector");
        mallory.user = "mallory@example.test".into();
        assert_eq!(
            decide(
                &custom,
                &mallory,
                Action::SessionOpen,
                &[],
                &Call::default()
            ),
            (Verdict::Deny, ids(&["no-mallory"]))
        );
        assert_eq!(
            decide(
                &custom,
                &agent("client"),
                Action::FileWrite,
                &[],
                &path("/tmp/x")
            ),
            (Verdict::Deny, ids(&["cimd-read-only"]))
        );
        assert_eq!(
            decide(
                &custom,
                &agent("connector"),
                Action::FileWrite,
                &[],
                &path("/tmp/x")
            ),
            (Verdict::Allow, ids(&["allow"]))
        );
        // By tag.
        assert_eq!(
            decide(
                &custom,
                &connector,
                Action::FileRead,
                &["pci"],
                &path("/tmp/x")
            ),
            (Verdict::Deny, ids(&["no-pci"]))
        );
        assert_eq!(
            decide(
                &custom,
                &connector,
                Action::SessionOpen,
                &["pci"],
                &Call::default()
            ),
            (Verdict::Allow, ids(&["allow"]))
        );
        // tty and secret_ref.
        let top = Call {
            command: "top".into(),
            tty: true,
            ..Call::default()
        };
        assert_eq!(
            decide(&custom, &connector, Action::ShellRun, &[], &top),
            (Verdict::Deny, ids(&["no-tty"]))
        );
        let root = Call {
            command: "id".into(),
            secret_ref: "root".into(),
            ..Call::default()
        };
        assert_eq!(
            decide(&custom, &agent("dev"), Action::SecretSudo, &[], &root),
            (Verdict::Deny, ids(&["no-vault"]))
        );
        // Several determining policies, sorted, once each.
        assert_eq!(
            decide(
                &custom,
                &agent("service"),
                Action::FileWrite,
                &["pci"],
                &path("/x")
            ),
            (Verdict::Deny, ids(&["no-pci", "no-svc"]))
        );
        // Text in the call is data, never policy: quotes and wildcards in it change nothing.
        assert_eq!(
            decide(
                &custom,
                &connector,
                Action::ShellRun,
                &[],
                &run("echo \"*\" ); permit")
            ),
            (Verdict::Allow, ids(&["allow"]))
        );

        // An empty policy denies with no ids.
        let empty = Policy::parse(b"").unwrap();
        for action in Action::ALL {
            assert_eq!(
                decide(&empty, &connector, action, &["prod"], &Call::default()),
                (Verdict::Deny, Vec::new())
            );
        }
    }

    /// The schema has the three desktop classes, the built-in holds
    /// `pointer` and `keyboard` on `prod` and nothing else new, and `observe` isn't held.
    #[test]
    fn policy_knows_the_desktop_classes() {
        let names: Vec<&str> = Action::ALL.iter().map(|a| a.as_str()).collect();
        assert_eq!(
            names,
            [
                "session.open",
                "shell.run",
                "secret.sudo",
                "shell.write",
                "file.read",
                "file.write",
                "observe",
                "pointer",
                "keyboard",
                "person.message",
                "secret.type",
                // The agent's marks, which the built-in allows.
                "annotate",
                // A person's Ask, which the built-in allows.
                "guide.ask"
            ]
        );
        let schema = SCHEMA;
        assert!(
            schema.contains(
                "action \"session.open\", \"shell.run\", \"secret.sudo\", \"shell.write\", \
                 \"file.read\", \"file.write\", \"observe\", \"pointer\", \"keyboard\", \
                 \"person.message\", \"secret.type\", \"annotate\", \"guide.ask\""
            ),
            "{schema}"
        );
        assert!(schema.contains("\"ssh\", \"vnc\" or \"rdp\""), "{schema}");
        // A policy that names the classes validates.
        Policy::parse(
            with(
                "@id(\"no-typing\") forbid (principal, action == Salsa::Action::\"keyboard\", resource)
                   when { context.command like \"*rm -rf*\" };
                 @id(\"seen\") permit (principal, action == Salsa::Action::\"observe\", resource);",
            )
            .as_bytes(),
        )
        .unwrap();
        let built_in = Policy::built_in();
        // The ids: confirm-message and confirm-secret-type among them, and nothing else is new.
        assert_eq!(
            built_in.ids(),
            [
                "allow",
                "confirm-prod",
                "confirm-prod-input",
                "confirm-message",
                "confirm-secret-type"
            ]
        );
        let click = Call {
            command: "click 960,540 left x1".into(),
            ..Call::default()
        };
        for kind in ["dev", "service", "client", "connector"] {
            let a = agent(kind);
            for action in [Action::Pointer, Action::Keyboard] {
                assert_eq!(
                    decide(&built_in, &a, action, &["prod"], &click),
                    (Verdict::Hold, ids(&["allow", "confirm-prod"])),
                    "{kind} {action:?}"
                );
                assert_eq!(
                    decide(&built_in, &a, action, &["staging"], &click),
                    (Verdict::Allow, ids(&["allow"]))
                );
            }
            assert_eq!(
                decide(&built_in, &a, Action::Observe, &["prod"], &Call::default()),
                (Verdict::Allow, ids(&["allow"])),
                "{kind}"
            );
            // Nor are the agent's marks, which never reach the target.
            let marks = Call {
                command: "circle 961,512 225x67 \"Sign in\"".into(),
                ..Call::default()
            };
            assert_eq!(
                decide(&built_in, &a, Action::Annotate, &["prod"], &marks),
                (Verdict::Allow, ids(&["allow"])),
                "{kind}"
            );
        }
    }

    /// `secret.type`'s context names the secret and its field, so
    /// that a policy can allow one secret into one part of one target's screen, or forbid it.
    #[test]
    fn a_policy_reads_a_secret_type_s_ref_and_region() {
        let policy = Policy::parse(
            ("@id(\"login-field\") permit (principal, action == Salsa::Action::\"secret.type\", resource)
                   when { context.secret_ref == \"otp\" && context.region.x >= 400 && context.region.x < 700
                          && context.region.width <= 300 };
                 @id(\"no-root\") forbid (principal, action == Salsa::Action::\"secret.type\", resource)
                   when { context.secret_ref == \"root\" };")
            .as_bytes(),
        )
        .unwrap();
        let typed = |name: &str, x: u32, width: u32| Call {
            command: format!("type_secret \"{name}\""),
            secret_ref: name.into(),
            region: Area {
                x,
                y: 300,
                width,
                height: 32,
            },
            ..Call::default()
        };
        let a = agent("connector");
        let at = |call: &Call| decide(&policy, &a, Action::SecretType, &[], call);
        assert_eq!(
            at(&typed("otp", 500, 240)),
            (Verdict::Allow, ids(&["login-field"]))
        );
        assert_eq!(at(&typed("otp", 100, 240)), (Verdict::Deny, Vec::new()));
        assert_eq!(at(&typed("otp", 500, 900)), (Verdict::Deny, Vec::new()));
        assert_eq!(
            at(&typed("root", 500, 240)),
            (Verdict::Deny, ids(&["no-root"]))
        );
        // Every other action's region is all 0.
        assert_eq!(Call::default().region, Area::default());
    }

    /// `secret.type`'s context names the field template
    /// that matched, so that a policy holds it for a person except where one did.
    #[test]
    fn a_policy_lets_a_secret_type_go_without_a_hold_only_under_a_template() {
        // The built-in, its hold of secret.type lifted where the template login-otp matched (as
        // docs/agent-reference.md's example).
        let held = "permit (principal, action == Salsa::Action::\"secret.type\", resource);";
        assert!(BUILT_IN.contains(held));
        let text = BUILT_IN.replace(
            held,
            "permit (principal, action == Salsa::Action::\"secret.type\", resource)
             unless { resource == Salsa::Target::\"vnc-a\" && context.template == \"login-otp\" };",
        );
        let policy = Policy::parse(text.as_bytes()).unwrap();
        let typed = |template: &str| Call {
            secret_ref: "otp".into(),
            template: template.into(),
            ..Call::default()
        };
        let a = agent("dev");
        let at = |on: &str, call: &Call| {
            let resource = Resource {
                name: on.into(),
                ..target(&[])
            };
            let d = policy
                .decide(&a, Action::SecretType, &resource, call)
                .unwrap();
            (d.verdict, d.policies)
        };
        assert_eq!(
            at("vnc-a", &typed("login-otp")),
            (Verdict::Allow, ids(&["allow"]))
        );
        for (target, template) in [("vnc-a", ""), ("vnc-a", "other"), ("vnc-b", "login-otp")] {
            assert_eq!(
                at(target, &typed(template)),
                (Verdict::Hold, ids(&["allow", "confirm-secret-type"])),
                "{target} {template:?}"
            );
        }
        // The built-in holds it, template or not; and every other action's template is "".
        assert_eq!(
            decide(
                &Policy::built_in(),
                &a,
                Action::SecretType,
                &[],
                &typed("login-otp")
            )
            .0,
            Verdict::Hold
        );
        assert_eq!(Call::default().template, "");
    }

    /// `docs/agent-reference.md`'s example policy decides as its comments say: on pci targets, only a
    /// registered app acts, and claude.ai (`cimd`) and Claude Code (`loopback`) only read.
    #[test]
    fn homelab_example_policy_decides_as_documented() {
        let doc = include_str!("../../../docs/agent-reference.md");
        let start = doc.find("// No agent wipes a directory anywhere.").unwrap();
        let example = &doc[start..start + doc[start..].find("```").unwrap()];
        let policy = Policy::parse(with(example).as_bytes()).unwrap();
        let run = Call {
            command: "uname -a".into(),
            ..Call::default()
        };
        for assurance in ["cimd", "loopback"] {
            let mut app = agent("client");
            app.assurance = assurance.into();
            assert_eq!(
                decide(&policy, &app, Action::ShellRun, &["pci"], &run),
                (Verdict::Deny, ids(&["apps-read-only-on-pci"])),
                "{assurance}"
            );
            assert_eq!(
                decide(&policy, &app, Action::FileRead, &["pci"], &Call::default()),
                (Verdict::Allow, ids(&["allow"])),
                "{assurance}"
            );
            // On a desktop: it sees the screen, and uses neither pointer nor keyboard.
            let click = Call {
                command: "click 10,10 left x1".into(),
                ..Call::default()
            };
            assert_eq!(
                decide(&policy, &app, Action::Observe, &["pci"], &Call::default()),
                (Verdict::Allow, ids(&["allow"])),
                "{assurance}"
            );
            for action in [Action::Pointer, Action::Keyboard] {
                assert_eq!(
                    decide(&policy, &app, action, &["pci"], &click),
                    (Verdict::Deny, ids(&["apps-read-only-on-pci"])),
                    "{assurance} {action:?}"
                );
            }
        }
        let mut registered = agent("client");
        registered.assurance = "registered".into();
        for a in [registered, agent("connector"), agent("dev")] {
            assert_eq!(
                decide(&policy, &a, Action::ShellRun, &["pci"], &run),
                (Verdict::Allow, ids(&["allow"])),
                "{}",
                a.kind
            );
        }
        let etc = Call {
            path: "/etc/hosts".into(),
            ..Call::default()
        };
        assert_eq!(
            decide(&policy, &agent("connector"), Action::FileWrite, &[], &etc),
            (Verdict::Hold, ids(&["allow", "confirm-etc"]))
        );
        let rm = Call {
            command: "rm -rf /srv".into(),
            ..Call::default()
        };
        assert_eq!(
            decide(&policy, &agent("dev"), Action::ShellRun, &[], &rm),
            (Verdict::Deny, ids(&["no-rm-rf"]))
        );
    }

    fn target_input(name: &str, tags: &[&str]) -> crate::inventory::TargetInput {
        crate::inventory::TargetInput {
            group: None,
            client: false,
            client_of: None,
            name: name.into(),
            kind: crate::inventory::TargetKind::Ssh,
            host: Some("10.9.8.7".into()),
            port: Some(22),
            url: None,
            headers: Vec::new(),
            user: "u".into(),
            host_key_sha256: Some("SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg".into()),
            host_ca: None,
            max_sessions: None,
            sudo_path: None,
            password_ref: None,
            osc52: None,
            osc8_schemes: None,
            roles: vec!["ops".into()],
            tags: tags.iter().map(|t| (*t).to_owned()).collect(),
            cert_sha256: None,
            cert_ca: None,
            clipboard: None,
            clipboard_max_bytes: None,
            clipboard_formats: None,
            clipboard_max_image_bytes: None,
            files: None,
            files_via: None,
            class: None,
            audio: None,
            session_hosts: Vec::new(),
            rdp_login: Default::default(),
        }
    }

    /// A policy may hold a character outside ASCII between its tokens (Cedar's grammar takes
    /// any Unicode space there): a rename reads past it, and renames as it does any policy.
    #[test]
    fn a_rename_reads_a_policy_with_a_space_outside_ascii() {
        let text = "permit(principal, action, resource\u{a0}== Salsa::Target::\"old\");";
        Policy::parse(text.as_bytes()).expect("Cedar takes a no-break space between tokens");
        assert_eq!(
            renamed_target(text, "old", "new").as_deref(),
            Some("permit(principal, action, resource\u{a0}== Salsa::Target::\"new\");")
        );
        assert_eq!(renamed_target(text, "other", "new"), None);
    }

    #[test]
    fn store_holds_policies_and_tags() {
        use crate::db::Connection;
        use crate::store::DB_FILE;
        let dir = tempfile::tempdir().unwrap();

        // A version 8 database, with a target and its role, becomes version 11: its rows kept, its
        // target's tags [], no policy stored.
        let v8 = dir.path().join("v8");
        {
            std::fs::create_dir_all(&v8).unwrap();
            let conn = Connection::open(v8.join(DB_FILE)).unwrap();
            crate::store::sqlite_at(&conn, 8);
            conn.execute_batch(
                "INSERT INTO targets (name, kind, host, port, user, host_key_sha256, \
                   max_sessions, sudo_path, osc52, osc8_schemes, source, created_at, updated_at) \
                   VALUES ('old-ssh', 'ssh', '127.0.0.1', 22, 'u', 'SHA256:x', 10, \
                   '/usr/bin/sudo', 'deny', '[]', 'cli', 1, 1);
                 INSERT INTO target_roles VALUES ('old-ssh', 'ops');
                 INSERT INTO audit VALUES (1, '{}', zeroblob(32));",
            )
            .unwrap();
        }
        let old = Store::open(&v8).unwrap();
        assert_eq!(old.version().unwrap(), crate::store::SCHEMA_VERSION);
        let listed = old.list_targets().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].roles, ["ops"]);
        assert!(listed[0].target.tags.is_empty());
        let count = |s: &Store, table: &str| -> i64 {
            s.conn
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!((count(&old, "audit"), count(&old, "policies")), (1, 0));
        assert_eq!(old.policy().unwrap(), None, "the built-in is in force");
        drop(old);

        // Versions 1, 2…, each with policy.set and the hash of the policy before it.
        let state = dir.path().join("state");
        let mut store = Store::open(&state).unwrap().audited_as("cli:1000".into());
        let one = with(
            "@id(\"no-rm\") forbid (principal, action, resource) when { context.command like \"*rm*\" };",
        );
        let (v, h1) = store.set_policy(&one, 1_793_880_000).unwrap();
        assert_eq!((v, h1.as_str()), (1, sha256_hex(one.as_bytes()).as_str()));
        let (v, h2) = store.set_policy("", 1_793_880_001).unwrap();
        assert_eq!((v, h2.as_str()), (2, sha256_hex(b"").as_str()));
        let (v, h3) = store.set_policy(BUILT_IN, 1_793_880_002).unwrap();
        assert_eq!((v, h3), (3, sha256_hex(BUILT_IN.as_bytes())));
        assert_eq!(
            store.policy().unwrap(),
            Some(Stored {
                version: 3,
                sha256: sha256_hex(BUILT_IN.as_bytes()),
                text: BUILT_IN.into(),
                set_at: 1_793_880_002,
                set_by: "cli:1000".into(),
            })
        );
        assert_eq!(count(&store, "policies"), 3, "older versions stay");
        let sets: Vec<serde_json::Value> = store
            .audit_entries(0)
            .unwrap()
            .into_iter()
            .filter(|e| e.action == "policy.set")
            .map(|e| {
                assert_eq!(
                    (e.actor.as_str(), e.subject.as_str()),
                    ("cli:1000", "policy")
                );
                e.detail
            })
            .collect();
        let built_in = sha256_hex(BUILT_IN.as_bytes());
        assert_eq!(
            sets,
            [
                serde_json::json!({"version": 1, "sha256": h1, "previous": built_in}),
                serde_json::json!({"version": 2, "sha256": h2, "previous": h1}),
                serde_json::json!({"version": 3, "sha256": built_in, "previous": h2}),
            ]
        );
        // An unaudited store (the edge's) can't set one.
        assert!(Store::open(&state).unwrap().set_policy("", 1).is_err());

        // The tag rules: sorted, once each, at most 16, each like a name; --tag in each message.
        let entry = target_input("t1", &["prod", "pci", "prod"])
            .check()
            .unwrap();
        assert_eq!(entry.target.tags, ["pci", "prod"]);
        let sixteen: Vec<String> = (1..=16).map(|i| format!("t{i}")).collect();
        let refs: Vec<&str> = sixteen.iter().map(String::as_str).collect();
        assert_eq!(
            target_input("t1", &refs).check().unwrap().target.tags.len(),
            16
        );
        let mut seventeen = refs.clone();
        seventeen.push("t17");
        for bad in [
            &["Prod"][..],
            &[""][..],
            &["-x"][..],
            &[&"a".repeat(64) as &str][..],
            &seventeen[..],
        ] {
            let err = target_input("t1", bad).check().unwrap_err();
            assert!(err.contains("--tag"), "{bad:?}: {err}");
        }

        // target.added's tags, stored and read back; --replace replaces them, none clearing them.
        store.add_target(&entry, false, 1_793_880_003).unwrap();
        assert_eq!(store.target("t1").unwrap().unwrap().tags, ["pci", "prod"]);
        let stored: String = store
            .conn
            .query_row("SELECT tags FROM targets WHERE name = 't1'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(stored, r#"["pci","prod"]"#);
        store
            .add_target(
                &target_input("t1", &[]).check().unwrap(),
                true,
                1_793_880_004,
            )
            .unwrap();
        assert!(store.target("t1").unwrap().unwrap().tags.is_empty());
        let added: Vec<serde_json::Value> = store
            .audit_entries(0)
            .unwrap()
            .into_iter()
            .filter(|e| e.action == "target.added")
            .map(|e| e.detail)
            .collect();
        assert_eq!(
            added,
            [
                serde_json::json!({"replaced": false, "host": "10.9.8.7", "port": 22, "user": "u",
                    "roles": ["ops"], "tags": ["pci", "prod"]}),
                serde_json::json!({"replaced": true, "host": "10.9.8.7", "port": 22, "user": "u",
                    "roles": ["ops"], "tags": []}),
            ]
        );
    }
}
