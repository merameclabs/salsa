//! The instance's nodes (`docs/design/reliability-and-scale.md`, "Several
//! nodes"): one row each in `nodes`, which its node writes at its start ([`Store::node_start`])
//! and every [`BEAT`] after ([`Store::node_beat`]), and which `salsa node list` and the API's
//! `GET /admin/nodes` read ([`Store::nodes`]).
//!
//! - **A node's name** outlives its restarts: it is kept in its state directory. Its row also
//!   holds an `id`, the state directory's own, so that a second state directory given the same
//!   name is refused while the first's node is live.
//! - **Gone:** a node that stopped cleanly (it says so as it stops: [`Store::node_stopped`]), or
//!   whose row the store's clock says it last wrote more than [`GONE_AFTER`] ago. Both times are the store's (`seen_at` is written as the store's clock reads at the
//!   beat, and compared with the store's clock now), never one machine's against another's. On
//!   SQLite the store's clock is the machine's, and every node of a SQLite store is on that one
//!   machine; on Postgres it is the database server's.
//! - **A clock that is off:** each beat keeps how far the node's wall clock is from the store's
//!   (`clock_offset_ms`). A node more than [`SKEW`] off says so at its start, and the list says so
//!   beside it: a ticket lives for a minute, and one node's is checked by another's clock.
//! - **Another machine:** SQLite's locks hold between the processes of one machine (one kernel)
//!   only. A node that starts on a SQLite store whose other live nodes are on another machine
//!   (another boot id) refuses to, naming `[store] url`, Postgres, which is how nodes on more than
//!   one machine share a store.
//! - **Its key**: each node's own Ed25519 key, which its keys process holds.
//!   Its start writes the public key in `node_keys`, by the node's name, and the other nodes check
//!   its hellos against it ([`crate::trust`]). A node an admin removed ([`Store::node_remove`])
//!   never starts again: its state directory's id and its key's are in `removed_nodes`.
//! - **Given up**: a node silent for long enough is given up by one of the
//!   others, once ([`Store::node_give_up`]): in one transaction its open sessions are closed in
//!   the audit log (`node_lost`), its runs going become the giver's, its agents' sessions' places,
//!   its held calls and its embed sessions are forgotten, and `node_losses` says so. Its beats are
//!   refused from then on ([`Beat::GivenUp`]) until it starts again, which deletes that row.

use std::time::Duration;

use anyhow::{Result, bail};

use crate::db::{Backend, OptionalExtension, TransactionBehavior, params};
use crate::store::{SCHEMA_VERSION, Store};

/// How often a node writes its row.
pub const BEAT: Duration = Duration::from_secs(2);

/// A node not seen for this long is gone.
pub const GONE_AFTER: Duration = Duration::from_secs(15);

/// A node whose clock is further than this from the store's says so.
pub const SKEW: Duration = Duration::from_secs(5);

/// The node `salsa-dev seed`'s live sessions are placed on: rows in the store
/// with no process behind them. No node is named so (a node's name has no dot), and nothing asks
/// it anything: the live sessions' list shows its sessions with no one attached and nothing to
/// watch, and nothing finds them gone.
pub const SEEDED_NODE: &str = "seed.invalid";

/// A node's own public URL ([`Store::node_url`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeUrl {
    /// `https://HOST[:PORT]`, as `[node] url` names it.
    pub url: String,
    /// The SHA-256 of the certificate its QUIC serves now, in lowercase hex; `None` when it serves
    /// no WebTransport.
    pub webtransport: Option<String>,
}

/// What a node's beat found ([`Store::node_beat`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Beat {
    /// Written, at this time by the store's clock (Unix milliseconds).
    Written(i64),
    /// The cluster gave this start of the node up: nothing is written, and
    /// what it held is another node's now.
    GivenUp,
    /// Its row is gone, or another state directory's now: nothing is written.
    Gone,
}

impl Beat {
    /// Whether it was written.
    pub fn written(self) -> bool {
        matches!(self, Self::Written(_))
    }
}

/// What giving up a node tidied, each once, by the node that gave it up.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GivenUp {
    pub node: String,
    /// Its sessions, closed in the audit log `node_lost`.
    pub sessions: Vec<crate::audit::OpenSession>,
    /// Its runs going, which the node that gave it up drives now: their ids, oldest first.
    pub runs: Vec<String>,
    /// Its agents' sessions, whose places are gone: their handles.
    pub agents: Vec<String>,
    /// The held confirmations of the calls parked on it, forgotten: their ids.
    pub approvals: Vec<String>,
    /// Its embed sessions, forgotten on the events stream.
    pub embed_sessions: usize,
}

/// How long the sessions a given-up node held are kept as lost, for a page that comes back to one.
const LOST_KEPT_MS: i64 = 24 * 3600 * 1000;

/// A node as its row says, for a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub name: String,
    /// The address other nodes reach it at, `HOST:PORT`.
    pub address: String,
    /// Its build's version.
    pub version: String,
    /// The store's schema version it reads and writes.
    pub schema_version: i64,
    /// When it started, Unix milliseconds by the store's clock.
    pub started_at_ms: i64,
    /// When it last wrote its row, Unix milliseconds by the store's clock.
    pub seen_at_ms: i64,
    /// How long ago that was, by the store's clock now.
    pub seen_ago_ms: i64,
    /// Stopped, or not seen for [`GONE_AFTER`].
    pub gone: bool,
    /// It stopped cleanly.
    pub stopped: bool,
    /// Its wall clock less the store's, at its last beat.
    pub clock_offset_ms: i64,
    /// The sessions it holds.
    pub sessions: u32,
    /// What its `[budget]` has left: desktops, and encode units.
    pub desktops: u32,
    pub encode_units: u32,
    /// Its node key's id (`nk-…`) and Ed25519 public key: `None` for a node that hasn't started
    /// since its store had keys (version 33).
    pub key: Option<PublicKey>,
    /// The runs going that it drives.
    pub runs: u32,
    /// The Salsa clients whose link it holds.
    pub links: u32,
    /// Its drain, when an admin drained it.
    pub drain: Option<Drain>,
}

/// A node's drain: since when, by whom, and the client streams it carries for
/// other nodes' sessions, as it last wrote it (`None` until its first beat since the drain began).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drain {
    /// Unix milliseconds by the store's clock.
    pub since_ms: i64,
    pub by: String,
    pub carried: Option<u32>,
}

/// What a node is, for a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeState {
    /// Up, taking new sessions, runs and client links.
    Serving,
    /// Up and drained, still holding something: it takes nothing new.
    Draining,
    /// Up and drained, holding nothing: it may be stopped.
    Drained,
    /// Stopped, or not seen for [`GONE_AFTER`].
    Gone,
}

impl NodeState {
    /// Its word in a list, the API's and the CLI's.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Serving => "serving",
            Self::Draining => "draining",
            Self::Drained => "drained",
            Self::Gone => "gone",
        }
    }
}

/// Why a drain was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrainRefused {
    NoSuchNode,
    /// It is the last node serving: drained, it is still the one that opens what reaches it (no
    /// other node can). Drained only when the admin says they know.
    Last,
}

/// An open session as the store places it: on which node, whose, of what kind, on
/// which target, and since when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub session: String,
    /// Its owner: the open's actor.
    pub actor: String,
    /// `terminal`, `desktop` or `agent`.
    pub kind: String,
    pub node: String,
    pub target: String,
    /// An agent's session's handle.
    pub handle: Option<String>,
    /// An embed session's user.
    pub user: Option<String>,
    /// When it opened, Unix seconds.
    pub started: i64,
}

/// A node's public key, as the store keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey {
    /// `nk-` and 16 hex digits.
    pub kid: String,
    /// 32 bytes.
    pub public_key: Vec<u8>,
}

impl Node {
    /// Whether its clock is further than [`SKEW`] from the store's.
    pub fn skewed(&self) -> bool {
        skewed(self.clock_offset_ms)
    }

    /// Whether it is up and takes new sessions, runs and client links: not gone, not drained.
    pub fn serving(&self) -> bool {
        !self.gone && self.drain.is_none()
    }

    /// Serving, draining, drained or gone. Drained is a drained node up that wrote,
    /// since the drain began, that it holds no session, run, client link or carried stream.
    pub fn state(&self) -> NodeState {
        match &self.drain {
            _ if self.gone => NodeState::Gone,
            None => NodeState::Serving,
            Some(d) if d.carried == Some(0) && self.holding().is_empty() => NodeState::Drained,
            Some(_) => NodeState::Draining,
        }
    }

    /// What it still holds, each with its count, for a person: `2 sessions`, `1 run`, `1 client
    /// link`, `1 carried client stream`; empty for nothing.
    pub fn holding(&self) -> Vec<String> {
        let carried = self.drain.as_ref().and_then(|d| d.carried).unwrap_or(0);
        [
            (self.sessions, "session", "sessions"),
            (self.runs, "run", "runs"),
            (self.links, "client link", "client links"),
            (carried, "carried client stream", "carried client streams"),
        ]
        .into_iter()
        .filter(|(n, ..)| *n > 0)
        .map(|(n, one, many)| format!("{n} {}", if n == 1 { one } else { many }))
        .collect()
    }
}

/// Whether a clock `offset_ms` from the store's is further than [`SKEW`].
pub fn skewed(offset_ms: i64) -> bool {
    offset_ms.unsigned_abs() > SKEW.as_millis() as u64
}

/// What a node is now, for its row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Room {
    pub sessions: u32,
    pub desktops: u32,
    pub encode_units: u32,
}

/// A node starting: who it is, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Starting {
    pub name: String,
    /// Its state directory's id.
    pub id: String,
    /// Its machine: the kernel's boot id, unless `--dev` names another.
    pub machine: String,
    pub address: String,
    pub version: String,
    /// Its node key's public key.
    pub key: PublicKey,
}

/// A row as a start reads it: name, id, machine, address, and when it was seen and stopped.
type RowSeen = (String, String, String, String, (i64, i64));

/// What a start found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    /// The node's wall clock less the store's.
    pub clock_offset_ms: i64,
    /// The other nodes that aren't gone.
    pub others: Vec<String>,
}

/// Where an agent session is, and what its owner's list of its sessions says of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentPlace {
    pub handle: String,
    /// Its owner's id.
    pub principal: String,
    /// Its run: `""` for the unnamed one.
    pub run: String,
    pub open_key: Option<String>,
    pub target: String,
    pub idle_ttl_ms: u64,
    /// When it opened, Unix seconds.
    pub created: i64,
}

/// An agent session's card as a person's list reads it: where the session
/// is, whose, when it opened, and what its node last wrote of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCard {
    pub handle: String,
    /// The node that holds it.
    pub node: String,
    /// Its owner's id: the agent's.
    pub principal: String,
    /// When it opened, Unix seconds.
    pub created: i64,
    /// `AgentSession` as its node last wrote it, JSON, less the agent's name.
    pub card: String,
}

/// Unix milliseconds by the store's clock, read on `conn` (a transaction's too: then it is read
/// once the transaction holds what it took, not before).
pub(crate) fn clock_ms(conn: &crate::db::Connection) -> Result<i64> {
    match conn.backend() {
        Backend::Sqlite => Ok(crate::store::now_ms() as i64),
        Backend::Postgres => Ok(conn.query_row(
            "SELECT CAST(EXTRACT(EPOCH FROM clock_timestamp()) * 1000 AS BIGINT)",
            [],
            |r| r.get(0),
        )?),
    }
}

/// [`Store::agent_cards`]' read.
const AGENT_CARDS: &str = "SELECT n.handle, n.node, n.principal, n.created, c.card \
     FROM agent_cards c JOIN agent_nodes n ON n.handle = c.handle \
     WHERE c.person = ?1 ORDER BY n.created, n.handle";

impl Store {
    /// Unix milliseconds by the store's clock: on SQLite, this machine's (every node of a SQLite
    /// store is on it); on Postgres, the database server's.
    pub fn store_clock_ms(&self) -> Result<i64> {
        clock_ms(&self.conn)
    }

    /// Writes `node`'s row at its start, its wall clock reading `clock_ms`: refused when another
    /// state directory's live node has its name, and on SQLite when a live node is on another
    /// machine. A row of the same name that is gone is taken over.
    pub fn node_start(&mut self, node: &Starting, clock_ms: i64) -> Result<Started> {
        let now = self.store_clock_ms()?;
        let sqlite = self.backend() == Backend::Sqlite;
        let name = self.name.clone();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(removed) = crate::trust::removed_in(&tx, &node.id, &node.key.kid)? {
            bail!("{}", removed.refusal());
        }
        let rows: Vec<RowSeen> = tx
            .prepare(
                "SELECT name, id, machine, address, seen_at, stopped_at FROM nodes ORDER BY name",
            )?
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    (r.get(4)?, r.get(5)?),
                ))
            })?
            .collect::<crate::db::Result<_>>()?;
        let mut others = Vec::new();
        for (other, id, machine, address, (seen_at, stopped_at)) in rows {
            let live = stopped_at == 0 && now - seen_at <= GONE_AFTER.as_millis() as i64;
            if other == node.name {
                if id != node.id && live {
                    bail!(
                        "another node named {other:?} (at {address}) is running on this store, \
                         from another state directory: give this one another name ([node] name)"
                    );
                }
                continue;
            }
            if !live {
                continue;
            }
            if sqlite && machine != node.machine {
                bail!(
                    "the store {name} is a SQLite file, and the node {other:?} (at {address}) that \
                     uses it is on another machine: nodes on more than one machine share a \
                     Postgres store, [store] url (a network filesystem is not a way to share a \
                     SQLite file)"
                );
            }
            others.push(other);
        }
        // Nodes of one cluster run the salsa of the versions the store takes (the one before
        // an upgrade under way, and the one after). This node's is one of
        // them, or the store's open refused it; a live node of another is refused beside it, both
        // versions named.
        let (from, to) = crate::store::takes(&tx)?;
        let since = now - GONE_AFTER.as_millis() as i64;
        let other_schema: Option<(String, i64)> = tx
            .query_row(
                "SELECT name, schema_version FROM nodes WHERE name <> ?1 AND stopped_at = 0 \
                   AND seen_at >= ?2 AND (schema_version < ?3 OR schema_version > ?4) \
                 ORDER BY name LIMIT 1",
                params![node.name, since, from, to],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((other, version)) = other_schema {
            bail!(
                "the node {other:?} runs on this store with schema version {version}, and this \
                 salsa's is {SCHEMA_VERSION}: the store takes {}. Upgrade {other:?}, or stop it \
                 (the operator's guide, \"Upgrading a cluster\")",
                crate::store::versions(from, to)
            );
        }
        let offset = clock_ms - now;
        tx.execute(
            "INSERT INTO nodes (name, id, machine, address, version, schema_version, started_at, \
               seen_at, clock_offset_ms, sessions, desktops, encode_units) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, 0, 0, 0) \
             ON CONFLICT (name) DO UPDATE SET id = excluded.id, machine = excluded.machine, \
               address = excluded.address, version = excluded.version, \
               schema_version = excluded.schema_version, started_at = excluded.started_at, \
               seen_at = excluded.seen_at, clock_offset_ms = excluded.clock_offset_ms, \
               sessions = 0, desktops = 0, encode_units = 0, stopped_at = 0",
            params![
                node.name,
                node.id,
                node.machine,
                node.address,
                node.version,
                SCHEMA_VERSION,
                now,
                offset
            ],
        )?;
        tx.execute(
            "INSERT INTO node_keys (name, id, kid, public_key, added_at) VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT (name) DO UPDATE SET id = excluded.id, kid = excluded.kid, \
               public_key = excluded.public_key, added_at = excluded.added_at \
             WHERE node_keys.kid <> excluded.kid OR node_keys.id <> excluded.id",
            params![
                node.name,
                node.id,
                node.key.kid,
                node.key.public_key,
                now
            ],
        )?;
        // Its agent sessions ended with its last run.
        tx.execute(
            "DELETE FROM agent_nodes WHERE node = ?1",
            params![node.name],
        )?;
        // And its opens in progress.
        tx.execute(
            "DELETE FROM agent_claims WHERE node = ?1",
            params![node.name],
        )?;
        // A node the others gave up is a node again: what they took stays
        // theirs.
        tx.execute(
            "DELETE FROM node_losses WHERE name = ?1",
            params![node.name],
        )?;
        // Its clients' links ended with its last run.
        tx.execute(
            "DELETE FROM client_links WHERE node = ?1",
            params![node.name],
        )?;
        tx.commit()?;
        Ok(Started {
            clock_offset_ms: offset,
            others,
        })
    }

    /// Writes the beat of the node `name` (its state directory's `id`): seen now, its clock
    /// reading `clock_ms`, and `room`. Nothing is written when its row is gone or another state
    /// directory's now ([`Beat::Gone`]), or when the cluster gave this start of it up
    /// ([`Beat::GivenUp`]).
    ///
    /// It takes its row's lock and not the store's writer lock, so that a node whose store has
    /// many writers waiting isn't taken for dead. [`Store::node_give_up`] writes the same row
    /// first, so of a beat and a giving up at once one waits for the other: the beat's second
    /// statement then finds the loss, or the giving up finds the node seen.
    pub fn node_beat(&mut self, name: &str, id: &str, clock_ms: i64, room: Room) -> Result<Beat> {
        let now = self.store_clock_ms()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Unlocked)?
            .whole();
        let ours = tx.execute(
            "UPDATE nodes SET seen_at = ?3, clock_offset_ms = ?4, sessions = ?5, desktops = ?6, \
               encode_units = ?7 WHERE name = ?1 AND id = ?2",
            params![
                name,
                id,
                now,
                clock_ms - now,
                room.sessions as i64,
                room.desktops as i64,
                room.encode_units as i64
            ],
        )? == 1;
        if !ours {
            tx.rollback()?;
            return Ok(Beat::Gone);
        }
        // A statement of its own, after the row is held: it reads what a giving up that held the
        // row before has committed, which the first one's snapshot doesn't.
        let given_up = tx
            .query_row(
                "SELECT 1 FROM nodes n JOIN node_losses l ON l.name = n.name \
                 WHERE n.name = ?1 AND l.started_at = n.started_at",
                params![name],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some();
        if given_up {
            tx.rollback()?;
            return Ok(Beat::GivenUp);
        }
        tx.commit()?;
        Ok(Beat::Written(now))
    }

    /// The nodes other than this connection's whose last beat was before `before_ms` (the
    /// store's clock) and that no node gave up yet: each with the start it is in (its
    /// `started_at`), by name. What this node may give up.
    pub fn silent_nodes(&self, before_ms: i64) -> Result<Vec<(String, i64)>> {
        let me = self.node.clone().unwrap_or_default();
        Ok(self
            .conn
            .prepare(
                "SELECT n.name, n.started_at FROM nodes n WHERE n.name <> ?1 AND n.seen_at < ?2 \
                   AND NOT EXISTS (SELECT 1 FROM node_losses l WHERE l.name = n.name) \
                 ORDER BY n.name",
            )?
            .query_map(params![me, before_ms], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<crate::db::Result<_>>()?)
    }

    /// Gives up the node `name` in its start `started_at`, through this connection's node,
    /// if it is still silent since before `before_ms` (the store's clock)
    /// and no node gave it up: one immediate transaction, so that one node of all that try
    /// gives it up, and the rest find it given up. `now` is Unix seconds, for the audit log.
    /// `None` when it wasn't given up here.
    pub fn node_give_up(
        &mut self,
        name: &str,
        started_at: i64,
        before_ms: i64,
        now: i64,
    ) -> Result<Option<GivenUp>> {
        let Some(me) = self.node.clone() else {
            bail!("only a node gives another up");
        };
        if me == name {
            bail!("a node doesn't give itself up");
        }
        let at = self.store_clock_ms()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // A write, though it changes nothing: it holds the node's row until the commit, and is
        // made of what a beat under way leaves, since a beat takes no writer lock.
        let silent = tx.execute(
            "UPDATE nodes SET seen_at = seen_at \
             WHERE name = ?1 AND started_at = ?2 AND seen_at < ?3 \
               AND NOT EXISTS (SELECT 1 FROM node_losses l WHERE l.name = ?1)",
            params![name, started_at, before_ms],
        )? == 1;
        if !silent {
            return Ok(None);
        }
        tx.execute(
            "INSERT INTO node_losses (name, started_at, given_up_at, by_node) \
             VALUES (?1, ?2, ?3, ?4)",
            params![name, started_at, at, me],
        )?;
        let sessions = crate::audit::close_sessions_on(&tx, name, crate::audit::NODE_LOST, now)?;
        tx.execute(
            "DELETE FROM lost_sessions WHERE lost_at < ?1",
            params![at - LOST_KEPT_MS],
        )?;
        {
            let mut lost = tx.prepare_cached(
                "INSERT INTO lost_sessions (session, actor, node, lost_at) \
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT (session) DO NOTHING",
            )?;
            for s in &sessions {
                lost.execute(params![s.session, s.actor, name, at])?;
            }
        }
        let runs = crate::runs::take_runs_in(&tx, name, &me)?;
        let agents: Vec<String> = tx
            .prepare("SELECT handle FROM agent_nodes WHERE node = ?1 ORDER BY handle")?
            .query_map(params![name], |r| r.get(0))?
            .collect::<crate::db::Result<_>>()?;
        tx.execute("DELETE FROM agent_nodes WHERE node = ?1", params![name])?;
        // And its agents' opens in progress.
        tx.execute("DELETE FROM agent_claims WHERE node = ?1", params![name])?;
        // Its Salsa clients' links went with it: each links to another node.
        tx.execute("DELETE FROM client_links WHERE node = ?1", params![name])?;
        let approvals = Store::approvals_forget_in(&tx, name)?;
        let embed_sessions = crate::embed_events::forget_node_in(&tx, name)?;
        tx.commit()?;
        Ok(Some(GivenUp {
            node: name.to_owned(),
            sessions,
            runs,
            agents,
            approvals,
            embed_sessions,
        }))
    }

    /// The owner of the session `session`, when the node that held it is gone:
    /// given up, and the session closed `node_lost` for it (kept a day); or still open in the
    /// audit log, on a node the store says is gone, that no node gave up yet. What a page that
    /// comes back to it is told: that the session ended, and why.
    pub fn lost_session(&self, session: &str) -> Result<Option<String>> {
        let lost = self
            .conn
            .query_row(
                "SELECT actor FROM lost_sessions WHERE session = ?1",
                params![session],
                |r| r.get(0),
            )
            .optional()?;
        if lost.is_some() {
            return Ok(lost);
        }
        let now = self.store_clock_ms()?;
        let open: Option<(String, i64, i64)> = self
            .conn
            .query_row(
                "SELECT o.actor, n.seen_at, n.stopped_at FROM open_sessions o \
                 JOIN session_nodes s ON s.session = o.session JOIN nodes n ON n.name = s.node \
                 WHERE o.session = ?1",
                params![session],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        Ok(open
            .filter(|(_, seen, stopped)| {
                *stopped != 0 || now - seen > GONE_AFTER.as_millis() as i64
            })
            .map(|(actor, _, _)| actor))
    }

    /// The node `name` (its state directory's `id`) stopped cleanly: it is gone at once, its last
    /// beat kept. False when its row is gone or another state directory's.
    pub fn node_stopped(&mut self, name: &str, id: &str) -> Result<bool> {
        let now = self.store_clock_ms()?;
        Ok(self.conn.execute(
            "UPDATE nodes SET stopped_at = ?3, sessions = 0 WHERE name = ?1 AND id = ?2",
            params![name, id, now.max(1)],
        )? == 1)
    }

    /// Whether a node other than this connection's is up.
    pub fn others_up(&self) -> Result<bool> {
        Ok(self.others_up_count()? > 0)
    }

    /// How many nodes other than this connection's are up: what the instance's checks of waiting
    /// runs are shared out by.
    pub fn others_up_count(&self) -> Result<usize> {
        let me = self.node.as_deref().unwrap_or_default();
        Ok(self
            .nodes()?
            .iter()
            .filter(|n| !n.gone && n.name != me)
            .count())
    }

    /// The node `name`'s row, if it has one.
    pub fn node(&self, name: &str) -> Result<Option<Node>> {
        Ok(self.nodes()?.into_iter().find(|n| n.name == name))
    }

    /// Every node, by name, each gone or not by the store's clock now.
    pub fn nodes(&self) -> Result<Vec<Node>> {
        let now = self.store_clock_ms()?;
        let gone_after = GONE_AFTER.as_millis() as i64;
        let count = |v: i64| v.clamp(0, u32::MAX as i64) as u32;
        let mut nodes = self
            .conn
            .prepare(
                "SELECT n.name, n.address, n.version, n.schema_version, n.started_at, n.seen_at, \
                   n.clock_offset_ms, n.sessions, n.desktops, n.encode_units, n.stopped_at, \
                   k.kid, k.public_key, d.since, d.drained_by, d.carried \
                 FROM nodes n LEFT JOIN node_keys k ON k.name = n.name \
                 LEFT JOIN node_drains d ON d.name = n.name ORDER BY n.name",
            )?
            .query_map([], |r| {
                let seen_at: i64 = r.get(5)?;
                let stopped = r.get::<_, i64>(10)? != 0;
                Ok(Node {
                    name: r.get(0)?,
                    address: r.get(1)?,
                    version: r.get(2)?,
                    schema_version: r.get(3)?,
                    started_at_ms: r.get(4)?,
                    seen_at_ms: seen_at,
                    seen_ago_ms: (now - seen_at).max(0),
                    gone: stopped || now - seen_at > gone_after,
                    stopped,
                    clock_offset_ms: r.get(6)?,
                    sessions: count(r.get(7)?),
                    desktops: count(r.get(8)?),
                    encode_units: count(r.get(9)?),
                    key: match (r.get::<_, Option<String>>(11)?, r.get(12)?) {
                        (Some(kid), Some(public_key)) => Some(PublicKey { kid, public_key }),
                        _ => None,
                    },
                    runs: 0,
                    links: 0,
                    drain: match (r.get::<_, Option<i64>>(13)?, r.get(14)?) {
                        (Some(since_ms), Some(by)) => Some(Drain {
                            since_ms,
                            by,
                            carried: r.get::<_, Option<i64>>(15)?.filter(|c| *c >= 0).map(count),
                        }),
                        _ => None,
                    },
                })
            })?
            .collect::<crate::db::Result<Vec<Node>>>()?;
        // The runs going each drives, and the client links each holds.
        let counted = |sql: &str| -> Result<Vec<(String, i64)>> {
            Ok(self
                .conn
                .prepare(sql)?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<crate::db::Result<_>>()?)
        };
        let runs = counted(&format!(
            "SELECT h.node, count(*) FROM run_heads h JOIN runs r ON r.id = h.run \
             WHERE h.node IS NOT NULL AND r.state IN {} GROUP BY h.node",
            crate::runs::GOING_SQL
        ))?;
        let links = counted("SELECT node, count(*) FROM client_links GROUP BY node")?;
        for node in &mut nodes {
            let of = |list: &[(String, i64)]| {
                list.iter()
                    .find(|(n, _)| *n == node.name)
                    .map_or(0, |(_, c)| count(*c))
            };
            node.runs = of(&runs);
            node.links = of(&links);
        }
        Ok(nodes)
    }

    /// Drains the node `name`, as `by`: it takes no new session, run or client
    /// link from now on, and what it holds goes on. The last node serving is drained only with
    /// `last`. Draining a node drained already changes nothing: true when it was serving.
    pub fn node_drain(
        &mut self,
        name: &str,
        by: &str,
        last: bool,
    ) -> Result<std::result::Result<bool, DrainRefused>> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = clock_ms(&tx)?;
        let gone_after = GONE_AFTER.as_millis() as i64;
        // Each node: whether it is up, and whether it is drained.
        let rows: Vec<(String, bool, bool)> = tx
            .prepare(
                "SELECT n.name, n.stopped_at, n.seen_at, d.name IS NOT NULL \
                 FROM nodes n LEFT JOIN node_drains d ON d.name = n.name",
            )?
            .query_map([], |r| {
                let (stopped, seen): (i64, i64) = (r.get(1)?, r.get(2)?);
                Ok((
                    r.get(0)?,
                    stopped == 0 && now - seen <= gone_after,
                    r.get(3)?,
                ))
            })?
            .collect::<crate::db::Result<_>>()?;
        let Some((_, up, drained)) = rows.iter().find(|(n, ..)| n == name) else {
            return Ok(Err(DrainRefused::NoSuchNode));
        };
        if *drained {
            return Ok(Ok(false));
        }
        let serving_others = rows
            .iter()
            .any(|(n, up, drained)| n != name && *up && !drained);
        if *up && !serving_others && !last {
            return Ok(Err(DrainRefused::Last));
        }
        tx.execute(
            "INSERT INTO node_drains (name, since, drained_by, carried) VALUES (?1, ?2, ?3, -1)",
            params![name, now, by],
        )?;
        tx.commit()?;
        Ok(Ok(true))
    }

    /// Puts the node `name` back to serving: `Ok(true)` when it was drained,
    /// `Ok(false)` when it wasn't, `Err` when there is no such node.
    pub fn node_undrain(&mut self, name: &str) -> Result<std::result::Result<bool, DrainRefused>> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let known = tx
            .query_row("SELECT 1 FROM nodes WHERE name = ?1", params![name], |r| {
                r.get::<_, i64>(0)
            })
            .optional()?
            .is_some();
        let was = tx.execute("DELETE FROM node_drains WHERE name = ?1", params![name])? == 1;
        if !known && !was {
            return Ok(Err(DrainRefused::NoSuchNode));
        }
        tx.commit()?;
        Ok(Ok(was))
    }

    /// The node `name`'s part of its beat while drained: writes the client streams
    /// it carries for other nodes' sessions. Whether it is drained: false (and nothing written)
    /// when it serves.
    pub fn node_drain_beat(&mut self, name: &str, carried: u32) -> Result<bool> {
        // A part of the beat: no writer lock either.
        Ok(self.conn.execute_unlocked(
            "UPDATE node_drains SET carried = ?2 WHERE name = ?1",
            params![name, carried as i64],
        )? == 1)
    }

    /// Writes the node `name`'s own public URL, as its start does: `url` and the
    /// SHA-256 of the certificate its QUIC serves now, or with `None` none, for a node whose
    /// `[node] url` names none. Only the row of `name` that is `id`'s (its state directory's) is
    /// written: false when it isn't.
    pub fn node_url_set(&mut self, name: &str, id: &str, url: Option<&NodeUrl>) -> Result<bool> {
        // One row by its key, which its node alone writes; a beat writes it too, so it waits for
        // no writer lock.
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Unlocked)?;
        let ours = tx
            .query_row(
                "SELECT 1 FROM nodes WHERE name = ?1 AND id = ?2",
                params![name, id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some();
        if !ours {
            return Ok(false);
        }
        match url {
            Some(url) => tx.execute(
                "INSERT INTO node_urls (name, url, webtransport) VALUES (?1, ?2, ?3) \
                 ON CONFLICT (name) DO UPDATE SET url = excluded.url, \
                   webtransport = excluded.webtransport",
                params![name, url.url, url.webtransport],
            )?,
            None => tx.execute("DELETE FROM node_urls WHERE name = ?1", params![name])?,
        };
        tx.commit()?;
        Ok(true)
    }

    /// The own public URLs of the nodes up that have one, by name: what a
    /// page's `connect-src` names.
    pub fn node_urls(&self) -> Result<Vec<String>> {
        let now = clock_ms(&self.conn)?;
        Ok(self
            .conn
            .prepare(
                "SELECT u.url FROM node_urls u JOIN nodes n ON n.name = u.name \
                 WHERE n.stopped_at = 0 AND n.seen_at >= ?1 ORDER BY u.name",
            )?
            .query_map(params![now - GONE_AFTER.as_millis() as i64], |r| r.get(0))?
            .collect::<crate::db::Result<_>>()?)
    }

    /// The node `name`'s own public URL, when it has one and is up: what a
    /// ticket for a session it holds names.
    pub fn node_url(&self, name: &str) -> Result<Option<NodeUrl>> {
        let now = clock_ms(&self.conn)?;
        Ok(self
            .conn
            .query_row(
                "SELECT u.url, u.webtransport FROM node_urls u JOIN nodes n ON n.name = u.name \
                 WHERE u.name = ?1 AND n.stopped_at = 0 AND n.seen_at >= ?2",
                params![name, now - GONE_AFTER.as_millis() as i64],
                |r| {
                    Ok(NodeUrl {
                        url: r.get(0)?,
                        webtransport: r.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    /// The node whose open session `session` is, if the store knows.
    pub fn session_node(&self, session: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT node FROM session_nodes WHERE session = ?1",
                params![session],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Places the agent session `place` on this connection's node. A
    /// connection with no node (a CLI's) places nothing.
    pub fn place_agent(&mut self, place: &AgentPlace) -> Result<()> {
        let Some(node) = self.node.clone() else {
            return Ok(());
        };
        self.conn.execute(
            "INSERT INTO agent_nodes (handle, node, principal, run, open_key, target, \
               idle_ttl_ms, created) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
             ON CONFLICT (handle) DO UPDATE SET node = excluded.node, \
               principal = excluded.principal, run = excluded.run, open_key = excluded.open_key, \
               target = excluded.target, idle_ttl_ms = excluded.idle_ttl_ms, \
               created = excluded.created",
            params![
                place.handle,
                node,
                place.principal,
                place.run,
                place.open_key,
                place.target,
                place.idle_ttl_ms as i64,
                place.created
            ],
        )?;
        Ok(())
    }

    /// The agent sessions of the principal whose id is `principal` in `run` that nodes other than
    /// `me` hold, each with its node, oldest first.
    pub fn agents_elsewhere(
        &self,
        principal: &str,
        run: &str,
        me: &str,
    ) -> Result<Vec<(String, AgentPlace)>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT node, handle, principal, run, open_key, target, idle_ttl_ms, created \
                 FROM agent_nodes WHERE principal = ?1 AND run = ?2 AND node <> ?3 \
                 ORDER BY created, handle",
            )?
            .query_map(params![principal, run, me], |r| {
                Ok((
                    r.get(0)?,
                    AgentPlace {
                        handle: r.get(1)?,
                        principal: r.get(2)?,
                        run: r.get(3)?,
                        open_key: r.get(4)?,
                        target: r.get(5)?,
                        idle_ttl_ms: r.get::<_, i64>(6)? as u64,
                        created: r.get(7)?,
                    },
                ))
            })?
            .collect::<crate::db::Result<_>>()?)
    }

    /// The agent session `handle` ended on this connection's node: its place goes (another
    /// node's place of it stays).
    pub fn unplace_agent(&mut self, handle: &str) -> Result<()> {
        let Some(node) = self.node.clone() else {
            return Ok(());
        };
        self.conn.execute(
            "DELETE FROM agent_nodes WHERE handle = ?1 AND node = ?2",
            params![handle, node],
        )?;
        Ok(())
    }

    /// Writes the card of the agent session `handle`, which this connection's node holds, for
    /// `person`'s list. A session that isn't placed here (it ended, or
    /// another node holds it) gets none; a connection with no node writes nothing.
    pub fn card_agent(&mut self, handle: &str, person: &str, card: &str) -> Result<()> {
        let Some(node) = self.node.clone() else {
            return Ok(());
        };
        self.conn.execute(
            "INSERT INTO agent_cards (handle, person, card) \
             SELECT ?1, ?2, ?3 WHERE EXISTS \
               (SELECT 1 FROM agent_nodes WHERE handle = ?1 AND node = ?4) \
             ON CONFLICT (handle) DO UPDATE SET person = excluded.person, card = excluded.card",
            params![handle, person, card, node],
        )?;
        Ok(())
    }

    /// The cards of `person`'s agents' sessions, on every node, oldest first: one read of their
    /// rows, by the index on the person, whatever the number of other sessions.
    pub fn agent_cards(&self, person: &str) -> Result<Vec<AgentCard>> {
        Ok(self
            .conn
            .prepare_cached(AGENT_CARDS)?
            .query_map(params![person], |r| {
                Ok(AgentCard {
                    handle: r.get(0)?,
                    node: r.get(1)?,
                    principal: r.get(2)?,
                    created: r.get(3)?,
                    card: r.get(4)?,
                })
            })?
            .collect::<crate::db::Result<_>>()?)
    }

    /// The node that holds the agent session `handle`, if the store knows.
    pub fn agent_node(&self, handle: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT node FROM agent_nodes WHERE handle = ?1",
                params![handle],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The nodes that hold an agent session of `run` opened with `open_key`, whoever's, sorted:
    /// where an open with that key is carried, to reuse it.
    pub fn agent_key_nodes(&self, run: &str, open_key: &str) -> Result<Vec<String>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT DISTINCT node FROM agent_nodes WHERE open_key = ?1 AND run = ?2 \
                 ORDER BY node",
            )?
            .query_map(params![open_key, run], |r| r.get(0))?
            .collect::<crate::db::Result<_>>()?)
    }

    /// The node whose agent registered the sandbox target `target`, which holds
    /// its header values and password, if the store says.
    pub fn sandbox_node(&self, target: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT node FROM sandbox_nodes WHERE target = ?1",
                params![target],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The open sessions of nodes other than `me`: what another node's live
    /// sessions' list shows of them, from `open_sessions`, `session_nodes` and each one's
    /// `session.opened` entry, oldest open first.
    pub fn sessions_elsewhere(&self, me: &str) -> Result<Vec<Placed>> {
        let mut stmt = self.conn.prepare(
            "SELECT o.session, o.actor, o.kind, n.node, a.entry FROM open_sessions o \
             JOIN session_nodes n ON n.session = o.session \
             JOIN audit a ON a.seq = o.opened_seq \
             WHERE n.node <> ?1 ORDER BY o.opened_seq",
        )?;
        let rows = stmt.query_map(params![me], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;
        let mut placed = Vec::new();
        for row in rows {
            let (session, actor, kind, node, entry) = row?;
            let entry: serde_json::Value = serde_json::from_str(&entry).unwrap_or_default();
            let detail = &entry["detail"];
            let text = |v: &serde_json::Value| v.as_str().map(str::to_owned);
            placed.push(Placed {
                session,
                actor,
                kind,
                node,
                target: text(&detail["target"]).unwrap_or_default(),
                handle: text(&detail["handle"]),
                user: text(&detail["user"]),
                started: entry["at"]
                    .as_str()
                    .and_then(salsa_ipc::time::parse_rfc3339)
                    .unwrap_or(0),
            });
        }
        Ok(placed)
    }

    /// Sets the node `name`'s `seen_at` to `seen_at_ms`: for tests of what a node not seen for a
    /// while is.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_node_seen_for_test(&mut self, name: &str, seen_at_ms: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE nodes SET seen_at = ?2 WHERE name = ?1",
            params![name, seen_at_ms],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::Event;

    fn starting(name: &str, id: &str, machine: &str) -> Starting {
        Starting {
            name: name.into(),
            id: id.into(),
            machine: machine.into(),
            address: format!("127.0.0.1:{}", 8000 + name.len()),
            version: "0.1.0".into(),
            key: PublicKey {
                kid: format!("nk-{id}"),
                public_key: id.as_bytes().to_vec(),
            },
        }
    }

    fn now() -> i64 {
        crate::store::now_ms() as i64
    }

    #[test]
    fn a_node_s_row_is_written_at_its_start_and_each_beat_and_listed() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let started = store
            .node_start(&starting("a", "id-a", "m"), now())
            .unwrap();
        assert!(started.others.is_empty());
        assert!(!skewed(started.clock_offset_ms));
        let room = Room {
            sessions: 2,
            desktops: 3,
            encode_units: 40,
        };
        assert!(store.node_beat("a", "id-a", now(), room).unwrap().written());
        // Another state directory's id writes nothing.
        assert!(
            !store
                .node_beat("a", "id-b", now(), Room::default())
                .unwrap()
                .written()
        );
        let nodes = store.nodes().unwrap();
        assert_eq!(nodes.len(), 1);
        let a = &nodes[0];
        assert_eq!(
            (a.name.as_str(), a.address.as_str(), a.version.as_str()),
            ("a", "127.0.0.1:8001", "0.1.0")
        );
        assert_eq!(a.schema_version, SCHEMA_VERSION);
        assert_eq!((a.sessions, a.desktops, a.encode_units), (2, 3, 40));
        assert!(!a.gone);
        let b = store
            .node_start(&starting("b", "id-b", "m"), now())
            .unwrap();
        assert_eq!(b.others, ["a"]);
        assert_eq!(store.nodes().unwrap().len(), 2);
    }

    /// A node drained is draining while it holds anything, drained once its beat
    /// says it carries nothing and its row holds nothing, and serving again once undrained; the
    /// last node serving is drained only when the admin says they know; a start keeps the drain,
    /// and a removal ends it.
    #[test]
    fn a_node_drains_until_it_holds_nothing_and_the_last_one_only_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        for (n, id) in [("a", "id-a"), ("b", "id-b")] {
            store.node_start(&starting(n, id, "m"), now()).unwrap();
        }
        let state = |store: &Store, n: &str| store.node(n).unwrap().unwrap().state();
        assert_eq!(state(&store, "a"), NodeState::Serving);
        assert_eq!(
            store.node_drain("c", "admin", false).unwrap(),
            Err(DrainRefused::NoSuchNode)
        );
        assert_eq!(
            store.node_undrain("c").unwrap(),
            Err(DrainRefused::NoSuchNode)
        );
        let room = Room {
            sessions: 1,
            ..Room::default()
        };
        store.node_beat("b", "id-b", now(), room).unwrap();
        assert_eq!(store.node_drain("b", "frank", false).unwrap(), Ok(true));
        assert_eq!(
            store.node_drain("b", "frank", false).unwrap(),
            Ok(false),
            "once"
        );
        let b = store.node("b").unwrap().unwrap();
        assert_eq!(b.state(), NodeState::Draining, "no beat since: {b:?}");
        assert_eq!(b.drain.as_ref().unwrap().by, "frank");
        assert!(!b.serving());
        assert_eq!(b.holding(), ["1 session"]);
        assert!(store.node_drain_beat("b", 2).unwrap());
        assert!(!store.node_drain_beat("a", 0).unwrap(), "a serves");
        let b = store.node("b").unwrap().unwrap();
        assert_eq!(b.holding(), ["1 session", "2 carried client streams"]);
        store.node_drain_beat("b", 0).unwrap();
        store
            .node_beat("b", "id-b", now(), Room::default())
            .unwrap();
        assert_eq!(state(&store, "b"), NodeState::Drained);
        // The last node serving: refused, unless the admin knows.
        assert_eq!(
            store.node_drain("a", "frank", false).unwrap(),
            Err(DrainRefused::Last)
        );
        // A start keeps the drain: a node stopped for an upgrade starts draining.
        store.node_stopped("b", "id-b").unwrap();
        assert_eq!(state(&store, "b"), NodeState::Gone);
        assert_eq!(
            store.node_drain("a", "frank", false).unwrap(),
            Err(DrainRefused::Last),
            "b is gone"
        );
        store
            .node_start(&starting("b", "id-b", "m"), now())
            .unwrap();
        assert_eq!(state(&store, "b"), NodeState::Drained);
        assert_eq!(store.node_drain("a", "frank", true).unwrap(), Ok(true));
        assert_eq!(state(&store, "a"), NodeState::Draining);
        assert_eq!(store.node_undrain("b").unwrap(), Ok(true));
        assert_eq!(store.node_undrain("b").unwrap(), Ok(false));
        assert_eq!(state(&store, "b"), NodeState::Serving);
        // A gone node may be drained whatever serves.
        store.node_stopped("b", "id-b").unwrap();
        assert_eq!(store.node_drain("b", "frank", false).unwrap(), Ok(true));
        store.node_remove("b", true).unwrap().unwrap();
        assert_eq!(
            store.node_undrain("b").unwrap(),
            Err(DrainRefused::NoSuchNode)
        );
    }

    /// A node counts the runs going it drives (not those that ended, nor another
    /// node's) and the client links it holds.
    #[test]
    fn a_node_s_runs_and_client_links_are_counted() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        for (n, id) in [("a", "id-a"), ("b", "id-b")] {
            store.node_start(&starting(n, id, "m"), now()).unwrap();
        }
        let a = store.node("a").unwrap().unwrap();
        assert_eq!((a.runs, a.links), (0, 0));
        assert!(a.holding().is_empty());
        let run = |id: &str, state: &str| crate::runs::RunRow {
            id: id.into(),
            owner: "dev".into(),
            spec: "{}".into(),
            state: state.into(),
            tokens: 0,
            created_at: 1,
            ended_at: (!crate::runs::GOING.contains(&state)).then_some(2),
            stopped_by: None,
            unread: "[]".into(),
            wait: None,
            card: None,
        };
        let mut on_a = Store::open(dir.path()).unwrap().on_node("a".into());
        for (id, state) in [("ru-1", "running"), ("ru-2", "sleeping"), ("ru-3", "done")] {
            on_a.put_run(&run(id, state), &[], 0).unwrap();
        }
        let mut on_b = Store::open(dir.path()).unwrap().on_node("b".into());
        on_b.put_run(&run("ru-4", "running"), &[], 0).unwrap();
        for (target, on) in [("t1", &mut on_a), ("t2", &mut on_b)] {
            let mut input = crate::inventory::TargetInput {
                client: true,
                client_of: None,
                ..crate::inventory::tests::input(target)
            };
            input.kind = crate::inventory::TargetKind::Vnc;
            (input.host, input.port, input.host_key_sha256) = (None, None, None);
            input.user = String::new();
            on.add_target(&input.check().unwrap(), true, 1).unwrap();
            on.client_linked(target, "l-1", None, "", 1)
                .unwrap()
                .unwrap();
        }
        let a = store.node("a").unwrap().unwrap();
        assert_eq!((a.runs, a.links), (2, 1));
        assert_eq!(a.holding(), ["2 runs", "1 client link"]);
        let b = store.node("b").unwrap().unwrap();
        assert_eq!((b.runs, b.links), (1, 1));
    }

    /// What a client said of its files stands for the link it said it on, while that link's node is
    /// up: a node from before they were writes the link alone, which leaves the older words behind.
    #[test]
    fn a_client_s_files_are_those_of_its_link_s_own_words() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap().on_node("a".into());
        store
            .node_start(&starting("a", "id-a", "m"), now())
            .unwrap();
        let mut input = crate::inventory::tests::input("box");
        (input.client, input.kind) = (true, crate::inventory::TargetKind::Vnc);
        (input.host, input.port, input.host_key_sha256) = (None, None, None);
        input.user = String::new();
        store.add_target(&input.check().unwrap(), true, 1).unwrap();
        assert_eq!(store.client_files("box").unwrap(), None);
        for said in ["on", "off", ""] {
            store.client_linked("box", said, None, said, 1).unwrap();
            assert_eq!(store.client_files("box").unwrap().as_deref(), Some(said));
        }
        store.client_linked("box", "l-1", None, "on", 1).unwrap();
        store
            .conn
            .execute("UPDATE client_links SET link = 'l-2'", [])
            .unwrap();
        assert_eq!(store.client_files("box").unwrap().as_deref(), Some(""));
    }

    /// The nodes of a cluster run the salsa of the
    /// versions the store takes. A node's start beside a live node of another is refused, both
    /// versions said, and so is a migration of the store while a node runs on it that the
    /// migrated store wouldn't take, but not one for that node's own start. Beside a node of the
    /// version before an upgrade, which the store takes, a node starts.
    #[test]
    fn a_node_of_another_schema_version_is_refused_and_says_both() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_sqlite(dir.path()).unwrap();
        store
            .node_start(&starting("a", "id-a", "m"), now())
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE nodes SET schema_version = ?1 WHERE name = 'a'",
                params![SCHEMA_VERSION - 1],
            )
            .unwrap();
        let e = store
            .node_start(&starting("b", "id-b", "m"), now())
            .unwrap_err()
            .to_string();
        assert!(
            e.contains(&format!("schema version {}", SCHEMA_VERSION - 1)),
            "{e}"
        );
        assert!(
            e.contains(&format!("this salsa's is {SCHEMA_VERSION}")),
            "{e}"
        );
        assert!(
            e.contains(&format!(
                "the store takes the salsa of schema version {SCHEMA_VERSION} alone"
            )),
            "{e}"
        );
        // The store an upgrade from the version before moved, which takes both: b starts beside a.
        store
            .conn
            .execute_batch(&format!("PRAGMA application_id = {}", SCHEMA_VERSION - 1))
            .unwrap();
        store
            .node_start(&starting("b", "id-b", "m"), now())
            .unwrap();
        // A migration that keeps the store taking a's version goes ahead under it; one that
        // wouldn't is refused, a named.
        crate::store::refuse_under_older_nodes(
            &store.conn,
            "the store",
            SCHEMA_VERSION - 1,
            SCHEMA_VERSION - 1,
            None,
        )
        .unwrap();
        let e = crate::store::refuse_under_older_nodes(
            &store.conn,
            "the store",
            SCHEMA_VERSION - 1,
            SCHEMA_VERSION,
            None,
        )
        .unwrap_err()
        .to_string();
        assert!(
            e.contains(&format!(
                "the store would take the salsa of schema version {SCHEMA_VERSION} alone, and \
                 these nodes run on it with an older one (a at 127.0.0.1:8001, schema version {})",
                SCHEMA_VERSION - 1
            )),
            "{e}"
        );
        // The store back before node_drains, with a's node live on it at a version from before
        // the rolling upgrade's rule: a migration from before the rule takes no older salsa, so a
        // CLI's migration is refused, a's own start's isn't.
        let before_rule = crate::store::version_of(crate::store::ROLLING_AFTER) - 1;
        store
            .conn
            .execute_batch(&format!(
                "DROP TABLE node_drains; PRAGMA user_version = {}; \
                 UPDATE nodes SET schema_version = {before_rule} WHERE name = 'a'",
                crate::store::version_of("node_drains") - 1
            ))
            .unwrap();
        drop(store);
        let e = Store::open_sqlite(dir.path()).err().unwrap().to_string();
        assert!(e.contains("Upgrading a cluster"), "{e}");
        assert!(e.contains("a at 127.0.0.1:8001"), "{e}");
        assert!(!e.contains("b at"), "{e}");
        let file = crate::store::store_file(dir.path()).unwrap();
        let store = Store::open_at_as(&crate::store::Location::File(file), "a").unwrap();
        assert_eq!(store.version().unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn a_node_not_seen_for_15_s_is_gone_by_the_store_s_clock_whatever_its_own_says() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        // Its own clock is an hour fast: that changes whether it is skewed, not whether it is gone.
        store
            .node_start(&starting("fast", "id-f", "m"), now() + 3_600_000)
            .unwrap();
        let fast = store.node("fast").unwrap().unwrap();
        assert!(!fast.gone);
        assert!(fast.skewed());
        let at = store.store_clock_ms().unwrap();
        store.set_node_seen_for_test("fast", at - 14_000).unwrap();
        assert!(!store.node("fast").unwrap().unwrap().gone);
        store.set_node_seen_for_test("fast", at - 16_000).unwrap();
        let gone = store.node("fast").unwrap().unwrap();
        assert!(gone.gone, "{gone:?}");
        assert!(gone.seen_ago_ms >= 16_000);
    }

    /// A node's own URL is named while it is up, written only by its own state
    /// directory, deleted by a start that names none, and gone with the node's removal.
    #[test]
    fn a_node_s_url_is_named_while_it_is_up_and_only_its_own_start_writes_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_sqlite(dir.path()).unwrap();
        store
            .node_start(&starting("a", "id-a", "m"), now())
            .unwrap();
        assert_eq!(store.node_url("a").unwrap(), None);
        let url = NodeUrl {
            url: "https://a.salsa.example".into(),
            webtransport: Some("ab".repeat(32)),
        };
        assert!(!store.node_url_set("a", "id-b", Some(&url)).unwrap());
        assert!(!store.node_url_set("b", "id-b", Some(&url)).unwrap());
        assert_eq!(store.node_url("a").unwrap(), None);
        assert!(store.node_url_set("a", "id-a", Some(&url)).unwrap());
        assert_eq!(store.node_url("a").unwrap().as_ref(), Some(&url));
        assert_eq!(store.node_urls().unwrap(), ["https://a.salsa.example"]);
        // A replaced certificate.
        let rotated = NodeUrl {
            webtransport: None,
            ..url.clone()
        };
        assert!(store.node_url_set("a", "id-a", Some(&rotated)).unwrap());
        assert_eq!(store.node_url("a").unwrap(), Some(rotated));
        // Gone: named no more; up again, named again.
        store.set_node_seen_for_test("a", 0).unwrap();
        assert_eq!(store.node_url("a").unwrap(), None);
        assert!(store.node_urls().unwrap().is_empty());
        store
            .node_start(&starting("a", "id-a", "m"), now())
            .unwrap();
        assert!(store.node_url("a").unwrap().is_some());
        // A start that names none.
        assert!(store.node_url_set("a", "id-a", None).unwrap());
        assert_eq!(store.node_url("a").unwrap(), None);
        assert!(store.node_url_set("a", "id-a", Some(&url)).unwrap());
        assert!(store.node_stopped("a", "id-a").unwrap());
        assert_eq!(store.node_url("a").unwrap(), None, "stopped");
        store.node_remove("a", true).unwrap().unwrap();
        let rows: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM node_urls", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0, "removed with the node");
    }

    #[test]
    fn a_node_that_stops_cleanly_is_gone_at_once_and_a_start_brings_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_sqlite(dir.path()).unwrap();
        store
            .node_start(&starting("a", "id-a", "m"), now())
            .unwrap();
        assert!(!store.node_stopped("a", "id-other").unwrap());
        assert!(!store.node("a").unwrap().unwrap().gone);
        assert!(store.node_stopped("a", "id-a").unwrap());
        let a = store.node("a").unwrap().unwrap();
        assert!(a.gone && a.stopped, "{a:?}");
        assert!(a.seen_ago_ms < 15_000);
        // A stopped node is no live one: another machine's starts on this SQLite store.
        store
            .node_start(&starting("b", "id-b", "m2"), now())
            .unwrap();
        store
            .node_start(&starting("a", "id-a", "m"), now())
            .unwrap_err();
        store.set_node_seen_for_test("b", 0).unwrap();
        store
            .node_start(&starting("a", "id-a", "m"), now())
            .unwrap();
        let a = store.node("a").unwrap().unwrap();
        assert!(!a.gone && !a.stopped, "{a:?}");
    }

    /// On Postgres a beat, whole, goes on while another connection holds the store's writer lock,
    /// where any other write would wait. (SQLite lets one writer in.)
    #[test]
    fn a_beat_waits_for_no_other_writer_on_postgres() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        if store.conn.backend() != Backend::Postgres {
            return;
        }
        for (n, id) in [("a", "id-a"), ("b", "id-b")] {
            store.node_start(&starting(n, id, "m"), now()).unwrap();
        }
        store.node_drain("a", "frank", false).unwrap().unwrap();
        let mut a = Store::open(dir.path()).unwrap();
        a.conn.busy_timeout(Duration::from_millis(50)).unwrap();
        let held = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        // The lock is held: a write that takes it is refused.
        a.node_stopped("b", "id-b").unwrap_err();
        let beat = a.node_beat("a", "id-a", now(), Room::default()).unwrap();
        assert!(beat.written());
        assert!(a.node_drain_beat("a", 3).unwrap());
        let url = NodeUrl {
            url: "https://a.example.test".into(),
            webtransport: None,
        };
        assert!(a.node_url_set("a", "id-a", Some(&url)).unwrap());
        held.commit().unwrap();
    }

    /// Of a beat and a giving up at once, whichever has the node's row first is the one that
    /// counts: never both.
    #[test]
    fn a_beat_and_a_giving_up_at_once_never_both_count() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        for (n, id) in [("a", "id-a"), ("b", "id-b")] {
            store.node_start(&starting(n, id, "m"), now()).unwrap();
        }
        let started = store.node("b").unwrap().unwrap().started_at_ms;
        let at = store.store_clock_ms().unwrap();
        let before = at - 15_000;
        let pause = Duration::from_millis(300);

        // The giving up first: the beat waits for it, and hears of it.
        store.set_node_seen_for_test("b", at - 20_000).unwrap();
        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        // What `node_give_up` writes first, held here between its statements.
        tx.execute("UPDATE nodes SET seen_at = seen_at WHERE name = 'b'", [])
            .unwrap();
        tx.execute(
            "INSERT INTO node_losses (name, started_at, given_up_at, by_node) \
             VALUES ('b', ?1, ?2, 'a')",
            params![started, at],
        )
        .unwrap();
        let path = dir.path().to_owned();
        let beat = std::thread::spawn(move || {
            let mut b = Store::open(&path).unwrap();
            b.node_beat("b", "id-b", now(), Room::default()).unwrap()
        });
        std::thread::sleep(pause);
        assert!(!beat.is_finished(), "the beat waits for the row");
        tx.commit().unwrap();
        assert!(matches!(beat.join().unwrap(), Beat::GivenUp));
        let b = store.node("b").unwrap().unwrap();
        assert_eq!(b.seen_at_ms, at - 20_000, "the refused beat wrote nothing");

        // The beat first: the giving up waits for it, and finds the node seen.
        store
            .node_start(&starting("b", "id-b", "m"), now())
            .unwrap();
        let started = store.node("b").unwrap().unwrap().started_at_ms;
        store.set_node_seen_for_test("b", at - 20_000).unwrap();
        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Unlocked)
            .unwrap();
        tx.execute(
            "UPDATE nodes SET seen_at = ?1 WHERE name = 'b'",
            params![at],
        )
        .unwrap();
        let path = dir.path().to_owned();
        let given = std::thread::spawn(move || {
            let mut a = Store::open(&path).unwrap().on_node("a".into());
            a.node_give_up("b", started, before, 2).unwrap()
        });
        std::thread::sleep(pause);
        assert!(!given.is_finished(), "the giving up waits for the row");
        tx.commit().unwrap();
        assert_eq!(given.join().unwrap(), None);
    }

    #[test]
    fn a_clock_more_than_5_s_from_the_store_s_is_skewed() {
        assert!(!skewed(0));
        assert!(!skewed(5_000));
        assert!(!skewed(-5_000));
        assert!(skewed(5_001));
        assert!(skewed(-7_000));
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let started = store
            .node_start(&starting("slow", "id-s", "m"), now() - 7_000)
            .unwrap();
        assert!(skewed(started.clock_offset_ms), "{started:?}");
        assert!(
            store
                .node_beat("slow", "id-s", now(), Room::default())
                .unwrap()
                .written()
        );
        assert!(!store.node("slow").unwrap().unwrap().skewed());
    }

    #[test]
    fn a_live_node_s_name_is_refused_to_another_state_directory_and_a_gone_one_s_taken_over() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        store
            .node_start(&starting("a", "id-1", "m"), now())
            .unwrap();
        let e = store
            .node_start(&starting("a", "id-2", "m"), now())
            .unwrap_err()
            .to_string();
        assert!(e.contains("another node named \"a\""), "{e}");
        assert!(e.contains("[node] name"), "{e}");
        // Its own restart is no clash.
        store
            .node_start(&starting("a", "id-1", "m"), now())
            .unwrap();
        let at = store.store_clock_ms().unwrap();
        store.set_node_seen_for_test("a", at - 20_000).unwrap();
        store
            .node_start(&starting("a", "id-2", "m"), now())
            .unwrap();
        assert!(
            !store
                .node_beat("a", "id-1", now(), Room::default())
                .unwrap()
                .written()
        );
        assert!(
            store
                .node_beat("a", "id-2", now(), Room::default())
                .unwrap()
                .written()
        );
    }

    #[test]
    fn a_node_on_another_machine_is_refused_a_sqlite_store_naming_store_url() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_sqlite(dir.path()).unwrap();
        store
            .node_start(&starting("a", "id-a", "m1"), now())
            .unwrap();
        let e = store
            .node_start(&starting("b", "id-b", "m2"), now())
            .unwrap_err()
            .to_string();
        assert!(e.contains("[store] url"), "{e}");
        assert!(e.contains("another machine"), "{e}");
        assert!(store.node("b").unwrap().is_none());
        // Once the other machine's node is gone, this one starts; so does its own after a reboot
        // (a new boot id).
        let at = store.store_clock_ms().unwrap();
        store.set_node_seen_for_test("a", at - 20_000).unwrap();
        store
            .node_start(&starting("b", "id-b", "m2"), now())
            .unwrap();
        store
            .node_start(&starting("a", "id-a", "m3"), now())
            .unwrap_err();
        store
            .node_start(&starting("b", "id-b", "m4"), now())
            .unwrap();
    }

    /// Another node lists a node's open sessions from the store: where each is,
    /// whose, of what kind, on what target and since when; not its own, nor a closed one.
    #[test]
    fn a_node_lists_the_open_sessions_of_the_others() {
        let dir = tempfile::tempdir().unwrap();
        Store::open(dir.path()).unwrap();
        let mut a = Store::open(dir.path()).unwrap().on_node("a".into());
        let mut b = Store::open(dir.path()).unwrap().on_node("b".into());
        let opened = |kind: &'static str, target: &str| Event::SessionOpened {
            kind,
            target: target.into(),
            ssh_user: String::new(),
            handle: None,
            user: None,
        };
        a.audit_append("u-1", "s-a", &opened("terminal", "t1"), 1)
            .unwrap();
        b.audit_append("u-2", "s-b", &opened("desktop", "t2"), 1)
            .unwrap();
        b.audit_append("u-2", "s-c", &opened("terminal", "t3"), 1)
            .unwrap();
        let closed = Event::SessionClosed {
            kind: "terminal",
            reason: "exit".into(),
        };
        b.audit_append("u-2", "s-c", &closed, 1).unwrap();
        let elsewhere = a.sessions_elsewhere("a").unwrap();
        assert_eq!(elsewhere.len(), 1, "{elsewhere:?}");
        let s = &elsewhere[0];
        assert_eq!(
            (s.session.as_str(), s.actor.as_str(), s.kind.as_str()),
            ("s-b", "u-2", "desktop")
        );
        assert_eq!((s.node.as_str(), s.target.as_str()), ("b", "t2"));
        // When the open was appended: the entry's time, Unix seconds.
        assert_eq!(s.started, 1, "{s:?}");
        let theirs: Vec<String> = b
            .sessions_elsewhere("b")
            .unwrap()
            .into_iter()
            .map(|s| s.session)
            .collect();
        assert_eq!(theirs, ["s-a"]);
    }

    /// An agent session's place: its node by its handle, the nodes of an
    /// `open_key` in a run, the sessions of a principal's run other nodes hold; gone when its node
    /// ends it (another node's end of the handle leaves it), and a node's start clears its own.
    #[test]
    fn an_agent_session_is_placed_by_handle_key_and_owner_until_it_ends() {
        let dir = tempfile::tempdir().unwrap();
        Store::open(dir.path()).unwrap();
        let mut a = Store::open(dir.path()).unwrap().on_node("a".into());
        let mut b = Store::open(dir.path()).unwrap().on_node("b".into());
        let place =
            |handle: &str, principal: &str, run: &str, key: Option<&str>, created| AgentPlace {
                handle: handle.into(),
                principal: principal.into(),
                run: run.into(),
                open_key: key.map(str::to_owned),
                target: "t".into(),
                idle_ttl_ms: 600_000,
                created,
            };
        a.place_agent(&place("sh-1", "dev", "", Some("cli:t"), 1))
            .unwrap();
        b.place_agent(&place("sh-2", "dev", "", Some("k"), 3))
            .unwrap();
        b.place_agent(&place("sh-3", "dev", "", None, 2)).unwrap();
        b.place_agent(&place("sh-5", "dev", "r1", None, 2)).unwrap();
        b.place_agent(&place("sh-6", "sp-x", "", None, 2)).unwrap();
        assert_eq!(a.agent_node("sh-2").unwrap().as_deref(), Some("b"));
        assert_eq!(b.agent_node("sh-1").unwrap().as_deref(), Some("a"));
        assert_eq!(a.agent_node("sh-9").unwrap(), None);
        assert_eq!(a.agent_key_nodes("", "cli:t").unwrap(), ["a"]);
        assert_eq!(a.agent_key_nodes("", "k").unwrap(), ["b"]);
        assert!(a.agent_key_nodes("r1", "k").unwrap().is_empty());
        let listed = a.agents_elsewhere("dev", "", "a").unwrap();
        assert_eq!(
            listed,
            [
                ("b".to_owned(), place("sh-3", "dev", "", None, 2)),
                ("b".to_owned(), place("sh-2", "dev", "", Some("k"), 3)),
            ]
        );
        let theirs: Vec<String> = b
            .agents_elsewhere("dev", "", "b")
            .unwrap()
            .into_iter()
            .map(|(_, p)| p.handle)
            .collect();
        assert_eq!(theirs, ["sh-1"]);
        // A CLI's connection places nothing.
        let mut cli = Store::open(dir.path()).unwrap();
        cli.place_agent(&place("sh-4", "dev", "", None, 1)).unwrap();
        assert_eq!(a.agent_node("sh-4").unwrap(), None);
        a.unplace_agent("sh-2").unwrap();
        assert_eq!(a.agent_node("sh-2").unwrap().as_deref(), Some("b"));
        b.unplace_agent("sh-2").unwrap();
        assert_eq!(a.agent_node("sh-2").unwrap(), None);
        b.node_start(&starting("b", "id-b", "m"), now()).unwrap();
        assert_eq!(a.agent_node("sh-3").unwrap(), None);
        assert_eq!(a.agent_node("sh-1").unwrap().as_deref(), Some("a"));
    }

    /// A node silent since before the time asked is given up by one node, once,
    /// in one transaction: its sessions closed `node_lost` (and kept as lost, for a page that
    /// comes back), its runs going moved to the giver, its agents' places, held calls and embed
    /// sessions forgotten. Its beats are refused from then on, a run it still holds is no longer
    /// its to write, and its start makes it a node again, taking back nothing.
    #[test]
    fn a_silent_node_is_given_up_once_and_what_it_held_is_tidied() {
        let dir = tempfile::tempdir().unwrap();
        Store::open(dir.path()).unwrap();
        let mut a = Store::open(dir.path()).unwrap().on_node("a".into());
        let mut b = Store::open(dir.path()).unwrap().on_node("b".into());
        let mut c = Store::open(dir.path()).unwrap().on_node("c".into());
        for (store, name) in [(&mut a, "a"), (&mut b, "b"), (&mut c, "c")] {
            store
                .node_start(&starting(name, &format!("id-{name}"), "m"), now())
                .unwrap();
        }
        let opened = |kind: &'static str| Event::SessionOpened {
            kind,
            target: "t".into(),
            ssh_user: String::new(),
            handle: None,
            user: None,
        };
        b.audit_append("u-1", "s-b1", &opened("terminal"), 1)
            .unwrap();
        b.audit_append("u-2", "s-b2", &opened("desktop"), 1)
            .unwrap();
        a.audit_append("u-1", "s-a", &opened("terminal"), 1)
            .unwrap();
        let run = |id: &str, state: &str| crate::runs::RunRow {
            id: id.into(),
            owner: "u-1".into(),
            spec: "{}".into(),
            state: state.into(),
            tokens: 0,
            created_at: 1,
            ended_at: (!crate::runs::GOING.contains(&state)).then_some(2),
            stopped_by: None,
            unread: "[]".into(),
            wait: None,
            card: None,
        };
        let before = Some(&b"before"[..]);
        b.write_run(&run("ru-going", "waiting"), &[], 0, before, false)
            .unwrap();
        b.put_run(&run("ru-stopped", "stopped"), &[], 0).unwrap();
        a.put_run(&run("ru-a", "running"), &[], 0).unwrap();
        b.place_agent(&AgentPlace {
            handle: "sh-b".into(),
            principal: "u-1".into(),
            run: String::new(),
            open_key: None,
            target: "t".into(),
            idle_ttl_ms: 1,
            created: 1,
        })
        .unwrap();
        b.approval_insert(
            &crate::approvals::ApprovalRow {
                seq: 0,
                id: "ap-b".into(),
                approver: "u-1".into(),
                principal: "ru-going/for:u-1".into(),
                run: "ru-going".into(),
                handle: "sh-b".into(),
                tool: "shell_run".into(),
                args: "x".into(),
                node: String::new(),
                status: "pending".into(),
                created_ms: now(),
                expires_ms: now() + 300_000,
                decided_ms: None,
                body: b"sealed".to_vec(),
                screen: None,
            },
            16,
            now(),
        )
        .unwrap()
        .unwrap();
        use crate::embed_events::{NewEvent, Sessions};
        b.embed_events_start(1_000).unwrap();
        b.embed_events_append(
            &[NewEvent {
                owner: "sp-1",
                body: b"started",
                sessions: Sessions::Opens("s-b1"),
            }],
            1_000,
        )
        .unwrap();
        let followed = a.embed_events_read("sp-1", None).unwrap();
        assert_eq!(followed.sessions.as_ref().map(Vec::len), Some(1));

        // Not silent long enough: nothing.
        let at = a.store_clock_ms().unwrap();
        let started_b = b.node("b").unwrap().unwrap().started_at_ms;
        a.set_node_seen_for_test("b", at - 10_000).unwrap();
        assert!(a.silent_nodes(at - 15_000).unwrap().is_empty());
        assert_eq!(
            a.node_give_up("b", started_b, at - 15_000, 2).unwrap(),
            None
        );
        // Silent: listed by both, given up by one. Before it is, a session open on it is lost to
        // its owner already: the store says its node is gone.
        a.set_node_seen_for_test("b", at - 20_000).unwrap();
        assert_eq!(a.lost_session("s-b2").unwrap().as_deref(), Some("u-2"));
        assert_eq!(a.lost_session("s-a").unwrap(), None);
        assert_eq!(
            a.silent_nodes(at - 15_000).unwrap(),
            [("b".to_owned(), started_b)]
        );
        let given = a
            .node_give_up("b", started_b, at - 15_000, 2)
            .unwrap()
            .unwrap();
        let closed: Vec<&str> = given.sessions.iter().map(|s| s.session.as_str()).collect();
        assert_eq!(closed, ["s-b1", "s-b2"]);
        assert_eq!(given.runs, ["ru-going"]);
        assert_eq!(given.agents, ["sh-b"]);
        assert_eq!(given.approvals, ["ap-b"]);
        assert_eq!(given.embed_sessions, 1);
        assert_eq!(
            c.node_give_up("b", started_b, at - 15_000, 2).unwrap(),
            None
        );
        assert!(c.silent_nodes(at - 15_000).unwrap().is_empty());
        // Closed once, node_lost, by its owner; node a's own session stays open.
        let closes: Vec<(String, String, String)> = a
            .audit_find(&Default::default(), None, true, 100)
            .unwrap()
            .into_iter()
            .filter(|e| e.action == "session.closed")
            .map(|e| {
                (
                    e.subject.clone(),
                    e.actor.clone(),
                    e.detail["reason"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect();
        assert_eq!(
            closes,
            [
                ("s-b1".into(), "u-1".into(), "node_lost".into()),
                ("s-b2".into(), "u-2".into(), "node_lost".into())
            ]
        );
        let open: Vec<String> = a
            .open_sessions()
            .unwrap()
            .into_iter()
            .map(|s| s.session)
            .collect();
        assert_eq!(open, ["s-a"]);
        assert!(a.sessions_elsewhere("a").unwrap().is_empty());
        assert_eq!(a.lost_session("s-b1").unwrap().as_deref(), Some("u-1"));
        assert_eq!(a.lost_session("s-a").unwrap(), None);
        // The run is a's to drive, and its start reads it; b may no longer write it.
        let mine: Vec<String> = a
            .going_runs()
            .unwrap()
            .into_iter()
            .map(|k| k.row.id)
            .collect();
        assert_eq!(mine, ["ru-going", "ru-a"]);
        let e = b
            .put_run(&run("ru-going", "running"), &[], 0)
            .unwrap_err()
            .to_string();
        assert!(e.contains("driven by the node a"), "{e}");
        // As the edge writes a run it held, its card and its runner's save with it: b's is
        // refused, a's kept.
        let carded = |state: &str| crate::runs::RunRow {
            card: Some(format!(r#"{{"state":"{state}"}}"#)),
            ..run("ru-going", state)
        };
        let e = b
            .write_run(&carded("stopped"), &[], 0, Some(b"x"), false)
            .unwrap_err()
            .to_string();
        assert!(e.contains("driven by the node a"), "{e}");
        // What its runner goes on from is as b kept it, with ended runs tidied too.
        assert_eq!(a.drop_conversations(10).unwrap(), 0);
        assert_eq!(a.conversation("ru-going").unwrap().as_deref(), before);
        assert_eq!(a.run_listed("ru-going").unwrap().unwrap().card, None);
        a.write_run(&carded("running"), &[], 0, Some(b"x"), false)
            .unwrap();
        let listed = a.run_listed("ru-going").unwrap().unwrap();
        assert_eq!(listed.card.as_deref(), Some(r#"{"state":"running"}"#));
        assert_eq!(
            a.conversation("ru-going").unwrap().as_deref(),
            Some(&b"x"[..])
        );
        assert_eq!(a.agent_node("sh-b").unwrap(), None);
        assert!(a.approval("ap-b").unwrap().is_none());
        // A follower from before is told it missed events, and b's session isn't open.
        let again = a.embed_events_read("sp-1", Some(followed.after)).unwrap();
        assert!(again.missed, "{again:?}");
        assert_eq!(again.sessions.map(|s| s.len()), Some(0));
        // Its beat is refused, saying why; its start makes it a node again, with nothing back.
        assert_eq!(
            b.node_beat("b", "id-b", now(), Room::default()).unwrap(),
            Beat::GivenUp
        );
        assert!(!b.node("b").unwrap().unwrap().stopped);
        b.node_start(&starting("b", "id-b", "m"), now()).unwrap();
        assert!(
            b.node_beat("b", "id-b", now(), Room::default())
                .unwrap()
                .written()
        );
        assert!(b.going_runs().unwrap().is_empty());
        assert!(b.close_unclean_sessions(3).unwrap().is_empty());
        // A cleanly stopped node, silent as long, is given up too: its runs go on elsewhere.
        let at = a.store_clock_ms().unwrap();
        c.node_stopped("c", "id-c").unwrap();
        let started_c = c.node("c").unwrap().unwrap().started_at_ms;
        a.set_node_seen_for_test("c", at - 20_000).unwrap();
        assert!(
            a.node_give_up("c", started_c, at - 15_000, 2)
                .unwrap()
                .is_some()
        );
        // A node gives no one up through a CLI's connection, nor itself.
        let mut cli = Store::open(dir.path()).unwrap();
        cli.node_give_up("b", started_b, at, 2).unwrap_err();
        a.node_give_up("a", 0, at, 2).unwrap_err();
    }

    /// An agent session's card is its node's to write, a person's list reads theirs alone by
    /// their index, whatever the number of others', and a card goes with its session's place.
    #[test]
    fn a_person_s_agent_cards_are_read_by_their_rows_and_go_with_the_place() {
        let dir = tempfile::tempdir().unwrap();
        Store::open(dir.path()).unwrap();
        let mut a = Store::open(dir.path()).unwrap().on_node("a".into());
        let mut b = Store::open(dir.path()).unwrap().on_node("b".into());
        let place = |handle: &str, principal: &str, created| AgentPlace {
            handle: handle.into(),
            principal: principal.into(),
            run: String::new(),
            open_key: None,
            target: "t".into(),
            idle_ttl_ms: 600_000,
            created,
        };
        // A thousand sessions of bob's agents on b.
        for n in 0..1000 {
            let handle = format!("sh-b{n:04}");
            b.place_agent(&place(&handle, "ct-1/for:u-bob", n)).unwrap();
            b.card_agent(&handle, "u-bob", "{}").unwrap();
        }
        a.place_agent(&place("sh-a2", "ct-2/for:u-alice", 5))
            .unwrap();
        a.card_agent("sh-a2", "u-alice", r#"{"n":1}"#).unwrap();
        b.place_agent(&place("sh-a1", "ru-1/for:u-alice", 3))
            .unwrap();
        b.card_agent("sh-a1", "u-alice", r#"{"n":2}"#).unwrap();
        // Only the node that holds a session writes its card, and only while it is placed.
        a.card_agent("sh-a1", "u-alice", r#"{"n":9}"#).unwrap();
        a.card_agent("sh-none", "u-alice", "{}").unwrap();
        let mut cli = Store::open(dir.path()).unwrap();
        cli.card_agent("sh-a2", "u-alice", r#"{"n":9}"#).unwrap();
        let cards = a.agent_cards("u-alice").unwrap();
        assert_eq!(
            cards,
            [
                AgentCard {
                    handle: "sh-a1".into(),
                    node: "b".into(),
                    principal: "ru-1/for:u-alice".into(),
                    created: 3,
                    card: r#"{"n":2}"#.into(),
                },
                AgentCard {
                    handle: "sh-a2".into(),
                    node: "a".into(),
                    principal: "ct-2/for:u-alice".into(),
                    created: 5,
                    card: r#"{"n":1}"#.into(),
                },
            ]
        );
        // A card written again is the newer.
        b.card_agent("sh-a1", "u-alice", r#"{"n":3}"#).unwrap();
        assert_eq!(a.agent_cards("u-alice").unwrap()[0].card, r#"{"n":3}"#);
        assert_eq!(a.agent_cards("u-bob").unwrap().len(), 1000);
        assert!(a.agent_cards("u-carol").unwrap().is_empty());
        // The read is by the person's index: no scan of every session.
        if a.backend() == crate::db::Backend::Sqlite {
            let plan: Vec<String> = a
                .conn
                .prepare(&format!("EXPLAIN QUERY PLAN {AGENT_CARDS}"))
                .unwrap()
                .query_map(params!["u-alice"], |r| r.get::<_, String>(3))
                .unwrap()
                .collect::<crate::db::Result<_>>()
                .unwrap();
            let plan = plan.join("\n");
            assert!(plan.contains("USING INDEX agent_cards_person"), "{plan}");
            assert!(!plan.contains("SCAN"), "{plan}");
        }
        // Its session's end takes it, and so does its node's start.
        a.unplace_agent("sh-a2").unwrap();
        b.node_start(&starting("b", "id-b", "m"), now()).unwrap();
        assert!(a.agent_cards("u-alice").unwrap().is_empty());
        assert!(a.agent_cards("u-bob").unwrap().is_empty());
    }

    /// The rows that are one node's own say whose they are, and a node's start tidies its own
    /// and those of no node, never another node's.
    #[test]
    fn a_node_tidies_only_its_own_sessions_runs_and_sandbox_targets() {
        let dir = tempfile::tempdir().unwrap();
        Store::open(dir.path()).unwrap();
        let mut legacy = Store::open(dir.path()).unwrap();
        let mut a = Store::open(dir.path()).unwrap().on_node("a".into());
        let mut b = Store::open(dir.path()).unwrap().on_node("b".into());
        let opened = |kind: &'static str| Event::SessionOpened {
            kind,
            target: "t".into(),
            ssh_user: String::new(),
            handle: None,
            user: None,
        };
        legacy
            .audit_append("u", "s-old", &opened("terminal"), 1)
            .unwrap();
        a.audit_append("u", "s-a", &opened("terminal"), 1).unwrap();
        b.audit_append("u", "s-b", &opened("desktop"), 1).unwrap();
        assert_eq!(a.session_node("s-a").unwrap().as_deref(), Some("a"));
        assert_eq!(a.session_node("s-old").unwrap(), None);
        let closed: Vec<String> = b
            .close_unclean_sessions(2)
            .unwrap()
            .into_iter()
            .map(|s| s.session)
            .collect();
        assert_eq!(closed, ["s-old", "s-b"]);
        let open: Vec<String> = a
            .open_sessions()
            .unwrap()
            .into_iter()
            .map(|s| s.session)
            .collect();
        assert_eq!(open, ["s-a"]);
        // Its close took the session's node with it.
        assert_eq!(a.session_node("s-b").unwrap(), None);

        let run = |id: &str| crate::runs::RunRow {
            id: id.into(),
            owner: "u".into(),
            spec: "{}".into(),
            state: "running".into(),
            tokens: 0,
            created_at: 1,
            ended_at: None,
            stopped_by: None,
            unread: "[]".into(),
            wait: None,
            card: None,
        };
        legacy.put_run(&run("r-old"), &[], 0).unwrap();
        a.put_run(&run("r-a"), &[], 0).unwrap();
        b.put_run(&run("r-b"), &[], 0).unwrap();
        let ids = |s: &Store| -> Vec<String> {
            s.kept_runs(10)
                .unwrap()
                .into_iter()
                .map(|k| k.row.id)
                .collect()
        };
        assert_eq!(ids(&b), ["r-old", "r-b"]);
        assert_eq!(ids(&legacy), ["r-old", "r-a", "r-b"]);
        // The node that writes a run no node drove takes it on; a write never moves another's,
        // and is refused (one driver writes a run).
        b.put_run(&run("r-old"), &[], 0).unwrap();
        a.put_run(&run("r-b"), &[], 0).unwrap_err();
        assert_eq!(ids(&a), ["r-a"]);
        assert_eq!(ids(&b), ["r-old", "r-b"]);
        // What a start goes on with: the same, of the runs that haven't ended.
        let going = |s: &Store| -> Vec<String> {
            s.going_runs()
                .unwrap()
                .into_iter()
                .map(|k| k.row.id)
                .collect()
        };
        assert_eq!(going(&a), ["r-a"]);
        assert_eq!(going(&b), ["r-old", "r-b"]);
        let mut ended = run("r-b");
        ended.state = "done".into();
        ended.ended_at = Some(2);
        b.put_run(&ended, &[], 0).unwrap();
        assert_eq!(going(&b), ["r-old"]);

        let sandbox = |name: &str, owner: &str| {
            let mut target = crate::inventory::Target::vnc(
                name.into(),
                "sbx.invalid".into(),
                443,
                None,
                Vec::new(),
            );
            target.sandbox = Some(crate::inventory::Sandbox {
                owner: owner.into(),
                expires_at: i64::MAX,
            });
            target
        };
        legacy
            .register_sandbox_target(&sandbox("sbx-old", "sp-1"), 1)
            .unwrap();
        a.register_sandbox_target(&sandbox("sbx-a", "sp-1"), 1)
            .unwrap();
        b.register_sandbox_target(&sandbox("sbx-b", "sp-2"), 1)
            .unwrap();
        let names = |node: &str| -> Vec<String> {
            legacy
                .sandbox_targets_of(node)
                .unwrap()
                .into_iter()
                .map(|(n, _)| n)
                .collect()
        };
        assert_eq!(names("a"), ["sbx-a", "sbx-old"]);
        assert_eq!(names("b"), ["sbx-b", "sbx-old"]);
    }

    /// `[store] path`: two state directories that name one file share one store, and a CLI given
    /// either opens it.
    #[test]
    fn a_state_directory_s_store_path_names_a_store_elsewhere() {
        use crate::store::{DB_FILE, Location, set_store_location, store_file};
        let set_store_path = |state: &std::path::Path, path: Option<&std::path::Path>| {
            let file = path.map(|p| Location::File(p.to_path_buf()));
            set_store_location(state, file.as_ref())
        };
        let dir = tempfile::tempdir().unwrap();
        let (one, two) = (dir.path().join("one"), dir.path().join("two"));
        let shared = dir.path().join("shared/instance.db");
        std::fs::create_dir_all(&one).unwrap();
        std::fs::create_dir_all(&two).unwrap();
        assert_eq!(store_file(&one).unwrap(), one.join(DB_FILE));
        set_store_path(&one, Some(&shared)).unwrap();
        set_store_path(&two, Some(&shared)).unwrap();
        assert_eq!(store_file(&two).unwrap(), shared);
        Store::open_sqlite(&one)
            .unwrap()
            .node_start(&starting("a", "id-a", "m"), now())
            .unwrap();
        let listed = Store::open_sqlite_read_only(&two)
            .unwrap()
            .unwrap()
            .nodes()
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert!(!one.join(DB_FILE).exists());
        assert!(set_store_path(&one, Some(std::path::Path::new("rel.db"))).is_err());
        set_store_path(&one, None).unwrap();
        set_store_path(&one, None).unwrap();
        assert_eq!(store_file(&one).unwrap(), one.join(DB_FILE));
    }
}
