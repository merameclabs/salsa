//! The kill log (store version 10): a kill or a lift of an agent a row, never
//! deleted. An agent is killed while its newest row is a kill.
//!
//! - **Writers:** `salsa agent kill` and `lift` (`by` `cli:UID`), and the edge for the page's
//!   kills and lifts (`by` the user's `u-…`, or `dev`). Each row commits with its audit entry,
//!   `agent.killed` or `agent.lifted`, by `by`.
//! - **Applying:** the edge applies each row once, then sets its `done_at`, and a kill's
//!   `outcome` ([`Outcome`]), once.
//! - Times are Unix seconds.

use crate::db::{OptionalExtension, TransactionBehavior, params};
use anyhow::{Context, Result};
use serde_json::json;

use crate::audit::{self, Event};
use crate::store::{Store, rfc3339};

/// A kill's reason: at most this many characters, none a control character.
pub const MAX_REASON_CHARS: usize = 200;

/// What a row does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Kill,
    Lift,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Kill => "kill",
            Self::Lift => "lift",
        }
    }
}

/// What enforcing a kill did: the sessions it closed, the running jobs it stopped,
/// and the targets where it couldn't stop jobs, sorted. The row's `outcome` holds it as
/// `{"sessions", "jobs", "unreached"}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    pub sessions: u64,
    pub jobs: u64,
    pub unreached: Vec<String>,
}

/// One row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KillRow {
    /// The kill's number, `kill` in the API, the CLI and the audit.
    pub seq: i64,
    /// The agent's id.
    pub principal: String,
    pub action: Action,
    pub at: i64,
    /// `cli:UID`, a user's `u-…`, or `dev`.
    pub by: String,
    /// A kill's reason; `""` for none, and for a lift.
    pub reason: String,
    /// When an edge applied it.
    pub done_at: Option<i64>,
    /// A kill's, once it is enforced.
    pub outcome: Option<Outcome>,
}

impl KillRow {
    /// KILL in the agents API and `salsa agent killed --json`: exactly `{"kill", "at", "by",
    /// "reason", "done_at", "sessions", "jobs", "unreached"}`.
    pub fn to_json(&self) -> serde_json::Value {
        let outcome = self.outcome.as_ref();
        json!({
            "kill": self.seq,
            "at": rfc3339(self.at),
            "by": self.by,
            "reason": self.reason,
            "done_at": self.done_at.map(rfc3339),
            "sessions": outcome.map(|o| o.sessions),
            "jobs": outcome.map(|o| o.jobs),
            "unreached": outcome.map_or(&[][..], |o| &o.unreached),
        })
    }
}

/// What [`Store::kill`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Killed {
    /// The new kill.
    New(KillRow),
    /// The agent was killed already: the kill in force. Nothing was stored.
    Already(KillRow),
}

/// What [`Store::lift`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lifted {
    /// The agent isn't killed.
    NotKilled,
    /// The kill in force wasn't made by the lifter the caller named: nothing was stored.
    NotTheirs(KillRow),
    /// The kill lifted, and the lift's row.
    Lifted { kill: KillRow, lift: KillRow },
}

/// Refuses a `reason` that isn't a kill's, with why.
pub fn check_reason(reason: &str) -> Result<(), String> {
    if reason.chars().count() > MAX_REASON_CHARS || reason.chars().any(char::is_control) {
        return Err(format!(
            "--reason is at most {MAX_REASON_CHARS} characters, with no control characters"
        ));
    }
    Ok(())
}

/// What an agent id names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentKind {
    Dev,
    Service,
    Client,
    Connector,
    /// An agent run Salsa started (Agents in the app): `ru-…/for:u-…`, `ru-…/for:dev`, or an
    /// embedder's (the embed kit) `ru-…/for:sp-…`.
    Run,
}

impl AgentKind {
    /// The policy schema's word for it (`Agent.kind`): `dev`, `service`, `client`, `connector`
    /// or `run`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dev => "dev",
            Self::Service => "service",
            Self::Client => "client",
            Self::Connector => "connector",
            Self::Run => "run",
        }
    }
}

/// The kind of agent `id` has the form of: `dev`, `sp-…`, `mc-…/for:u-…`, `ct-…/for:u-…`, or a
/// run's `ru-…/for:u-…`, `ru-…/for:sp-…` or `ru-…/for:dev`, each `…` 24 lowercase hex.
pub fn agent_form(id: &str) -> Option<AgentKind> {
    if id == "dev" {
        return Some(AgentKind::Dev);
    }
    if crate::is_id(id, "sp-") {
        return Some(AgentKind::Service);
    }
    let (actor, user) = salsa_ipc::keys::split_composite(id)?;
    if crate::is_id(actor, "ru-")
        && (user == "dev" || crate::is_id(user, "u-") || crate::is_id(user, "sp-"))
    {
        return Some(AgentKind::Run);
    }
    if !crate::is_id(user, "u-") {
        return None;
    }
    if crate::is_id(actor, "mc-") {
        Some(AgentKind::Client)
    } else if crate::is_id(actor, "ct-") {
        Some(AgentKind::Connector)
    } else {
        None
    }
}

/// The refusal of an id that isn't an agent's form.
pub fn not_an_agent(id: &str) -> String {
    format!("{id} isn't an agent: dev, sp-…, mc-…/for:u-…, ct-…/for:u-… or ru-…/for:u-…")
}

/// The refusal of a well-formed id that names nothing.
pub fn no_agent(id: &str) -> String {
    format!("no agent {id}")
}

const COLUMNS: &str = "seq, principal, action, at, by, reason, done_at, outcome";

fn row_of(r: &crate::db::Row<'_>) -> crate::db::Result<KillRow> {
    let bad = |i: usize, what: &str| {
        crate::db::Error::FromSqlConversionFailure(
            i,
            crate::db::types::Type::Text,
            format!("a kill row's {what}").into(),
        )
    };
    let action = match r.get::<_, String>(2)?.as_str() {
        "kill" => Action::Kill,
        "lift" => Action::Lift,
        _ => return Err(bad(2, "action")),
    };
    let outcome = match r.get::<_, Option<String>>(7)? {
        None => None,
        Some(text) => Some(serde_json::from_str(&text).map_err(|_| bad(7, "outcome"))?),
    };
    Ok(KillRow {
        seq: r.get(0)?,
        principal: r.get(1)?,
        action,
        at: r.get(3)?,
        by: r.get(4)?,
        reason: r.get(5)?,
        done_at: r.get(6)?,
        outcome,
    })
}

/// `principal`'s newest row.
fn newest(conn: &crate::db::Connection, principal: &str) -> Result<Option<KillRow>> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT {COLUMNS} FROM kills WHERE principal = ?1 ORDER BY seq DESC LIMIT 1"
        ))?
        .query_row(params![principal], row_of)
        .optional()?)
}

/// `principal`'s kill in force: its newest row, when that is a kill.
fn in_force(conn: &crate::db::Connection, principal: &str) -> Result<Option<KillRow>> {
    Ok(newest(conn, principal)?.filter(|r| r.action == Action::Kill))
}

fn insert(
    conn: &crate::db::Connection,
    principal: &str,
    action: Action,
    by: &str,
    reason: &str,
    now: i64,
) -> Result<KillRow> {
    Ok(conn
        .prepare_cached(&format!(
            "INSERT INTO kills (principal, action, at, by, reason) VALUES (?1, ?2, ?3, ?4, ?5) \
             RETURNING {COLUMNS}"
        ))?
        .query_row(params![principal, action.as_str(), now, by, reason], row_of)?)
}

impl Store {
    /// Whether the agent id `id` names an agent: `dev`; an existing service
    /// principal; a client and a user that both exist; a connector token of that user; or a run
    /// kept of that user's, or of that service principal's while it exists. `Err` is the
    /// refusal's message.
    pub fn check_agent(&self, id: &str) -> Result<Result<AgentKind, String>> {
        let Some(kind) = agent_form(id) else {
            return Ok(Err(not_an_agent(id)));
        };
        let exists = |sql: &str, args: &[&str]| -> Result<bool> {
            Ok(self
                .conn
                .prepare_cached(sql)?
                .query_row(crate::db::params_from_iter(args), |_| Ok(()))
                .optional()?
                .is_some())
        };
        let (actor, user) = salsa_ipc::keys::split_composite(id).unwrap_or((id, ""));
        let found = match kind {
            AgentKind::Dev => true,
            AgentKind::Service => exists("SELECT 1 FROM service_principals WHERE id = ?1", &[id])?,
            AgentKind::Client => exists(
                "SELECT 1 FROM oauth_clients c, users u WHERE c.id = ?1 AND u.id = ?2",
                &[actor, user],
            )?,
            AgentKind::Connector => exists(
                "SELECT 1 FROM connector_tokens WHERE id = ?1 AND user_id = ?2",
                &[actor, user],
            )?,
            // An embedder's run: its service principal exists too (one removed has no runs to
            // stop, and no name to give).
            AgentKind::Run if user.starts_with("sp-") => exists(
                "SELECT 1 FROM runs r, service_principals p WHERE r.id = ?1 AND r.owner = ?2 \
                 AND p.id = ?2",
                &[actor, user],
            )?,
            // A run (Agents in the app): one the edge keeps, of that user's.
            AgentKind::Run => exists(
                "SELECT 1 FROM runs WHERE id = ?1 AND owner = ?2",
                &[actor, user],
            )?,
        };
        Ok(if found { Ok(kind) } else { Err(no_agent(id)) })
    }

    /// A name people know the agent `id` by (Agents' access), if it still exists: `dev`; a service
    /// principal's name; a hosted client's name, or a connector token's, then ` for ` and the
    /// email of the user it acts for (their id when they have none); an agent run's `agent run
    /// ru-…` then ` for ` and that email, or the name of the service principal it is an
    /// embedder's run of.
    pub fn agent_label(&self, id: &str) -> Result<Option<String>> {
        let Some(kind) = agent_form(id) else {
            return Ok(None);
        };
        let one = |sql: &str, args: &[&str]| -> Result<Option<String>> {
            Ok(self
                .conn
                .prepare_cached(sql)?
                .query_row(crate::db::params_from_iter(args), |r| r.get(0))
                .optional()?)
        };
        let (actor, user) = salsa_ipc::keys::split_composite(id).unwrap_or((id, ""));
        let name = match kind {
            AgentKind::Dev => return Ok(Some("dev".to_owned())),
            AgentKind::Service => {
                return one("SELECT name FROM service_principals WHERE id = ?1", &[id]);
            }
            AgentKind::Client => one("SELECT name FROM oauth_clients WHERE id = ?1", &[actor])?,
            AgentKind::Connector => one(
                "SELECT name FROM connector_tokens WHERE id = ?1 AND user_id = ?2",
                &[actor, user],
            )?,
            AgentKind::Run if user == "dev" => return Ok(Some(format!("agent run {actor}"))),
            AgentKind::Run if user.starts_with("sp-") => {
                let name = one("SELECT name FROM service_principals WHERE id = ?1", &[user])?;
                return Ok(name.map(|name| format!("agent run {actor} for {name}")));
            }
            AgentKind::Run => Some(format!("agent run {actor}")),
        };
        let Some(name) = name else { return Ok(None) };
        let email = self
            .conn
            .prepare_cached("SELECT email FROM users WHERE id = ?1")?
            .query_row(params![user], |r| r.get::<_, Option<String>>(0))
            .optional()?
            .flatten();
        Ok(Some(format!(
            "{name} for {}",
            email.as_deref().unwrap_or(user)
        )))
    }

    /// Kills `principal`, by `by`, unless a kill is in force: the row and `agent.killed` (actor
    /// `by`) commit in one transaction.
    pub fn kill(&mut self, principal: &str, by: &str, reason: &str, now: i64) -> Result<Killed> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(row) = in_force(&tx, principal)? {
            return Ok(Killed::Already(row));
        }
        let row = insert(&tx, principal, Action::Kill, by, reason, now)?;
        let event = Event::AgentKilled {
            kill: row.seq,
            reason: reason.to_owned(),
        };
        audit::append(&tx, by, principal, &event, now)?;
        tx.commit()?;
        Ok(Killed::New(row))
    }

    /// Lifts `principal`'s kill in force, by `by`: the row and `agent.lifted` (actor `by`) commit
    /// in one transaction. With `only_by`, a kill made by anyone else isn't lifted.
    pub fn lift(
        &mut self,
        principal: &str,
        by: &str,
        only_by: Option<&str>,
        now: i64,
    ) -> Result<Lifted> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(kill) = in_force(&tx, principal)? else {
            return Ok(Lifted::NotKilled);
        };
        if only_by.is_some_and(|who| who != kill.by) {
            return Ok(Lifted::NotTheirs(kill));
        }
        let lift = insert(&tx, principal, Action::Lift, by, "", now)?;
        audit::append(
            &tx,
            by,
            principal,
            &Event::AgentLifted { kill: kill.seq },
            now,
        )?;
        tx.commit()?;
        Ok(Lifted::Lifted { kill, lift })
    }

    /// `principal`'s kill in force, if any.
    pub fn kill_in_force(&self, principal: &str) -> Result<Option<KillRow>> {
        in_force(&self.conn, principal)
    }

    /// The kills in force, oldest first.
    pub fn kills_in_force(&self) -> Result<Vec<KillRow>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM kills k WHERE action = 'kill' AND seq = \
                 (SELECT max(seq) FROM kills WHERE principal = k.principal) ORDER BY seq"
            ))?
            .query_map([], row_of)?
            .collect::<crate::db::Result<_>>()?)
    }

    /// The rows after `seq`, oldest first: the edge's poll.
    pub fn kill_rows_after(&self, seq: i64) -> Result<Vec<KillRow>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM kills WHERE seq > ?1 ORDER BY seq"
            ))?
            .query_map(params![seq], row_of)?
            .collect::<crate::db::Result<_>>()?)
    }

    /// The row `seq`, if it exists.
    pub fn kill_row(&self, seq: i64) -> Result<Option<KillRow>> {
        Ok(self
            .conn
            .prepare_cached(&format!("SELECT {COLUMNS} FROM kills WHERE seq = ?1"))?
            .query_row(params![seq], row_of)
            .optional()?)
    }

    /// The newest row's `seq`, 0 when there is none.
    pub fn kills_last_seq(&self) -> Result<i64> {
        Ok(self
            .conn
            .prepare_cached("SELECT coalesce(max(seq), 0) FROM kills")?
            .query_row([], |r| r.get(0))?)
    }

    /// The lifts with no `done_at`, oldest first: the edge's start gives them one.
    pub fn lifts_undone(&self) -> Result<Vec<KillRow>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM kills WHERE action = 'lift' AND done_at IS NULL ORDER BY seq"
            ))?
            .query_map([], row_of)?
            .collect::<crate::db::Result<_>>()?)
    }

    /// Row `seq` was applied at `done_at`, with a kill's `outcome`. Each is set once: whether
    /// this call set them.
    pub fn kill_done(&mut self, seq: i64, done_at: i64, outcome: Option<&Outcome>) -> Result<bool> {
        let outcome = outcome.map(serde_json::to_string).transpose()?;
        Ok(self
            .conn
            .prepare_cached(
                "UPDATE kills SET done_at = ?2, outcome = ?3 WHERE seq = ?1 AND done_at IS NULL",
            )?
            .execute(params![seq, done_at, outcome])
            .context("the kill log")?
            == 1)
    }
}

#[cfg(test)]
mod tests {
    use crate::db::Connection;

    use super::*;
    use crate::store::DB_FILE;

    const SP: &str = "sp-00000000000000000000000a";
    const U: &str = "u-00000000000000000000000b";
    const MC: &str = "mc-00000000000000000000000c";
    const CT: &str = "ct-00000000000000000000000d";
    const RU: &str = "ru-00000000000000000000000e";
    const RU_DEV: &str = "ru-00000000000000000000000f";
    const RU_SP: &str = "ru-000000000000000000000010";
    const RU_GONE: &str = "ru-000000000000000000000011";
    const SP_GONE: &str = "sp-0000000000000000000000ee";

    fn count(store: &Store, sql: &str) -> i64 {
        store.conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn entries(store: &Store) -> Vec<(String, String, String, serde_json::Value)> {
        store
            .audit_entries(0)
            .unwrap()
            .into_iter()
            .map(|e| (e.actor, e.action, e.subject, e.detail))
            .collect()
    }

    #[test]
    fn store_holds_kills() {
        let dir = tempfile::tempdir().unwrap();

        // A version 9 database, with a job record, becomes version 11: its rows kept, the kill log
        // empty.
        let v9 = dir.path().join("v9");
        {
            std::fs::create_dir_all(&v9).unwrap();
            let conn = Connection::open(v9.join(DB_FILE)).unwrap();
            crate::store::sqlite_at(&conn, 9);
            conn.execute_batch(
                "INSERT INTO jobs VALUES ('j-1', 'dev-ssh', 'dev', '', 1);
                 INSERT INTO audit VALUES (1, '{}', zeroblob(32));",
            )
            .unwrap();
        }
        let old = Store::open(&v9).unwrap();
        assert_eq!(old.version().unwrap(), crate::store::SCHEMA_VERSION);
        assert_eq!(count(&old, "SELECT count(*) FROM jobs"), 1);
        assert_eq!(count(&old, "SELECT count(*) FROM audit"), 1);
        assert_eq!(count(&old, "SELECT count(*) FROM kills"), 0);
        assert_eq!(old.jobs_of("dev").unwrap()[0].job, "j-1");
        drop(old);

        let mut store = Store::open(&dir.path().join("state")).unwrap();
        store
            .execute_batch(&format!(
                "INSERT INTO service_principals VALUES ('{SP}', 'ci', '{{}}', 'jkt', 1);
                 INSERT INTO users (id, issuer, subject, email, email_verified, name, created_at, \
                   last_login_at) VALUES ('{U}', 'https://idp.example', 's', 'a@example.test', 1, \
                   NULL, 1, 1);
                 INSERT INTO oauth_clients VALUES ('{MC}', 'app', 'registered', 'App', '[]', 1, 1, 1);
                 INSERT INTO connector_tokens VALUES ('{CT}', zeroblob(32), '{U}', 'demo', 'aud', \
                   '[]', '[]', 1, 4102444800, NULL);
                 INSERT INTO runs (id, owner, spec, state, tokens, created_at, unread) VALUES \
                   ('{RU}', '{U}', '{{}}', 'running', 0, 1, '[]'), \
                   ('{RU_DEV}', 'dev', '{{}}', 'done', 0, 1, '[]'), \
                   ('{RU_SP}', '{SP}', '{{}}', 'running', 0, 1, '[]'), \
                   ('{RU_GONE}', '{SP_GONE}', '{{}}', 'running', 0, 1, '[]');"
            ))
            .unwrap();

        // The agent id's rules: the forms, then what each names.
        let other_u = "u-0000000000000000000000ff";
        for (id, want) in [
            ("dev", Ok(AgentKind::Dev)),
            (SP, Ok(AgentKind::Service)),
            (&format!("{MC}/for:{U}"), Ok(AgentKind::Client)),
            (&format!("{CT}/for:{U}"), Ok(AgentKind::Connector)),
            (
                "sp-0000000000000000000000ff",
                Err(no_agent("sp-0000000000000000000000ff")),
            ),
            (
                &format!("{MC}/for:{other_u}"),
                Err(no_agent(&format!("{MC}/for:{other_u}"))),
            ),
            (
                &format!("{CT}/for:{other_u}"),
                Err(no_agent(&format!("{CT}/for:{other_u}"))),
            ),
            (
                &format!("mc-0000000000000000000000ff/for:{U}"),
                Err(no_agent(&format!("mc-0000000000000000000000ff/for:{U}"))),
            ),
            // A run is one kept, for its own user (the dev user's too); a well-formed id that
            // names none is no agent.
            (&format!("{RU}/for:{U}"), Ok(AgentKind::Run)),
            (&format!("{RU_DEV}/for:dev"), Ok(AgentKind::Run)),
            (
                &format!("{RU}/for:{other_u}"),
                Err(no_agent(&format!("{RU}/for:{other_u}"))),
            ),
            (
                &format!("{RU}/for:dev"),
                Err(no_agent(&format!("{RU}/for:dev"))),
            ),
            (
                "ru-0000000000000000000000ff/for:dev",
                Err(no_agent("ru-0000000000000000000000ff/for:dev")),
            ),
            // An embedder's run (the embed kit): one kept of that service principal's, while
            // the principal exists.
            (&format!("{RU_SP}/for:{SP}"), Ok(AgentKind::Run)),
            (
                &format!("{RU_SP}/for:{U}"),
                Err(no_agent(&format!("{RU_SP}/for:{U}"))),
            ),
            (
                &format!("{RU}/for:{SP}"),
                Err(no_agent(&format!("{RU}/for:{SP}"))),
            ),
            (
                &format!("{RU_GONE}/for:{SP_GONE}"),
                Err(no_agent(&format!("{RU_GONE}/for:{SP_GONE}"))),
            ),
        ] {
            assert_eq!(store.check_agent(id).unwrap(), want, "{id}");
        }
        for id in [
            "nope",
            "sp-xyz",
            U,
            MC,
            "DEV",
            &format!("dev/for:{U}"),
            &format!("{CT}/for:nope"),
            &format!("{SP}/for:{U}"),
            &format!("{U}/for:{U}"),
            &format!("{CT}/for:{U}/for:{U}"),
            &format!("{RU_SP}/for:sp-xyz"),
            &format!("{RU_SP}/for:{MC}"),
            &format!("{SP}/for:{SP}"),
        ] {
            assert_eq!(
                store.check_agent(id).unwrap(),
                Err(not_an_agent(id)),
                "{id}"
            );
        }
        // The names people know agents by: a run's is `agent run ru-…`, for its person's email
        // or its service principal's name; a removed principal's run has none.
        for (id, want) in [
            ("dev".to_owned(), Some("dev".to_owned())),
            (SP.to_owned(), Some("ci".to_owned())),
            (
                format!("{CT}/for:{U}"),
                Some("demo for a@example.test".into()),
            ),
            (
                format!("{RU}/for:{U}"),
                Some(format!("agent run {RU} for a@example.test")),
            ),
            (
                format!("{RU_DEV}/for:dev"),
                Some(format!("agent run {RU_DEV}")),
            ),
            (
                format!("{RU_SP}/for:{SP}"),
                Some(format!("agent run {RU_SP} for ci")),
            ),
            (format!("{RU_GONE}/for:{SP_GONE}"), None),
            ("nope".to_owned(), None),
        ] {
            assert_eq!(store.agent_label(&id).unwrap(), want, "{id}");
        }
        assert_eq!(
            not_an_agent("x"),
            "x isn't an agent: dev, sp-…, mc-…/for:u-…, ct-…/for:u-… or ru-…/for:u-…"
        );

        // A kill's reason.
        assert!(check_reason(&"é".repeat(200)).is_ok());
        assert!(check_reason("").is_ok());
        for bad in [
            "x".repeat(201),
            "a\nb".into(),
            "a\tb".into(),
            "a\u{7f}".into(),
        ] {
            assert_eq!(
                check_reason(&bad).unwrap_err(),
                "--reason is at most 200 characters, with no control characters"
            );
        }

        // A kill: its row and its entry, together.
        assert_eq!(store.kills_last_seq().unwrap(), 0);
        let Killed::New(k1) = store.kill(SP, "cli:1000", "runaway", 100).unwrap() else {
            panic!("a new kill");
        };
        assert_eq!(
            k1,
            KillRow {
                seq: 1,
                principal: SP.into(),
                action: Action::Kill,
                at: 100,
                by: "cli:1000".into(),
                reason: "runaway".into(),
                done_at: None,
                outcome: None,
            }
        );
        assert_eq!(
            entries(&store),
            [(
                "cli:1000".into(),
                "agent.killed".into(),
                SP.into(),
                json!({"kill": 1, "reason": "runaway"})
            )]
        );
        assert_eq!(store.kill_in_force(SP).unwrap(), Some(k1.clone()));
        assert_eq!(store.kill_in_force("dev").unwrap(), None);

        // A second kill stores nothing and answers the first.
        assert_eq!(
            store.kill(SP, "u-x", "", 101).unwrap(),
            Killed::Already(k1.clone())
        );
        assert_eq!(count(&store, "SELECT count(*) FROM kills"), 1);
        assert_eq!(entries(&store).len(), 1);

        // Another agent's kill; the kills in force, oldest first.
        let Killed::New(k2) = store.kill("dev", "dev", "", 102).unwrap() else {
            panic!("a new kill");
        };
        assert_eq!(store.kills_in_force().unwrap(), [k1.clone(), k2.clone()]);
        assert_eq!(store.kill_rows_after(1).unwrap(), std::slice::from_ref(&k2));
        assert_eq!(store.kills_last_seq().unwrap(), 2);

        // done_at and outcome are set once.
        let outcome = Outcome {
            sessions: 2,
            jobs: 3,
            unreached: vec!["lab-ssh".into()],
        };
        assert!(store.kill_done(1, 103, Some(&outcome)).unwrap());
        assert!(!store.kill_done(1, 104, None).unwrap());
        let done = store.kill_row(1).unwrap().unwrap();
        assert_eq!((done.done_at, done.outcome), (Some(103), Some(outcome)));
        assert_eq!(
            count(
                &store,
                "SELECT count(*) FROM kills WHERE outcome = '{\"sessions\":2,\"jobs\":3,\"unreached\":[\"lab-ssh\"]}'"
            ),
            1
        );

        // A lift: only the killer may lift with only_by; it ends the kill, with its entry.
        assert_eq!(
            store.lift(SP, "u-x", Some("u-x"), 105).unwrap(),
            Lifted::NotTheirs(store.kill_row(1).unwrap().unwrap())
        );
        assert_eq!(count(&store, "SELECT count(*) FROM kills"), 2);
        let Lifted::Lifted { kill, lift } = store.lift(SP, "cli:1000", None, 106).unwrap() else {
            panic!("a lift");
        };
        assert_eq!(kill.seq, 1);
        assert_eq!(
            (
                lift.seq,
                lift.action,
                lift.by.as_str(),
                lift.reason.as_str(),
                lift.done_at
            ),
            (3, Action::Lift, "cli:1000", "", None)
        );
        assert_eq!(
            entries(&store).last().unwrap(),
            &(
                "cli:1000".into(),
                "agent.lifted".into(),
                SP.into(),
                json!({"kill": 1})
            )
        );
        assert_eq!(store.kill_in_force(SP).unwrap(), None);
        assert_eq!(store.kills_in_force().unwrap(), std::slice::from_ref(&k2));
        assert_eq!(
            store.lift(SP, "cli:1000", None, 107).unwrap(),
            Lifted::NotKilled
        );
        assert_eq!(store.lifts_undone().unwrap(), std::slice::from_ref(&lift));
        assert!(store.kill_done(3, 108, None).unwrap());
        assert!(store.lifts_undone().unwrap().is_empty());

        // The newest row rules: killed again after the lift.
        let Killed::New(k4) = store.kill(SP, "u-x", "", 109).unwrap() else {
            panic!("a new kill");
        };
        assert_eq!(k4.seq, 4);
        assert_eq!(store.kills_in_force().unwrap(), [k2, k4]);
        // The dev lift by dev, with only_by dev.
        assert!(matches!(
            store.lift("dev", "dev", Some("dev"), 110).unwrap(),
            Lifted::Lifted { .. }
        ));
        // Rows are never deleted.
        assert_eq!(count(&store, "SELECT count(*) FROM kills"), 5);

        // Each entry is in its row's transaction: with the write lock held elsewhere, a kill
        // fails whole.
        let other = Store::test_connection(&dir.path().join("state"));
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        store
            .conn
            .busy_timeout(std::time::Duration::from_millis(10))
            .unwrap();
        assert!(store.kill("dev", "dev", "", 111).is_err());
        other.execute_batch("ROLLBACK").unwrap();
        // A failed audit append rolls the row back: a bad audit table.
        store
            .execute_batch("ALTER TABLE audit RENAME TO audit_gone")
            .unwrap();
        assert!(store.kill("dev", "dev", "", 112).is_err());
        store
            .execute_batch("ALTER TABLE audit_gone RENAME TO audit")
            .unwrap();
        assert_eq!(count(&store, "SELECT count(*) FROM kills"), 5);
        assert_eq!(
            count(
                &store,
                "SELECT count(*) FROM audit WHERE entry LIKE '%\"agent.%'"
            ),
            5
        );
    }
}
