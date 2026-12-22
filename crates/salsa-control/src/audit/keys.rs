//! The audit log's keys: `audit_keys`, one row for each entry of `audit` by
//! its `seq`, with what the filters ask of the entry in columns that have an index each. The chain
//! (`audit`: each entry's text and hash) is as it was: the keys are only read to find entries.
//!
//! - **Kept with the log.** An entry appended once the table holds every entry before it gets its
//!   row in the same transaction ([`after_append`]). An existing log (a store from before the
//!   table, or one an older build appended to) is filled from its text by [`Store::audit_keys_fill`],
//!   a batch at a time, oldest first, which the edge runs at its start; until the table holds the
//!   whole log ([`ready`]), the filters read the log's text as they always did.
//! - **A filter reads from one index** ([`Query`]): the key that keeps fewest of the entries in its
//!   span drives (a subject, an actor, an action or a family of actions, each counted up to
//!   [`PROBE`]), and every other condition is checked on the rows it finds, in a form that no
//!   index can serve (`k.action || ''`), so that both stores read the same index.
//! - **A time span is a span of `seq`:** `at_max`, the newest `at` up to an entry, never goes
//!   back, and no entry is more than `late_max` behind it, so the entries at or after `since` are
//!   at or after the first whose `at_max` is, and those before `until` at or before the last whose
//!   `at_max` is before `until + late_max`. Their `at` is checked too.
//! - **Each filter keeps what it kept:** the conditions on the keys are the old conditions on the
//!   entry's text, `actor`, `action` and `subject` as they were written (a `LIKE` as a `LIKE`);
//!   `who` and `family`, in ASCII lower case, only narrow the rows read.

use anyhow::Result;
use serde_json::Value as Json;

use super::{AuditFilter, Event, Hash, entry_text, head, like_escape};
use crate::Store;
use crate::db::{Backend, Connection, OptionalExtension, TransactionBehavior, Value, params};

/// How many of a key's entries a filter counts before it takes another key as the one to read by.
pub(crate) const PROBE: u64 = 1000;
/// How many entries [`Store::audit_keys_fill`] fills at a time, by default.
pub const FILL_BATCH: usize = 5000;
/// The rows one `INSERT` writes.
const ROWS_PER_INSERT: usize = 100;

/// One entry's keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Keys {
    pub seq: u64,
    pub at: i64,
    pub at_max: i64,
    pub late_max: i64,
    pub actor: String,
    pub who: String,
    pub action: String,
    pub family: String,
    pub subject: String,
}

/// The `who` key of an actor, or of an actor a filter names: in ASCII lower case, what follows its
/// last `/for:` (a hosted client's or a connector token's user), or all of it.
pub(crate) fn who_of(actor: &str) -> String {
    let lower = actor.to_ascii_lowercase();
    match lower.rfind("/for:") {
        Some(i) => lower[i + "/for:".len()..].to_owned(),
        None => lower,
    }
}

/// The `family` key of an action: up to its first dot, in ASCII lower case.
pub(crate) fn family_of(action: &str) -> String {
    action
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// The keys of entry `seq` from its text, after an entry whose `at_max` and `late_max` are `prev`
/// (`None` for entry 1). Text that isn't an entry has empty keys, at the time before it.
fn keys_of(seq: u64, text: Option<&str>, prev: Option<(i64, i64)>) -> Keys {
    let v: Json = text
        .and_then(|t| serde_json::from_str(t).ok())
        .unwrap_or_default();
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
    let (actor, action, subject) = (s("actor"), s("action"), s("subject"));
    let (prev_max, prev_late) = prev.unwrap_or((i64::MIN, 0));
    let at = v["at"]
        .as_str()
        .and_then(crate::store::parse_rfc3339)
        .unwrap_or(prev_max.max(0));
    let late = prev_max.saturating_sub(at).max(0);
    Keys {
        seq,
        at,
        at_max: prev_max.max(at),
        late_max: prev_late.max(late),
        who: who_of(&actor),
        family: family_of(&action),
        actor,
        action,
        subject,
    }
}

/// The newest row's `seq`, `at_max` and `late_max`: `None` when the table is empty.
fn last(conn: &Connection) -> Result<Option<(u64, i64, i64)>> {
    Ok(conn
        .query_row(
            "SELECT seq, at_max, late_max FROM audit_keys ORDER BY seq DESC LIMIT 1",
            [],
            |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?, r.get(2)?)),
        )
        .optional()?)
}

/// Whether the table holds every entry of the log: the filters read it then.
pub(crate) fn ready(conn: &Connection) -> Result<bool> {
    let (head, _) = head(conn)?;
    Ok(last(conn)?.map_or(0, |(seq, _, _)| seq) >= head)
}

/// Writes `rows`, a row already there replaced (one a cut of the log left).
fn insert(conn: &Connection, rows: &[Keys]) -> Result<()> {
    for chunk in rows.chunks(ROWS_PER_INSERT) {
        let mut sql = String::from(
            "INSERT INTO audit_keys \
             (seq, at, at_max, late_max, actor, who, action, family, subject) VALUES ",
        );
        let mut args: Vec<Value> = Vec::with_capacity(chunk.len() * 9);
        for (i, k) in chunk.iter().enumerate() {
            if i > 0 {
                sql.push_str(", ");
            }
            let n = args.len();
            let row: Vec<String> = (n + 1..=n + 9).map(|i| format!("?{i}")).collect();
            sql.push_str(&format!("({})", row.join(", ")));
            args.extend([
                Value::Integer(k.seq as i64),
                Value::Integer(k.at),
                Value::Integer(k.at_max),
                Value::Integer(k.late_max),
                k.actor.clone().into(),
                k.who.clone().into(),
                k.action.clone().into(),
                k.family.clone().into(),
                k.subject.clone().into(),
            ]);
        }
        sql.push_str(
            " ON CONFLICT (seq) DO UPDATE SET at = excluded.at, at_max = excluded.at_max, \
             late_max = excluded.late_max, actor = excluded.actor, who = excluded.who, \
             action = excluded.action, family = excluded.family, subject = excluded.subject",
        );
        conn.execute(&sql, crate::db::params_from_iter(args))?;
    }
    Ok(())
}

/// An entry's `at_max` and `late_max`, which the next entry's keys go on from.
pub(super) type Highs = (i64, i64);

/// Writes entry `seq`'s keys, in the transaction that appends it, when the table holds the entry
/// before it, whose [`Highs`] are `prev` (else [`Store::audit_keys_fill`] reaches it).
pub(super) fn after_append(
    conn: &Connection,
    seq: u64,
    text: &str,
    prev: Option<Highs>,
) -> Result<()> {
    if seq > 1 && prev.is_none() {
        return Ok(());
    }
    insert(conn, &[keys_of(seq, Some(text), prev)])
}

/// One entry for [`Store::audit_append_many`]: its actor, subject, event and Unix seconds.
pub type NewEntry = (String, String, Event, i64);

/// What [`Store::audit_keys_fill`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Filled {
    /// The entries it gave keys to.
    pub entries: u64,
    /// The newest entry that has its keys now.
    pub through: u64,
    /// The log's newest entry.
    pub head: u64,
}

impl Filled {
    /// Whether the table holds the whole log now.
    pub fn done(&self) -> bool {
        self.through >= self.head
    }
}

impl Store {
    /// Gives keys to up to `batch` of the log's entries that have none yet, oldest first, in one
    /// write: an existing log made ready for the filters a batch at a time, while entries are
    /// appended. Calls by several nodes at once take turns, and each carries on where the last
    /// stopped. Once the whole log has its keys, Postgres's statistics are brought up to date.
    pub fn audit_keys_fill(&mut self, batch: usize) -> Result<Filled> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (from, mut prev) = match last(&tx)? {
            Some((seq, at_max, late_max)) => (seq, Some((at_max, late_max))),
            None => (0, None),
        };
        let rows: Vec<(i64, Option<String>)> = tx
            .prepare("SELECT seq, entry FROM audit WHERE seq > ?1 ORDER BY seq LIMIT ?2")?
            .query_map(params![from as i64, batch as i64], |r| {
                Ok((r.get(0)?, r.get::<_, String>(1).ok()))
            })?
            .collect::<crate::db::Result<_>>()?;
        let mut keys = Vec::with_capacity(rows.len());
        for (seq, text) in &rows {
            let k = keys_of(*seq as u64, text.as_deref(), prev);
            prev = Some((k.at_max, k.late_max));
            keys.push(k);
        }
        insert(&tx, &keys)?;
        let through = keys.last().map_or(from, |k| k.seq);
        let (head, _) = head(&tx)?;
        tx.commit()?;
        let filled = Filled {
            entries: keys.len() as u64,
            through,
            head,
        };
        if filled.done() && !keys.is_empty() && self.conn.backend() == Backend::Postgres {
            self.conn.execute_batch("ANALYZE audit_keys")?;
        }
        Ok(filled)
    }

    /// Appends `entries` in order, in one write, each chained to the one before as
    /// [`Store::audit_append`]'s are, with their keys: an instance's log made at once
    /// (`salsa-dev seed --audit`). Unlike `audit_append`, a session's entries open or close no
    /// session. Returns the last entry's `seq`.
    pub fn audit_append_many(&mut self, entries: &[NewEntry]) -> Result<u64> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (mut seq, mut prev): (u64, Hash) = head(&tx)?;
        let mut keys_prev = match last(&tx)? {
            Some((through, at_max, late_max)) if through == seq => Some(Some((at_max, late_max))),
            None if seq == 0 => Some(None),
            _ => None,
        };
        let mut keys = Vec::new();
        for chunk in entries.chunks(ROWS_PER_INSERT) {
            let mut sql = String::from("INSERT INTO audit (seq, entry, hash) VALUES ");
            let mut args: Vec<Value> = Vec::with_capacity(chunk.len() * 3);
            for (i, (actor, subject, event, at)) in chunk.iter().enumerate() {
                seq += 1;
                let text = entry_text(
                    seq,
                    &crate::store::rfc3339(*at),
                    actor,
                    subject,
                    event,
                    &prev,
                );
                prev = super::sha256(text.as_bytes());
                if i > 0 {
                    sql.push_str(", ");
                }
                let n = args.len();
                sql.push_str(&format!("(?{}, ?{}, ?{})", n + 1, n + 2, n + 3));
                if let Some(p) = keys_prev {
                    let k = keys_of(seq, Some(&text), p);
                    keys_prev = Some(Some((k.at_max, k.late_max)));
                    keys.push(k);
                }
                args.extend([
                    Value::Integer(seq as i64),
                    text.into(),
                    prev.to_vec().into(),
                ]);
            }
            tx.execute(&sql, crate::db::params_from_iter(args))?;
            insert(&tx, &keys)?;
            keys.clear();
        }
        tx.commit()?;
        Ok(seq)
    }
}

/// A condition that narrows the entries by one of the keys with an index.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Key {
    /// A subject, or a target by each of its names, at least one.
    Subject(Vec<String>),
    /// The start of the subjects of the sessions a session's code finds
    /// ([`salsa_ipc::session_code_prefix`]): `s-` and lowercase hex digits.
    SubjectCode(String),
    /// The `who` of each actor named, at least one.
    Who(Vec<String>),
    Action(String),
    Family(String),
}

impl Key {
    /// The condition, on `column` (`k.who`, or `(k.who || '')`, which no index serves), and its
    /// arguments.
    fn condition(&self, column: impl Fn(&str) -> String) -> (String, Vec<Value>) {
        let one = |col: &str, v: &String| (format!("{} = ?", column(col)), vec![v.clone().into()]);
        let any = |col: &str, v: &Vec<String>| match v.as_slice() {
            [one_value] => one(col, one_value),
            _ => (
                format!("{} IN ({})", column(col), vec!["?"; v.len()].join(", ")),
                v.iter().map(|w| w.clone().into()).collect(),
            ),
        };
        match self {
            Self::Subject(v) => any("subject", v),
            // Every id that starts with the code is at or after it and before it with a `g`
            // after (an id goes on in hex digits, each before `g`): a span of the index. The
            // column is `COLLATE "C"` on Postgres, so both stores order it by its bytes.
            Self::SubjectCode(v) => {
                let col = column("subject");
                (
                    format!(
                        "{col} >= ? AND {col} < ? AND substr({col}, 1, {}) = ?",
                        v.len()
                    ),
                    vec![v.clone().into(), format!("{v}g").into(), v.clone().into()],
                )
            }
            Self::Action(v) => one("action", v),
            Self::Family(v) => one("family", v),
            Self::Who(v) => any("who", v),
        }
    }

    /// The condition an index serves: for the key that drives.
    fn indexed(&self) -> (String, Vec<Value>) {
        self.condition(|col| format!("k.{col}"))
    }

    /// The same condition, which no index serves: for a key that doesn't drive.
    fn unindexed(&self) -> (String, Vec<Value>) {
        self.condition(|col| format!("(k.{col} || '')"))
    }
}

/// Conditions under construction, each ` AND …`, and their arguments in order: every parameter is
/// a bare `?`, numbered by its place on both stores.
#[derive(Debug, Default)]
struct Sql {
    text: String,
    args: Vec<Value>,
}

impl Sql {
    fn and(&mut self, clause: &str, args: Vec<Value>) {
        debug_assert_eq!(clause.matches('?').count(), args.len());
        self.text.push_str(" AND ");
        self.text.push_str(clause);
        self.args.extend(args);
    }
}

/// The conditions on `table`'s `seq` that narrow it to `lo..=hi`, each ` AND …`.
fn span(lo: u64, hi: u64, table: &str) -> String {
    let mut sql = String::new();
    if lo > 1 {
        sql.push_str(&format!(" AND {table}.seq >= {lo}"));
    }
    if hi < i64::MAX as u64 {
        sql.push_str(&format!(" AND {table}.seq <= {hi}"));
    }
    sql
}

/// How [`Store::audit_find`] and [`Store::audit_count`] read a filter's entries from the keys.
#[derive(Debug)]
pub(crate) struct Query {
    /// The entries' span of `seq`, both ends in.
    lo: u64,
    hi: u64,
    /// The key read by its index; with none, the span is read by `seq`.
    drive: Option<Key>,
    /// The other keys, and the exact conditions.
    rest: Sql,
}

impl Query {
    /// The query of the entries `filter` keeps after the cursor `from` (`oldest_first`: those
    /// after it, else those before), on the store's keys: `None` when it keeps none.
    pub(crate) fn plan(
        conn: &Connection,
        filter: &AuditFilter,
        from: Option<u64>,
        oldest_first: bool,
    ) -> Result<Option<Self>> {
        let mut lo = 1u64;
        let mut hi = i64::MAX as u64;
        if let Some(seq) = filter.max_seq {
            hi = hi.min(seq);
        }
        match from {
            Some(seq) if oldest_first => lo = lo.max(seq.saturating_add(1)),
            Some(seq) => hi = hi.min(seq.saturating_sub(1)),
            None => {}
        }
        let mut rest = Sql::default();
        if let Some(since) = filter.since {
            let first: Option<i64> = conn
                .query_row(
                    "SELECT seq FROM audit_keys WHERE at_max >= ?1 ORDER BY at_max, seq LIMIT 1",
                    [since],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(first) = first else {
                return Ok(None);
            };
            lo = lo.max(first as u64);
            rest.and("k.at >= ?", vec![since.into()]);
        }
        if let Some(until) = filter.until {
            let late = last(conn)?.map_or(0, |(_, _, late)| late);
            let newest: Option<i64> = conn
                .query_row(
                    "SELECT seq FROM audit_keys WHERE at_max < ?1 \
                     ORDER BY at_max DESC, seq DESC LIMIT 1",
                    [until.saturating_add(late)],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(newest) = newest else {
                return Ok(None);
            };
            hi = hi.min(newest as u64);
            rest.and("k.at < ?", vec![until.into()]);
        }
        if lo > hi {
            return Ok(None);
        }

        let mut keys = Vec::new();
        if let Some(subject) = &filter.subject {
            keys.push(match salsa_ipc::session_code_prefix(subject) {
                // A whole id, in either case: exactly, by the index's one value.
                Some(id) if id.len() == salsa_ipc::SESSION_ID_CHARS => Key::Subject(vec![id]),
                Some(code) => Key::SubjectCode(code),
                None => Key::Subject(
                    std::iter::once(subject)
                        .chain(&filter.formerly)
                        .cloned()
                        .collect(),
                ),
            });
        }
        if !filter.actors.is_empty() {
            let mut who: Vec<String> = filter.actors.iter().map(|a| who_of(a)).collect();
            who.sort();
            who.dedup();
            let mut exact = String::from("(FALSE");
            let mut args = Vec::new();
            for actor in &filter.actors {
                exact.push_str(r" OR k.actor = ? OR k.actor LIKE ? ESCAPE '\'");
                args.push(actor.clone().into());
                args.push(format!("%/for:{}", like_escape(actor)).into());
            }
            exact.push(')');
            rest.and(&exact, args);
            keys.push(Key::Who(who));
        }
        if let Some(action) = &filter.action {
            if let Some(prefix) = action
                .strip_suffix(".*")
                .or_else(|| action.strip_suffix('.'))
            {
                rest.and(
                    r"k.action LIKE ? ESCAPE '\'",
                    vec![format!("{}.%", like_escape(prefix)).into()],
                );
                keys.push(Key::Family(family_of(prefix)));
            } else if !action.contains('.') {
                rest.and(
                    r"(k.action = ? OR k.action LIKE ? ESCAPE '\')",
                    vec![
                        action.clone().into(),
                        format!("{}.%", like_escape(action)).into(),
                    ],
                );
                keys.push(Key::Family(family_of(action)));
            } else {
                keys.push(Key::Action(action.clone()));
            }
        }

        // The key that keeps fewest in the span drives; one that keeps none ends it.
        let in_span = span(lo, hi, "k");
        let count = |key: &Key| -> Result<u64> {
            let (cond, args) = key.indexed();
            let n: i64 = conn.query_row(
                &format!(
                    "SELECT count(*) FROM (SELECT 1 FROM audit_keys k WHERE {cond}{in_span} \
                     LIMIT {PROBE}) p"
                ),
                crate::db::params_from_iter(args),
                |r| r.get(0),
            )?;
            Ok(n as u64)
        };
        // Of several actors, those with no entries in the span are left out.
        for key in &mut keys {
            if let Key::Who(who) = key
                && who.len() > 1
            {
                let mut kept = Vec::new();
                for w in who.iter() {
                    if count(&Key::Who(vec![w.clone()]))? > 0 {
                        kept.push(w.clone());
                    }
                }
                if kept.is_empty() {
                    return Ok(None);
                }
                *who = kept;
            }
        }
        let drive = if keys.len() > 1 {
            let mut best: Option<(u64, bool, usize)> = None;
            for (i, key) in keys.iter().enumerate() {
                let n = count(key)?;
                if n == 0 {
                    return Ok(None);
                }
                // At a tie, a key of one value: its index gives the order, so the read stops at
                // a page.
                let several = matches!(key, Key::Who(w) | Key::Subject(w) if w.len() > 1);
                if best.is_none_or(|(m, s, _)| (n, several) < (m, s)) {
                    best = Some((n, several, i));
                }
            }
            best.map(|(_, _, i)| keys.remove(i))
        } else {
            keys.pop()
        };
        for key in &keys {
            let (cond, args) = key.unindexed();
            rest.and(&cond, args);
        }
        Ok(Some(Self {
            lo,
            hi,
            drive,
            rest,
        }))
    }

    /// The conditions on `k`, each ` AND …`, and their arguments.
    fn conditions(&self) -> (String, Vec<Value>) {
        let mut sql = Sql::default();
        if let Some(key) = &self.drive {
            let (cond, args) = key.indexed();
            sql.and(&cond, args);
        }
        sql.text.push_str(&span(self.lo, self.hi, "k"));
        sql.text.push_str(&self.rest.text);
        sql.args.extend(self.rest.args.iter().cloned());
        (sql.text, sql.args)
    }

    /// The statement that reads at most `limit` entries' text, in `seq` order.
    pub(crate) fn find_sql(&self, oldest_first: bool, limit: u64) -> (String, Vec<Value>) {
        let (cond, args) = self.conditions();
        let order = if oldest_first { "" } else { " DESC" };
        // The span on `a` too: Postgres carries no range across `a.seq = k.seq`, and a merge join
        // would read the log from its end.
        (
            format!(
                "SELECT a.entry FROM audit_keys k CROSS JOIN audit a \
                 WHERE a.seq = k.seq{}{cond} ORDER BY k.seq{order} LIMIT {}",
                span(self.lo, self.hi, "a"),
                limit.min(i64::MAX as u64),
            ),
            args,
        )
    }

    /// The statement that counts the entries.
    pub(crate) fn count_sql(&self) -> (String, Vec<Value>) {
        let (cond, args) = self.conditions();
        (
            format!("SELECT count(*) FROM audit_keys k WHERE TRUE{cond}"),
            args,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::Entry;

    fn opened(target: &str) -> Event {
        Event::SessionOpened {
            kind: "terminal",
            target: target.into(),
            ssh_user: "dev".into(),
            handle: None,
            user: None,
        }
    }

    fn closed() -> Event {
        Event::SessionClosed {
            kind: "terminal",
            reason: "x".into(),
        }
    }

    fn signed_in() -> Event {
        Event::LoginSignedIn {
            method: "oidc",
            address: "192.0.2.1".into(),
        }
    }

    /// A row of `audit_keys`, its columns in order.
    type Row = (i64, i64, i64, i64, String, String, String, String, String);

    fn rows(store: &Store) -> Vec<Row> {
        store
            .conn
            .prepare(
                "SELECT seq, at, at_max, late_max, actor, who, action, family, subject \
                 FROM audit_keys ORDER BY seq",
            )
            .unwrap()
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ))
            })
            .unwrap()
            .collect::<crate::db::Result<_>>()
            .unwrap()
    }

    #[test]
    fn who_and_family_are_the_keys_a_filter_narrows_by() {
        assert_eq!(who_of("u-0123"), "u-0123");
        assert_eq!(who_of("oauth:c1/for:Bob@Example.test"), "bob@example.test");
        assert_eq!(who_of("Tok:x/FOR:alice"), "alice");
        assert_eq!(who_of("a/for:b/for:c"), "c");
        assert_eq!(family_of("session.opened"), "session");
        assert_eq!(family_of("Session"), "session");
        assert_eq!(family_of("a.b.c"), "a");
    }

    /// A session's code (an id's first 15 characters, in either case) finds the
    /// entries of each session whose id starts with it, and no other, read from the keys as from
    /// the log's text; a whole id is exact, as any other subject.
    #[test]
    fn a_session_s_code_finds_its_session_s_entries() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let before = store.audit_head().unwrap().0;
        let id = "s-af04649f391b7c9b75e91fb8";
        let log = [
            (id, opened("farm"), 1_000),
            ("s-af04649f391b8c9b75e91fb8", opened("farm"), 2_000),
            ("s-af04649f391b70000000000", opened("farm"), 2_500),
            (id, closed(), 3_000),
            ("s-af04649f391b", closed(), 3_500),
            ("S-AF04649F391B7C9B75E91FB8", closed(), 4_000),
        ];
        for (subject, event, at) in &log {
            store.audit_append("alice", subject, event, *at).unwrap();
        }
        let by = |subject: &str| AuditFilter {
            subject: Some(subject.into()),
            ..AuditFilter::default()
        };
        let read = |store: &Store, f: &AuditFilter| -> (Vec<u64>, u64) {
            let found = store.audit_find(f, None, false, 100).unwrap();
            (
                found.iter().map(|e| e.seq - before).collect(),
                store.audit_count(f).unwrap(),
            )
        };
        let cases = [
            (by(&id[..15]), vec![4, 3, 1]),
            (by(&id[..15].to_ascii_uppercase()), vec![4, 3, 1]),
            (by(&id[..20]), vec![4, 1]),
            (by(id), vec![4, 1]),
            // A whole id in capitals is the id, exactly.
            (by(&id.to_ascii_uppercase()), vec![4, 1]),
            // Shorter than a code: a subject, exactly.
            (by(&id[..14]), vec![5]),
            (
                AuditFilter {
                    action: Some("session.closed".into()),
                    actors: vec!["alice".into()],
                    ..by(&id[..15])
                },
                vec![4],
            ),
        ];
        let from_keys: Vec<_> = cases.iter().map(|(f, _)| read(&store, f)).collect();
        for ((f, want), got) in cases.iter().zip(&from_keys) {
            assert_eq!(&got.0, want, "{f:?}");
            assert_eq!(got.1, want.len() as u64, "{f:?}");
        }
        store.execute_batch("DELETE FROM audit_keys").unwrap();
        for ((f, _), want) in cases.iter().zip(&from_keys) {
            assert_eq!(&read(&store, f), want, "from the text: {f:?}");
        }
    }

    /// Every filter keeps the same entries, and counts them the same, read from
    /// the keys as from the log's text: a family by its name, with a dot or `.*`, one in another
    /// case, an actor (and a client or a token acting for them, `/FOR:` too), a `_` that matches
    /// only itself, a subject, time spans over entries whose clock went back, an export's head, a
    /// cursor either way. A log whose keys are gone (a store from before them) is read from its
    /// text, and is filled again by two nodes in turn while entries are appended, to the same keys.
    #[test]
    fn the_keys_keep_what_the_log_s_text_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let before = store.audit_head().unwrap().0;
        let granted = Event::RoleGranted {
            roles: vec!["viewer".into()],
        };
        let log: Vec<(&str, &str, Event, i64)> = vec![
            ("alice", "s-1", opened("a"), 1_000),
            ("alice", "s-1", closed(), 2_000),
            ("oauth:c1/for:bob", "s-2", opened("a"), 3_000),
            ("frank", "bob@example.test", granted.clone(), 4_000),
            ("bob_x", "s-3", opened("b"), 5_000),
            // A clock that went back: before the entries before it.
            ("tok:t/FOR:Bob", "s-3", closed(), 2_500),
            ("Alice", "s-4", signed_in(), 4_500),
            ("alice", "s-4", closed(), 6_000),
            ("bob", "S-1", opened("c"), 5_999),
            ("frank", "alice", granted, 7_000),
        ];
        for (actor, subject, event, at) in &log {
            store.audit_append(actor, subject, event, *at).unwrap();
        }
        assert!(ready(&store.conn).unwrap());
        let kept_rows = rows(&store);
        assert_eq!(kept_rows.len() as u64, before + log.len() as u64);

        let filter = |action: Option<&str>, actors: &[&str], subject: Option<&str>| AuditFilter {
            action: action.map(str::to_owned),
            actors: actors.iter().map(|s| s.to_string()).collect(),
            subject: subject.map(str::to_owned),
            ..AuditFilter::default()
        };
        let span = |since: Option<i64>, until: Option<i64>| AuditFilter {
            since,
            until,
            ..AuditFilter::default()
        };
        let mut filters = vec![AuditFilter::default()];
        for action in [
            "session",
            "Session",
            "session.",
            "session.*",
            "SESSION.*",
            "session.opened",
            "Session.opened",
            "role.granted",
            "ses",
            "login.signed_in",
            "login.*",
            "x",
        ] {
            filters.push(filter(Some(action), &[], None));
        }
        for actors in [
            &["bob"][..],
            &["BOB"],
            &["alice"],
            &["Alice"],
            &["alice", "frank"],
            &["bob", "nobody@example.test"],
            &["bob_x"],
            &["b_b"],
            &["oauth:c1/for:bob"],
            &["c1/for:bob"],
            &["nobody"],
        ] {
            filters.push(filter(None, actors, None));
            filters.push(filter(Some("session"), actors, None));
        }
        for subject in ["s-1", "S-1", "s-3", "alice", "none"] {
            filters.push(filter(None, &[], Some(subject)));
            filters.push(filter(Some("session.closed"), &["alice"], Some(subject)));
        }
        for (since, until) in [
            (Some(2_000), Some(4_000)),
            (Some(2_500), None),
            (None, Some(2_600)),
            (None, Some(6_000)),
            (Some(5_999), Some(6_000)),
            (Some(6_000), None),
            (Some(8_000), None),
            (None, Some(1_000)),
            (Some(0), Some(i64::MAX)),
        ] {
            filters.push(span(since, until));
            filters.push(AuditFilter {
                actors: vec!["bob".into()],
                ..span(since, until)
            });
        }
        filters.push(AuditFilter {
            max_seq: Some(before + 4),
            action: Some("session".into()),
            ..AuditFilter::default()
        });
        // Each filter's entries, newest first, then a page of two on either side of the middle,
        // and its count.
        let read = |store: &Store, f: &AuditFilter| -> (Vec<u64>, Vec<u64>, Vec<u64>, u64) {
            let seqs = |v: Vec<Entry>| v.iter().map(|e| e.seq - before).collect::<Vec<_>>();
            let middle = Some(before + 6);
            (
                seqs(store.audit_find(f, None, false, 100).unwrap()),
                seqs(store.audit_find(f, middle, false, 2).unwrap()),
                seqs(store.audit_find(f, middle, true, 2).unwrap()),
                store.audit_count(f).unwrap(),
            )
        };
        let from_keys: Vec<_> = filters.iter().map(|f| read(&store, f)).collect();
        // The ones worked out by hand.
        let all = |i: usize| from_keys[i].0.clone();
        assert_eq!(all(0), (1..=10).rev().collect::<Vec<u64>>());
        assert_eq!(all(1), [9, 8, 6, 5, 3, 2, 1]);
        assert_eq!(all(2), all(1), "a family in another case");
        assert_eq!(all(5), all(1), "SESSION.*");
        assert_eq!(all(6), [9, 5, 3, 1]);
        assert_eq!(all(7), Vec::<u64>::new(), "an action is exact");
        assert_eq!(all(9), Vec::<u64>::new(), "ses");
        let bob = 13;
        assert_eq!(filters[bob].actors, ["bob"]);
        assert_eq!(all(bob), [9, 6, 3], "bob, and a client and a token for bob");

        // Read from the text, with no keys: the same.
        store.execute_batch("DELETE FROM audit_keys").unwrap();
        assert!(!ready(&store.conn).unwrap() || before + log.len() as u64 == 0);
        for (f, want) in filters.iter().zip(&from_keys) {
            assert_eq!(&read(&store, f), want, "{f:?}");
        }

        // Filled again a few at a time, by two nodes' connections in turn, an entry appended
        // between: the same keys.
        store
            .audit_append("eve", "s-9", &opened("d"), 8_000)
            .unwrap();
        assert!(rows(&store).is_empty(), "no keys after an entry with none");
        let mut other = Store::open(dir.path()).unwrap();
        let mut fills = 0;
        loop {
            let f = if fills % 2 == 0 {
                store.audit_keys_fill(3).unwrap()
            } else {
                other.audit_keys_fill(3).unwrap()
            };
            fills += 1;
            if fills == 2 {
                store.audit_append("eve", "s-9", &closed(), 8_001).unwrap();
            }
            if f.done() {
                break;
            }
        }
        assert!(fills >= 4, "{fills}");
        assert!(ready(&store.conn).unwrap());
        let filled = rows(&store);
        assert_eq!(filled[..kept_rows.len()], kept_rows[..]);
        assert_eq!(filled.len(), kept_rows.len() + 2);
        // Kept with each entry again.
        store
            .audit_append("eve", "s-9", &opened("d"), 8_002)
            .unwrap();
        assert_eq!(rows(&store).len(), kept_rows.len() + 3);
        let late = filled.iter().find(|r| r.4 == "tok:t/FOR:Bob").unwrap();
        assert_eq!(
            (late.1, late.2, late.3, late.5.as_str()),
            (2_500, 5_000, 2_500, "bob")
        );
        assert_eq!(store.audit_keys_fill(3).unwrap().entries, 0);
        assert!(store.audit_verify().unwrap().is_ok());
    }

    /// The actor of ten of [`seeded`]'s entries.
    const FEW: &str = "u-5eedf000000000000000000a";
    /// When [`seeded`]'s first entry was written.
    const T0: i64 = 1_800_000_000;

    /// Entry `i` of a seeded log of `n`: a second after the one before (every thousandth half a
    /// minute behind it), every other one a `session.opened` (a million of two), the rest
    /// `session.closed`, `run.message` and `login.signed_in` in turn, by fifty actors, and ten of
    /// the opens by [`FEW`], spread through the log. Each session's subject is its open's.
    fn seeded(i: usize, n: usize) -> NewEntry {
        let at = T0 + i as i64 - if i % 1000 == 999 { 30 } else { 0 };
        let actor = if i.is_multiple_of(2) && i.is_multiple_of(n / 10) {
            FEW.to_owned()
        } else {
            format!("u-5eed{:020x}", i % 50)
        };
        let event = match (i % 2, i / 2 % 3) {
            (0, _) => opened(&format!("zz-{:04}", i % 5000)),
            (_, 0) => closed(),
            (_, 1) => Event::RunMessage { chars: 12 },
            _ => signed_in(),
        };
        (actor, format!("s-5eed{:020x}", i / 2), event, at)
    }

    /// The query plan of `sql`: SQLite's `EXPLAIN QUERY PLAN` lines, or Postgres's `EXPLAIN`.
    fn plan_of(store: &Store, sql: &str, args: Vec<Value>) -> String {
        let (explain, column) = match store.backend() {
            Backend::Sqlite => ("EXPLAIN QUERY PLAN", 3),
            Backend::Postgres => ("EXPLAIN", 0),
        };
        let lines: Vec<String> = store
            .conn
            .prepare(&format!("{explain} {sql}"))
            .unwrap()
            .query_map(crate::db::params_from_iter(args), |r| r.get(column))
            .unwrap()
            .collect::<crate::db::Result<_>>()
            .unwrap();
        lines.join("\n")
    }

    /// On a seeded log (200,000 entries; the measure `app.audit-page` times two
    /// million), each filter alone and two together find their first page from an index on both
    /// stores, and the page is right: a subject, an actor with ten entries, an action with half the
    /// log, a family, a time span, and the actor with the action. None reads the log's text but
    /// the page's, sorts, or scans a table.
    #[test]
    fn audit_filters_read_their_first_page_from_an_index() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let n = 200_000;
        let base = store.audit_head().unwrap().0;
        for chunk in (0..n).collect::<Vec<_>>().chunks(20_000) {
            let entries: Vec<NewEntry> = chunk.iter().map(|&i| seeded(i, n)).collect();
            store.audit_append_many(&entries).unwrap();
        }
        assert_eq!(store.audit_head().unwrap().0, base + n as u64);
        assert!(ready(&store.conn).unwrap());
        if store.backend() == Backend::Postgres {
            // What autovacuum does once a table has grown.
            store.execute_batch("ANALYZE audit_keys").unwrap();
        }
        let page = 50;
        let f = |action: Option<&str>, actor: Option<&str>| AuditFilter {
            action: action.map(str::to_owned),
            actors: actor.map(|a| vec![a.to_owned()]).unwrap_or_default(),
            ..AuditFilter::default()
        };
        let subject = format!("s-5eed{:020x}", n / 4);
        let middle = T0 + n as i64 / 2;
        let cases: Vec<(&str, AuditFilter, &str, usize)> = vec![
            (
                "a subject",
                AuditFilter {
                    subject: Some(subject.clone()),
                    ..AuditFilter::default()
                },
                "audit_keys_subject",
                2,
            ),
            (
                "an actor with ten",
                f(None, Some(FEW)),
                "audit_keys_who",
                10,
            ),
            (
                "an action with half",
                f(Some("session.opened"), None),
                "audit_keys_action",
                page,
            ),
            (
                "a family",
                f(Some("session"), None),
                "audit_keys_family",
                page,
            ),
            (
                "a family's .*",
                f(Some("run.*"), None),
                "audit_keys_family",
                page,
            ),
            (
                "since",
                AuditFilter {
                    since: Some(middle),
                    ..AuditFilter::default()
                },
                "",
                page,
            ),
            (
                "until",
                AuditFilter {
                    until: Some(middle),
                    ..AuditFilter::default()
                },
                "",
                page,
            ),
            (
                "the actor and the action",
                f(Some("session.opened"), Some(FEW)),
                "audit_keys_who",
                10,
            ),
            (
                "the action in a span",
                AuditFilter {
                    since: Some(middle - 1000),
                    until: Some(middle),
                    ..f(Some("session.opened"), None)
                },
                "audit_keys_action",
                page,
            ),
        ];
        for (name, filter, index, want) in cases {
            let found = store.audit_find(&filter, None, false, page as u64).unwrap();
            assert_eq!(found.len(), want, "{name}");
            for e in &found {
                if let Some(a) = &filter.action {
                    assert!(
                        e.action.starts_with(a.trim_end_matches(".*")),
                        "{name}: {e:?}"
                    );
                }
                if let Some(s) = &filter.subject {
                    assert_eq!(&e.subject, s, "{name}");
                }
                if !filter.actors.is_empty() {
                    assert_eq!(e.actor, FEW, "{name}");
                }
            }
            assert!(found.windows(2).all(|w| w[0].seq > w[1].seq), "{name}");
            let (sql, args) = store
                .audit_find_sql(&filter, None, page as u64)
                .unwrap()
                .unwrap();
            let plan = plan_of(&store, &sql, args);
            match store.backend() {
                Backend::Sqlite => {
                    let k = plan.lines().find(|l| l.starts_with("SEARCH k USING "));
                    let want = if index.is_empty() {
                        "INTEGER PRIMARY KEY (rowid".to_owned()
                    } else {
                        format!("INDEX {index} (")
                    };
                    assert!(k.is_some_and(|k| k.contains(&want)), "{name}: {plan}");
                    assert!(
                        plan.contains("SEARCH a USING INTEGER PRIMARY KEY (rowid=?)"),
                        "{name}: {plan}"
                    );
                    assert!(!plan.contains("SCAN"), "{name}: {plan}");
                    assert!(!plan.contains("TEMP B-TREE"), "{name}: {plan}");
                }
                Backend::Postgres => {
                    assert!(!plan.contains("Seq Scan"), "{name}: {plan}");
                    assert!(
                        plan.contains("using audit_pkey on audit a"),
                        "{name}: {plan}"
                    );
                    if want < page {
                        // A key that keeps a few: its index finds them (a bitmap of them, sorted,
                        // or the index's own order).
                        assert!(
                            plan.contains(&format!("using {index} on audit_keys k"))
                                || plan.contains(&format!("Bitmap Index Scan on {index}")),
                            "{name}: {plan}"
                        );
                    } else {
                        // A key that keeps many: read in order, a page and no more. Postgres weighs
                        // its statistics: where the key keeps half the log, the primary key's walk
                        // finds a page as soon.
                        let walk = |index: &str| {
                            plan.contains(&format!("Scan Backward using {index} on audit_keys k"))
                        };
                        assert!(
                            walk("audit_keys_pkey") || (!index.is_empty() && walk(index)),
                            "{name}: {plan}"
                        );
                        for not in ["Sort", "Bitmap"] {
                            assert!(!plan.contains(not), "{name}: {not}: {plan}");
                        }
                    }
                }
            }
        }
        // The count of an export reads the keys alone.
        assert_eq!(
            store
                .audit_count(&f(Some("session.opened"), Some(FEW)))
                .unwrap(),
            10
        );
        assert_eq!(
            store.audit_count(&f(Some("session.opened"), None)).unwrap(),
            n as u64 / 2
        );
        assert_eq!(
            store.audit_verify().unwrap().unwrap().last_seq(),
            base + n as u64
        );
    }
}
