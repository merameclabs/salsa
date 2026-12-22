//! The recordings' index: a row for each recording, so that their list reads a
//! page of rows rather than every spool file's header, and every node lists every node's.
//!
//! - **A row** is the recording's header's fields (its id, kind, target, principal and embed user,
//!   and when it started), the node whose spool holds its file, and, once it has ended, its length,
//!   its size and whether its last segment is whole. The edge writes it as the recording starts
//!   ([`Store::recording_started`]), whole as it ends ([`Store::put_recording`]), and at its start
//!   for what its spool holds that has no row of its own ([`Store::put_recordings`]). The bytes
//!   stay in the spool: playing and verifying a recording read its file, not this.
//! - **A page** ([`Store::recording_page`]) is the recordings a [`RecordingQuery`] admits, newest
//!   first (`started_at`, then id, both descending), after its cursor, at most its limit: the
//!   filters, the search and the order are SQL, read by an index that ends with the order, so a
//!   page is at most its limit of rows from the store whatever the index's size.
//! - **A search** (`q`) reads names, not recordings: `recording_names` holds every target, owner
//!   (the user a principal acts for, else the principal), actor (what acts for the user) and embed
//!   user a row names, once each, but no agent run's id ([`run_id`]): those are one a run, and are
//!   read from the actors' index only when `q` could be in one. So the names grow with people,
//!   machines and clients, not with runs. The people's, service principals', tokens' and clients'
//!   names are their own tables'. The recordings of the names that hold `q`, or the parts of it
//!   either side of a principal's `/for:` ([`across`]), are found by those columns' indexes, at
//!   most [`SEARCH_CANDIDATES`] of them. When they are no more, they are the page's only
//!   candidates, sorted here: a search whose match is rare reads its matches, whatever the index's
//!   size. When there are more, the matches are many, and the page walks the list's order until it
//!   has its rows, as every other filter does.

use anyhow::Result;

use crate::db::{OptionalExtension, Row, TransactionBehavior, Value, params, params_from_iter};
use crate::store::Store;

/// A recording's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingRow {
    /// The recording's id: its session's, `s-` and 24 hex digits.
    pub id: String,
    /// The node whose spool holds its file.
    pub node: String,
    /// `terminal`, `agent` or `desktop`.
    pub kind: String,
    pub target: String,
    /// Who recorded it: the principal's id.
    pub principal: String,
    /// An embed session's user (the header's `user`).
    pub user: Option<String>,
    /// When it started: RFC 3339, whole seconds, UTC.
    pub started_at: String,
    /// What it was when it ended; `None` while it runs (or until its node finds it ended).
    pub end: Option<RecordingEnd>,
}

/// A recording, ended: whether its last whole segment is its last, its length and its file's size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordingEnd {
    pub complete: bool,
    pub duration_ms: u64,
    pub bytes: u64,
}

/// The nodes an admin removed (`salsa node remove`), by name, each with when it was last removed
/// (Unix ms, by the store's clock): what says a recording's file went with its node.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Removals(std::collections::HashMap<String, i64>);

impl Removals {
    /// Whether `r`'s node was removed after `r` started: its file was in that node's spool, which
    /// went with it. A node that took the name later (one of a dev cluster's `n1`) made only what
    /// started after its removal.
    pub fn took(&self, r: &RecordingRow) -> bool {
        self.0.get(&r.node).is_some_and(|&removed_at| {
            salsa_ipc::time::parse_rfc3339(&r.started_at)
                .is_some_and(|started| started.saturating_mul(1000) <= removed_at)
        })
    }
}

/// Whose recordings a query reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Whose<'a> {
    /// Every one.
    #[default]
    Every,
    /// Those whose principal is this id.
    Own(&'a str),
    /// A user's: those whose principal is this id, and those of whatever acts for them (a
    /// principal `ACTOR/for:ID`).
    User(&'a str),
}

/// A page of the recordings' list (`GET /recordings`): whose, the filters, the search, the
/// cursor and the limit.
#[derive(Debug, Clone, Copy, Default)]
pub struct RecordingQuery<'a> {
    pub whose: Whose<'a>,
    /// Recorded by this principal, or, for a user's id (`u-…`), by them or by what acts for them.
    pub principal: Option<&'a str>,
    pub target: Option<&'a str>,
    /// The names `target` had before it was renamed, whose recordings are its
    /// too: [`Store::recording_page`] reads them from the store.
    pub formerly: &'a [String],
    pub kind: Option<&'a str>,
    /// Started at or after this (RFC 3339, whole seconds, as `started_at` is written).
    pub since: Option<&'a str>,
    /// Started before this.
    pub until: Option<&'a str>,
    /// The target, the principal, or who that is (a user's email, else name; a service
    /// principal's, hosted client's or connector token's name; `Agent run`; an embed session's
    /// user) holds it, ASCII case aside; or, for a session's code
    /// ([`salsa_ipc::session_code_prefix`]), the recording's id (its session's) starts with it.
    pub q: Option<&'a str>,
    /// Only those after this one in the list's order: its `started_at` and id.
    pub after: Option<(&'a str, &'a str)>,
    pub limit: usize,
}

/// The most recordings a search's names may name for the page to be read from them alone, sorted
/// here: past it, a page walks the list's order. A search with more matches than this among a
/// million recordings, spread evenly, finds a page of 50 in its first 25,000 of the walk.
pub const SEARCH_CANDIDATES: usize = 2000;

/// The columns a row is read from, in [`row`]'s order.
const COLUMNS: &str = "r.id, r.node, r.kind, r.target, r.principal, r.embed_user, r.started_at, \
                       r.ended, r.complete, r.duration_ms, r.bytes";

fn row(r: &Row<'_>) -> crate::db::Result<RecordingRow> {
    let ended: i64 = r.get(7)?;
    Ok(RecordingRow {
        id: r.get(0)?,
        node: r.get(1)?,
        kind: r.get(2)?,
        target: r.get(3)?,
        principal: r.get(4)?,
        user: r.get(5)?,
        started_at: r.get(6)?,
        end: if ended != 0 {
            Some(RecordingEnd {
                complete: r.get::<_, i64>(8)? != 0,
                duration_ms: r.get::<_, i64>(9)?.max(0) as u64,
                bytes: r.get::<_, i64>(10)?.max(0) as u64,
            })
        } else {
            None
        },
    })
}

/// The user a principal acts for (its `/for:` part), else the principal; and the part before
/// `/for:`, else empty.
fn owner_and_actor(principal: &str) -> (&str, &str) {
    match salsa_ipc::keys::split_composite(principal) {
        Some((actor, user)) => (user, actor),
        None => (principal, ""),
    }
}

/// The statement that writes `r` whole, over what its row held.
const PUT: &str = "INSERT INTO recordings (id, node, kind, target, principal, owner, actor, \
                     embed_user, started_at, ended, complete, duration_ms, bytes) \
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13) \
                   ON CONFLICT (id) DO UPDATE SET node = excluded.node, kind = excluded.kind, \
                     target = excluded.target, principal = excluded.principal, \
                     owner = excluded.owner, actor = excluded.actor, \
                     embed_user = excluded.embed_user, started_at = excluded.started_at, \
                     ended = excluded.ended, complete = excluded.complete, \
                     duration_ms = excluded.duration_ms, bytes = excluded.bytes";

/// Whether `actor`, what acts for a user, is an agent run's, by its id as Salsa makes them: `ru-`
/// and hex digits, lowercase. There is one for every run, so a run's id is no name of
/// `recording_names` (the migration `recording_names_without_runs` says the same in SQL).
fn run_id(actor: &str) -> bool {
    actor
        .strip_prefix("ru-")
        .is_some_and(|hex| hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// Writes the names of `r` that a search reads, those `recording_names` doesn't hold yet: its
/// target, its owner, its actor unless that is a run's, and its embed user.
fn names(conn: &crate::db::Connection, r: &RecordingRow) -> Result<()> {
    let (owner, actor) = owner_and_actor(&r.principal);
    let actor = (!actor.is_empty() && !run_id(actor)).then_some(actor);
    conn.prepare_cached(
        "INSERT OR IGNORE INTO recording_names (name) \
         SELECT column1 FROM (VALUES (?1), (?2), (?3), (?4)) v WHERE column1 IS NOT NULL",
    )?
    .execute(params![r.target, owner, actor, r.user])?;
    Ok(())
}

fn put(conn: &crate::db::Connection, r: &RecordingRow) -> Result<()> {
    names(conn, r)?;
    let (owner, actor) = owner_and_actor(&r.principal);
    let end = r.end.unwrap_or(RecordingEnd {
        complete: false,
        duration_ms: 0,
        bytes: 0,
    });
    conn.execute(
        PUT,
        params![
            r.id,
            r.node,
            r.kind,
            r.target,
            r.principal,
            owner,
            actor,
            r.user,
            r.started_at,
            r.end.is_some() as i64,
            end.complete as i64,
            end.duration_ms.min(i64::MAX as u64) as i64,
            end.bytes.min(i64::MAX as u64) as i64,
        ],
    )?;
    Ok(())
}

/// What a principal acting for a user is, by its actor's id: a connector token's (`ct-…`), a run's
/// (`ru-…`), else a hosted client's. Ranges of the ids, so that an index reads them.
const TOKEN: &str = "(r.actor >= 'ct-' AND r.actor < 'ct.')";
const RUN: &str = "(r.actor >= 'ru-' AND r.actor < 'ru.')";

/// What a principal acts for a user by: `ACTOR/for:USER`.
const FOR: &str = "/for:";

/// A part of a search's `q` that a principal holds, either side of its first `/for:`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part<'a> {
    /// The start of the user's id it acts for (the row's owner).
    User(&'a str),
    /// The end of what acts for the user (the row's actor).
    Actor(&'a str),
}

/// Where `q` could lie across a principal's first `/for:`, ASCII case aside: for each place, the
/// part of `q` after it, which starts the user's id; or, when none is, the part before it, which
/// ends the actor. `None` when `q` lies within `/for:` itself, as it does in every principal that
/// acts for a user.
fn across(q: &str) -> Option<Vec<Part<'_>>> {
    let (q_bytes, sep) = (q.as_bytes(), FOR.as_bytes());
    let (n, len) = (q.len() as isize, sep.len() as isize);
    let mut parts = Vec::new();
    // `q` starting `at` bytes after `/for:`'s first (before it when negative), over some of it.
    for at in (1 - n)..len {
        let over = at.max(0)..(at + n).min(len);
        if !over
            .clone()
            .all(|i| q_bytes[(i - at) as usize].eq_ignore_ascii_case(&sep[i as usize]))
        {
            continue;
        }
        // Either side of an ASCII byte: both are a character's bounds.
        let before = &q[..(-at).max(0) as usize];
        let after = &q[(len - at).min(n) as usize..];
        parts.push(match (before, after) {
            (_, after) if !after.is_empty() => Part::User(after),
            (before, _) if !before.is_empty() => Part::Actor(before),
            _ => return None,
        });
    }
    Some(parts)
}

/// The condition of the recordings whose actor is a run's id ([`run_id`]) that may hold `part`,
/// ASCII case aside, by the actors' index, its values pushed on `args`; `None` when none can.
/// Within the id's hex digits, `part` may be anywhere, and every run's is read; with some of
/// `ru-`, only at its start, so the ids that start so are a span of the index.
fn run_holds(part: &str, args: &mut Vec<Value>) -> Option<String> {
    let lower = part.to_ascii_lowercase();
    let hex = |s: &str| s.bytes().all(|b| b.is_ascii_hexdigit());
    if hex(&lower) {
        args.push(crate::people::like(part).into());
        return Some(format!(
            "{RUN} AND r.actor LIKE ?{} ESCAPE '\\'",
            args.len()
        ));
    }
    if let Some(digits) = ["ru-", "u-", "-"]
        .iter()
        .find_map(|start| lower.strip_prefix(start))
        .filter(|digits| hex(digits))
    {
        // Each id goes on in hex digits, all before `g`.
        args.push(format!("ru-{digits}").into());
        args.push(format!("ru-{digits}g").into());
        let n = args.len();
        return Some(format!("r.actor >= ?{} AND r.actor < ?{n}", n - 1));
    }
    // `r`, `u` and `ru` are in every run's id.
    "ru-".contains(lower.as_str()).then(|| RUN.to_owned())
}

impl RecordingQuery<'_> {
    /// The conditions of a row in the page, after the cursor, each ` AND …`, their values pushed
    /// on `args`.
    fn conditions(&self, args: &mut Vec<Value>) -> String {
        let mut sql = String::new();
        let mut arg = |sql: &mut String, text: &str, value: Value| {
            args.push(value);
            sql.push_str(&text.replace('?', &format!("?{}", args.len())));
        };
        match self.whose {
            Whose::Every => {}
            Whose::Own(id) => arg(&mut sql, " AND r.principal = ?", id.into()),
            Whose::User(id) => arg(&mut sql, " AND r.owner = ?", id.into()),
        }
        if let Some(p) = self.principal {
            // A user's id names theirs and what acts for them; any other, its own.
            if p.starts_with("u-") {
                arg(&mut sql, " AND r.owner = ?", p.into());
            } else {
                arg(&mut sql, " AND r.principal = ?", p.into());
            }
        }
        if let Some(t) = self.target {
            if self.formerly.is_empty() {
                arg(&mut sql, " AND r.target = ?", t.into());
            } else {
                sql.push_str(" AND r.target IN (");
                arg(&mut sql, "?", t.into());
                for name in self.formerly {
                    arg(&mut sql, ", ?", name.clone().into());
                }
                sql.push(')');
            }
        }
        if let Some(k) = self.kind {
            arg(&mut sql, " AND r.kind = ?", k.into());
        }
        if let Some(s) = self.since {
            arg(&mut sql, " AND r.started_at >= ?", s.into());
        }
        if let Some(u) = self.until {
            arg(&mut sql, " AND r.started_at < ?", u.into());
        }
        if let Some(q) = self.q {
            args.push(crate::people::like(q).into());
            let n = args.len();
            let like = |column: &str| format!("{column} LIKE ?{n} ESCAPE '\\'");
            // Who a recording's principal is, as the list names it: a user's email, else name; a
            // service principal's name; for what acts for a user, its name (a connector token's,
            // a hosted client's, `Agent run`) and the user's, while both are there; else its id.
            // The names that hold `q` are read once each (the subqueries name no row of `r`), and
            // a row is looked up by them.
            let users = format!(
                "SELECT u.id FROM users u WHERE {}",
                like("COALESCE(u.email, u.name)")
            );
            let user_named = "SELECT 1 FROM users u WHERE u.id = r.owner \
                              AND COALESCE(u.email, u.name) IS NOT NULL";
            let client = format!("r.actor <> '' AND NOT {TOKEN} AND NOT {RUN}");
            // A session's code finds the recording of each session whose id
            // starts with it: a recording's id is its session's.
            let code = match salsa_ipc::session_code_prefix(q) {
                Some(code) => {
                    let len = code.len();
                    args.push(code.into());
                    format!("substr(r.id, 1, {len}) = ?{} OR ", args.len())
                }
                None => String::new(),
            };
            sql.push_str(&format!(
                " AND ({code}{target} OR {principal} OR {embed_user} \
                   OR r.principal IN (SELECT p.id FROM service_principals p WHERE {sp_like}) \
                   OR (r.actor = '' AND r.owner IN ({users})) \
                   OR (r.actor <> '' \
                     AND (r.owner IN ({users}) OR (r.owner = 'dev' AND {dev_like}) \
                       OR ({TOKEN} AND r.actor IN \
                         (SELECT t.id FROM connector_tokens t WHERE {token_like})) \
                       OR ({client} AND r.actor IN \
                         (SELECT c.id FROM oauth_clients c WHERE {client_like})) \
                       OR ({RUN} AND {run_like})) \
                     AND (r.owner = 'dev' OR EXISTS ({user_named})) \
                     AND ({RUN} \
                       OR ({TOKEN} AND EXISTS \
                         (SELECT 1 FROM connector_tokens t WHERE t.id = r.actor)) \
                       OR ({client} AND EXISTS \
                         (SELECT 1 FROM oauth_clients c WHERE c.id = r.actor)))))",
                target = like("r.target"),
                principal = like("r.principal"),
                embed_user = like("r.embed_user"),
                sp_like = like("p.name"),
                dev_like = like("'dev'"),
                run_like = like("'Agent run'"),
                token_like = like("t.name"),
                client_like = like("c.name"),
            ));
        }
        if let Some((at, id)) = self.after {
            args.push(at.into());
            args.push(id.into());
            let (a, i) = (args.len() - 1, args.len());
            sql.push_str(&format!(
                " AND r.started_at <= ?{a} AND (r.started_at < ?{a} OR r.id < ?{i})"
            ));
        }
        sql
    }

    /// The statement and its values: `SELECT` of the page, by its conditions, order and limit,
    /// walking an index in the list's order.
    fn sql(&self) -> (String, Vec<Value>) {
        let mut args = Vec::new();
        let conditions = self.conditions(&mut args);
        args.push(Value::Integer(self.limit.min(i64::MAX as usize) as i64));
        let sql = format!(
            "SELECT {COLUMNS} FROM recordings r WHERE 1 = 1{conditions} \
             ORDER BY r.started_at DESC, r.id DESC LIMIT ?{}",
            args.len()
        );
        (sql, args)
    }

    /// A search's candidates: the start and id of each recording whose target, owner, actor or
    /// embed user is a name that holds `q` or a part of it across `/for:` ([`across`]), whose
    /// actor is a run's id that may hold either, or whose principal is, acts for or is acted for
    /// by one that has a name that holds `q`; each read by an index that holds both, at most
    /// `most + 1` of them, some perhaps twice. Every row the search admits is among them. `None`
    /// with no search, or a `q` within `/for:`, which every principal acting for a user holds.
    fn candidates(&self, most: usize) -> Option<(String, Vec<Value>)> {
        let q = self.q?;
        let parts = across(q)?;
        let most = most.saturating_add(1).min(i64::MAX as usize) as i64;
        let mut args: Vec<Value> = vec![crate::people::like(q).into(), Value::Integer(most)];
        let like = |column: &str| format!("{column} LIKE ?1 ESCAPE '\\'");
        // An actor's arm names the range of its ids (a token's `ct-…`, a client's `mc-…`): true
        // of every row it finds, and it tells Postgres that they are few, where the most common
        // actor is none.
        let mut arms = vec![
            "r.target IN (SELECT m.name FROM m)".to_owned(),
            "r.owner IN (SELECT m.name FROM m)".to_owned(),
            "r.actor IN (SELECT m.name FROM m)".to_owned(),
            "r.embed_user IN (SELECT m.name FROM m)".to_owned(),
            format!(
                "r.principal IN (SELECT p.id FROM service_principals p WHERE {})",
                like("p.name")
            ),
            format!(
                "r.owner IN (SELECT u.id FROM users u WHERE {})",
                like("COALESCE(u.email, u.name)")
            ),
            format!(
                "{TOKEN} AND r.actor IN (SELECT t.id FROM connector_tokens t WHERE {})",
                like("t.name")
            ),
            format!(
                "(r.actor >= 'mc-' AND r.actor < 'mc.') \
                 AND r.actor IN (SELECT c.id FROM oauth_clients c WHERE {})",
                like("c.name")
            ),
            format!("{} AND r.owner = 'dev'", like("'dev'")),
            format!("{} AND {RUN}", like("'Agent run'")),
        ];
        arms.extend(run_holds(q, &mut args));
        // A part's arms read the names and runs' ids that hold it, more than those it starts or
        // ends: the page's conditions leave the rest out.
        for part in parts {
            let (column, text) = match part {
                Part::User(text) => ("r.owner", text),
                Part::Actor(text) => ("r.actor", text),
            };
            args.push(crate::people::like(text).into());
            arms.push(format!(
                "{column} IN (SELECT n.name FROM recording_names n \
                   WHERE n.name LIKE ?{} ESCAPE '\\')",
                args.len()
            ));
            if let Part::Actor(text) = part {
                arms.extend(run_holds(text, &mut args));
            }
        }
        // A session's code: the ids that start with it, a span of the primary key (each id goes
        // on in hex digits, all before `g`), which the page's conditions then check exactly.
        if let Some(code) = salsa_ipc::session_code_prefix(q) {
            args.push(format!("{code}g").into());
            args.insert(args.len() - 1, code.into());
            let n = args.len();
            arms.push(format!("r.id >= ?{} AND r.id < ?{n}", n - 1));
        }
        let union = arms
            .iter()
            .map(|arm| format!("SELECT r.started_at, r.id FROM recordings r WHERE {arm}"))
            .collect::<Vec<_>>()
            .join(" UNION ALL ");
        let sql = format!(
            "WITH m (name) AS MATERIALIZED \
               (SELECT n.name FROM recording_names n WHERE {}) \
             {union} LIMIT ?2",
            like("n.name")
        );
        Some((sql, args))
    }

    /// The statement and its values: `SELECT` of those of `ids` the page's conditions admit, by
    /// their ids, in no order and with no limit.
    fn among(&self, ids: &[&str]) -> (String, Vec<Value>) {
        let mut args = Vec::new();
        let conditions = self.conditions(&mut args);
        let first = args.len() + 1;
        let values = (first..first + ids.len())
            .map(|n| format!("(?{n})"))
            .collect::<Vec<_>>()
            .join(", ");
        args.extend(ids.iter().map(|id| Value::from((*id).to_owned())));
        // `CROSS JOIN` keeps SQLite's order: the ids first, each row then by its key.
        let sql = format!(
            "WITH c (id) AS (VALUES {values}) \
             SELECT {COLUMNS} FROM c CROSS JOIN recordings r WHERE r.id = c.id{conditions}"
        );
        (sql, args)
    }
}

impl Store {
    /// Writes the row of a recording that has just started, unless it has one.
    pub fn recording_started(&self, r: &RecordingRow) -> Result<()> {
        names(&self.conn, r)?;
        let (owner, actor) = owner_and_actor(&r.principal);
        self.conn.execute(
            "INSERT OR IGNORE INTO recordings (id, node, kind, target, principal, owner, actor, \
               embed_user, started_at, ended, complete, duration_ms, bytes) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, 0, 0, 0)",
            params![
                r.id,
                r.node,
                r.kind,
                r.target,
                r.principal,
                owner,
                actor,
                r.user,
                r.started_at
            ],
        )?;
        Ok(())
    }

    /// Writes a recording's row whole, over what it held.
    pub fn put_recording(&self, r: &RecordingRow) -> Result<()> {
        put(&self.conn, r)
    }

    /// Writes rows whole, in one transaction: a node's start, for what its spool holds; a seed.
    pub fn put_recordings(&mut self, rows: &[RecordingRow]) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for r in rows {
            put(&tx, r)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The recording `id`'s row.
    pub fn recording(&self, id: &str) -> Result<Option<RecordingRow>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM recordings r WHERE r.id = ?1"),
                params![id],
                row,
            )
            .optional()?)
    }

    /// A page of the recordings: those `q` admits, newest first, after its cursor, at most its
    /// limit.
    ///
    /// A search's page is read from its candidates alone when they are at most
    /// [`SEARCH_CANDIDATES`], and otherwise by the walk of every other page.
    pub fn recording_page(&self, q: &RecordingQuery<'_>) -> Result<Vec<RecordingRow>> {
        let Some(target) = q.target else {
            return self.recording_page_by(q, SEARCH_CANDIDATES);
        };
        let names = crate::inventory::former_names(&self.conn, target)?;
        let q = RecordingQuery {
            formerly: &names[1..],
            ..*q
        };
        self.recording_page_by(&q, SEARCH_CANDIDATES)
    }

    /// [`Store::recording_page`], read from a search's candidates when they are at most `most`:
    /// newest first, those after the cursor, a few more than the page's room at a time, until the
    /// page is full or none is left.
    fn recording_page_by(&self, q: &RecordingQuery<'_>, most: usize) -> Result<Vec<RecordingRow>> {
        if let Some((sql, args)) = q.candidates(most) {
            // Which arms read anything turns on what `q` holds: a plan made once for any `q`
            // guesses, and may read the table whole.
            let mut found: Vec<(String, String)> = self
                .conn
                .prepare_for_values(&sql)?
                .query_map(params_from_iter(args), |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<crate::db::Result<_>>()?;
            if found.len() <= most {
                // The list's order, as the walk's `ORDER BY` has it: both compare bytes.
                found.sort_unstable_by(|a, b| b.cmp(a));
                found.dedup();
                if let Some((at, id)) = q.after {
                    found.retain(|(a, i)| (a.as_str(), i.as_str()) < (at, id));
                }
                let mut page: Vec<RecordingRow> = Vec::new();
                let mut left = found.as_slice();
                while page.len() < q.limit && !left.is_empty() {
                    let room = q.limit - page.len();
                    let (chunk, rest) = left.split_at(left.len().min(room.saturating_add(16)));
                    left = rest;
                    let ids: Vec<&str> = chunk.iter().map(|(_, id)| id.as_str()).collect();
                    let (sql, args) = q.among(&ids);
                    let mut rows: Vec<RecordingRow> = self
                        .conn
                        .prepare(&sql)?
                        .query_map(params_from_iter(args), row)?
                        .collect::<crate::db::Result<_>>()?;
                    rows.sort_unstable_by(|a, b| {
                        (&b.started_at, &b.id).cmp(&(&a.started_at, &a.id))
                    });
                    rows.truncate(room);
                    page.extend(rows);
                }
                return Ok(page);
            }
        }
        let (sql, args) = q.sql();
        Ok(self
            .conn
            .prepare(&sql)?
            .query_map(params_from_iter(args), row)?
            .collect::<crate::db::Result<_>>()?)
    }

    /// Every recording's id, its node and whether it has ended: what a node's start compares its
    /// spool with.
    pub fn recording_ids(&self) -> Result<Vec<(String, String, bool)>> {
        Ok(self
            .conn
            .prepare("SELECT id, node, ended FROM recordings")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0)))?
            .collect::<crate::db::Result<_>>()?)
    }

    /// The nodes an admin removed, by name ([`Removals`]).
    pub fn node_removals(&self) -> Result<Removals> {
        Ok(Removals(
            self.conn
                .prepare("SELECT name, MAX(removed_at) FROM removed_nodes GROUP BY name")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<crate::db::Result<_>>()?,
        ))
    }

    /// Every recording, newest first: `salsa recording list`'s.
    pub fn recordings(&self) -> Result<Vec<RecordingRow>> {
        self.recording_page(&RecordingQuery {
            limit: usize::MAX,
            ..RecordingQuery::default()
        })
    }
}

#[cfg(test)]
mod tests;
