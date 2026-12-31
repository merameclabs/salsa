//! Agent runs, kept: a run's row and its events, so that a restart of the edge
//! leaves a run going. The edge owns what they mean: here they are rows.
//!
//! - **A row** is what the edge needs to drive the run again: its owner, what it is to do (`spec`,
//!   the edge's JSON), where it is (`state`), its tokens, the person's messages the model hasn't
//!   had (`unread`, a JSON list), the wait it sleeps in (`wait`, JSON, or none) and when it ended.
//!   [`Store::put_run`] writes it with the events added since the last write, in one transaction.
//! - **The runner's conversation** (`saved`) is the runner's own bytes, written with the row by
//!   [`Store::write_run`] at each turn and read back by [`Store::conversation`] when a new runner
//!   resumes the run. A write without one leaves it as it was, and the write of the run's end drops
//!   it: nothing reads an ended run's, and it is most of what the run takes in the store. Those a
//!   salsa from before this left go by [`Store::drop_conversations`].
//! - **Events** are kept per run from `first` on: older ones are deleted as the edge forgets them.
//! - **Its head** (`run_heads`) is what any node reads of it without its events, and who writes
//!   it: its card, the API's `Run` as the edge wrote it, what a list shows of a run
//!   that another node drives, or that has ended, read a page at a time ([`Store::run_page`]); and
//!   its driver, the node that wrote it first, or took it on from a node the
//!   cluster gave up. A write of another node's is refused.
//! - **A driver's writes take no writer lock** on Postgres ([`TransactionBehavior::Unlocked`]).
//!   Only its driver writes a run, and each write checks
//!   that in its head's write, on the row it writes: a node that takes the run on writes that row
//!   ([`take_runs_in`]), so the write either is in the run as the new driver reads it, or waits
//!   for the move and then is refused. A write writes the run's row only when it changed.
//! - **A person's runs going** are counted in the store when one starts ([`Store::claim_run`]), so
//!   that the most at once holds across every node.

use crate::db::{OptionalExtension, TransactionBehavior, params};
use anyhow::Result;

use crate::store::Store;

/// A run's row, as the edge writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRow {
    pub id: String,
    pub owner: String,
    /// What it is to do, the edge's JSON.
    pub spec: String,
    pub state: String,
    pub tokens: u64,
    pub created_at: i64,
    pub ended_at: Option<i64>,
    pub stopped_by: Option<String>,
    /// The person's messages the model hasn't had, a JSON list.
    pub unread: String,
    /// The wait it sleeps in, JSON.
    pub wait: Option<String>,
    /// Its card: the API's `Run`, as the edge's JSON (none for a row written before cards were).
    pub card: Option<String>,
}

/// The key a start came with, and the hash of what it asked for ([`Store::claim_run`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartKey {
    pub key: String,
    pub body: String,
}

/// What became of a new run's start ([`Store::claim_run`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claimed {
    /// It is written: this start's to drive.
    New,
    /// Its owner has the most runs going already; nothing was written.
    TooMany,
    /// An earlier start had its key; nothing was written.
    Before(Keyed),
}

/// The run that a start's key belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keyed {
    pub run: String,
    /// The hash of what that start asked for.
    pub body: String,
}

/// The run that `owner`'s start with `key` began.
fn keyed(conn: &crate::db::Connection, owner: &str, key: &str) -> Result<Option<Keyed>> {
    Ok(conn
        .query_row(
            "SELECT run, body FROM run_keys WHERE owner = ?1 AND key = ?2",
            params![owner, key],
            |r| {
                Ok(Keyed {
                    run: r.get(0)?,
                    body: r.get(1)?,
                })
            },
        )
        .optional()?)
}

/// The states of a run that hasn't ended, as the edge names them: what a person's runs going are
/// counted by, and what a node's start restores.
pub const GOING: [&str; 6] = [
    "starting", "running", "waiting", "asking", "sleeping", "retrying",
];

/// [`GOING`], as SQL's list.
pub(crate) const GOING_SQL: &str =
    "('starting', 'running', 'waiting', 'asking', 'sleeping', 'retrying')";

/// A run as a list or a follower on any node reads it: no events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub id: String,
    pub owner: String,
    pub state: String,
    /// Its card, when its row has one.
    pub card: Option<String>,
    pub created_at: i64,
    /// When it ended: none while it goes.
    pub ended_at: Option<i64>,
    /// Its place among the runs created, or ended, in the same second: the order they were written in.
    pub order: i64,
    /// The node that drives it, when the store knows one.
    pub node: Option<String>,
}

impl Listed {
    /// Whether it has ended.
    pub fn ended(&self) -> bool {
        !GOING.contains(&self.state.as_str())
    }

    /// Its place in the pages of the runs `which` names ([`Store::run_page`]).
    pub fn key(&self, which: Which) -> (i64, i64) {
        let at = match which {
            Which::Ended => self.ended_at.unwrap_or(self.created_at),
            Which::All | Which::Going => self.created_at,
        };
        (at, self.order)
    }
}

/// A run as a follower reads it ([`Store::run_events_after`]): the run, its events after the
/// follower's last (sequence numbers and JSON), and its newest event's sequence number.
pub type Followed = (Listed, Vec<(u64, String)>, Option<u64>);

/// Which of a person's runs a page holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    All,
    Going,
    Ended,
}

/// The columns of [`Listed`], `r` being `runs` and `h` its head.
const LISTED: &str = "r.id, r.owner, r.state, h.card, r.created_at, r.rowid, h.node, r.ended_at";

fn listed(r: &crate::db::Row<'_>) -> crate::db::Result<Listed> {
    Ok(Listed {
        id: r.get(0)?,
        owner: r.get(1)?,
        state: r.get(2)?,
        card: r.get(3)?,
        created_at: r.get(4)?,
        order: r.get(5)?,
        node: r.get(6)?,
        ended_at: r.get(7)?,
    })
}

/// [`Store::run_page`]'s read of all of a person's runs, or of those that ended.
fn page_sql(which: Which) -> String {
    let (state, at) = match which {
        Which::Ended => (format!(" AND r.state NOT IN {GOING_SQL}"), "r.ended_at"),
        _ => (String::new(), "r.created_at"),
    };
    format!(
        "SELECT {LISTED} FROM runs r LEFT JOIN run_heads h ON h.run = r.id \
         WHERE r.owner = ?1{state} AND {at} <= ?2 AND ({at} < ?2 OR r.rowid < ?3) \
         ORDER BY {at} DESC, r.rowid DESC LIMIT ?4"
    )
}

/// The columns of [`RunRow`], `runs` being `r` and its head `h`.
const ROW: &str = "r.id, r.owner, r.spec, r.state, r.tokens, r.created_at, r.ended_at, \
     r.stopped_by, r.unread, r.wait, h.card";

fn run_row(r: &crate::db::Row<'_>) -> crate::db::Result<RunRow> {
    Ok(RunRow {
        id: r.get(0)?,
        owner: r.get(1)?,
        spec: r.get(2)?,
        state: r.get(3)?,
        tokens: r.get::<_, i64>(4)?.max(0) as u64,
        created_at: r.get(5)?,
        ended_at: r.get(6)?,
        stopped_by: r.get(7)?,
        unread: r.get(8)?,
        wait: r.get(9)?,
        card: r.get(10)?,
    })
}

/// The most events one statement writes.
const EVENTS_A_STATEMENT: usize = 64;

/// Writes `row` and `events` through `tx` ([`Store::put_run`]), as the node `node`'s, with the
/// conversation `saved` when there is one to keep. A few statements, whatever the events:
/// its row, unless `same_row` (it is as this node last
/// wrote it, its card aside) and nothing is saved; its head, which refuses the write when another
/// node drives the run, and else makes it this node's when none does; its events; and its oldest
/// dropped only when there are such.
fn put_in(
    tx: &crate::db::Transaction<'_>,
    node: Option<&str>,
    row: &RunRow,
    events: &[(u64, String)],
    first: u64,
    saved: Option<&[u8]>,
    same_row: bool,
) -> Result<()> {
    // The ended ones are listed by when they ended ([`page_sql`]): one without its time would be on
    // no page, and nobody would hear of it.
    anyhow::ensure!(
        row.ended_at.is_some() || GOING.contains(&row.state.as_str()),
        "the run {} is {} and says no time at which it ended",
        row.id,
        row.state
    );
    if !same_row || saved.is_some() {
        // A save that comes after the end keeps nothing either.
        let (saved, keep) = if GOING.contains(&row.state.as_str()) {
            (saved, "COALESCE(?11, runs.saved)")
        } else {
            (None, "?11")
        };
        tx.execute(
            &format!("INSERT INTO runs (id, owner, spec, state, tokens, created_at, ended_at, stopped_by, \
               unread, wait, saved) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) \
             ON CONFLICT(id) DO UPDATE SET state = ?4, tokens = ?5, ended_at = ?7, \
               stopped_by = ?8, unread = ?9, wait = ?10, saved = {keep}"),
            params![
                row.id,
                row.owner,
                row.spec,
                row.state,
                row.tokens as i64,
                row.created_at,
                row.ended_at,
                row.stopped_by,
                row.unread,
                row.wait,
                saved,
            ],
        )?;
    }
    // One driver: a run another node took on is no longer this node's to
    // write, though this node still holds it in memory. Checked on the head's row as the write
    // finds it, after any move of it ([`take_runs_in`]) that it waited for; the transaction's end
    // undoes what was written before.
    let ours = tx.execute(
        "INSERT INTO run_heads (run, node, card) VALUES (?1, NULLIF(?2, ''), ?3) \
         ON CONFLICT (run) DO UPDATE SET node = COALESCE(run_heads.node, excluded.node), \
           card = COALESCE(excluded.card, run_heads.card) \
         WHERE ?2 = '' OR run_heads.node IS NULL OR run_heads.node = ?2",
        params![row.id, node.unwrap_or_default(), row.card],
    )? == 1;
    if !ours {
        let driver: String = tx.query_row(
            "SELECT node FROM run_heads WHERE run = ?1",
            params![row.id],
            |r| r.get(0),
        )?;
        anyhow::bail!(
            "the run {} is driven by the node {driver} now, not this one: the cluster gave this \
             node up, and {driver} took the run on",
            row.id
        );
    }
    for chunk in events.chunks(EVENTS_A_STATEMENT) {
        let rows = (0..chunk.len())
            .map(|i| format!("(?1, ?{}, ?{})", 2 * i + 2, 2 * i + 3))
            .collect::<Vec<_>>()
            .join(", ");
        let mut args: Vec<crate::db::Value> = vec![row.id.as_str().into()];
        for (seq, event) in chunk {
            args.push((*seq as i64).into());
            args.push(event.as_str().into());
        }
        tx.prepare_cached(&format!(
            "INSERT INTO run_events (run, seq, event) VALUES {rows} \
             ON CONFLICT (run, seq) DO UPDATE SET event = excluded.event"
        ))?
        .execute(crate::db::params_from_iter(args))?;
    }
    // Its oldest events, once it holds more than it keeps.
    if first > 0 {
        tx.execute(
            "DELETE FROM run_events WHERE run = ?1 AND seq < ?2",
            params![row.id, first as i64],
        )?;
    }
    Ok(())
}

/// Moves through `tx` the runs going that the node `from` drives to the node `to`
/// (`to` gave `from` up): their ids, oldest first. Each by its head's row, which
/// a write of `from`'s checks and takes no writer lock to: one that holds the row commits before
/// the move, and one after waits for it and is refused.
pub(crate) fn take_runs_in(
    tx: &crate::db::Connection,
    from: &str,
    to: &str,
) -> Result<Vec<String>> {
    let ids: Vec<String> = tx
        .prepare(&format!(
            "SELECT r.id FROM runs r JOIN run_heads h ON h.run = r.id \
             WHERE h.node = ?1 AND r.state IN {GOING_SQL} ORDER BY r.created_at, r.rowid"
        ))?
        .query_map(params![from], |r| r.get(0))?
        .collect::<crate::db::Result<_>>()?;
    let mut moved =
        tx.prepare_cached("UPDATE run_heads SET node = ?2 WHERE run = ?1 AND node = ?3")?;
    let mut taken = Vec::with_capacity(ids.len());
    for id in ids {
        if moved.execute(params![id, to, from])? == 1 {
            taken.push(id);
        }
    }
    Ok(taken)
}

/// A kept run: its row and its events, oldest first (each the edge's JSON, with its sequence
/// number).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptRun {
    pub row: RunRow,
    pub events: Vec<(u64, String)>,
}

impl Store {
    /// Writes `row`, and `events` (sequence numbers and JSON), deleting the run's events before
    /// `first`: in one transaction.
    pub fn put_run(&mut self, row: &RunRow, events: &[(u64, String)], first: u64) -> Result<()> {
        self.write_run(row, events, first, None, false)
    }

    /// [`Store::put_run`], with the run's conversation `saved` when there is one (the runner's
    /// own bytes, which [`Store::conversation`] reads back): the edge's writes of a run it holds,
    /// its runner's saves among them, each one transaction without the writer lock
    /// (the module's head says why it needs none). `same_row`:
    /// the run's row is as this node last wrote it, its card aside, so that unless `saved` is
    /// given only its head and events are written.
    pub fn write_run(
        &mut self,
        row: &RunRow,
        events: &[(u64, String)],
        first: u64,
        saved: Option<&[u8]>,
        same_row: bool,
    ) -> Result<()> {
        let node = self.node.clone();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Unlocked)?
            .whole();
        put_in(&tx, node.as_deref(), row, events, first, saved, same_row)?;
        tx.commit()?;
        Ok(())
    }

    /// Writes a new run, as [`Store::put_run`] does, unless its owner has `most`
    /// runs going already, on any node, or an earlier start of theirs came with the same `key`.
    /// The look for the key, the count and the write (of the run and its key) are one immediate
    /// transaction, which the store's writer lock makes one at a time across nodes, so two starts
    /// at once on two nodes can't both pass, and with one key they are one run.
    pub fn claim_run(
        &mut self,
        row: &RunRow,
        events: &[(u64, String)],
        first: u64,
        most: usize,
        key: Option<&StartKey>,
    ) -> Result<Claimed> {
        let node = self.node.clone();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?
            .whole();
        if let Some(key) = key
            && let Some(before) = keyed(&tx, &row.owner, &key.key)?
        {
            tx.rollback()?;
            return Ok(Claimed::Before(before));
        }
        let going: i64 = tx.query_row(
            &format!("SELECT count(*) FROM runs WHERE state IN {GOING_SQL} AND owner = ?1"),
            params![row.owner],
            |r| r.get(0),
        )?;
        if going >= most as i64 {
            tx.rollback()?;
            return Ok(Claimed::TooMany);
        }
        put_in(&tx, node.as_deref(), row, events, first, None, false)?;
        if let Some(key) = key {
            tx.execute(
                "INSERT INTO run_keys (owner, key, run, body) VALUES (?1, ?2, ?3, ?4)",
                params![row.owner, key.key, row.id, key.body],
            )?;
        }
        tx.commit()?;
        Ok(Claimed::New)
    }

    /// The run that `owner`'s start with `key` began, on any node: none for a key not yet used.
    pub fn run_keyed(&self, owner: &str, key: &str) -> Result<Option<Keyed>> {
        keyed(&self.conn, owner, key)
    }

    /// A page of `owner`'s runs: those `which` names, at most `limit`, after `before` (a run's
    /// [`Listed::key`]). Newest first, by when each was created; the ended ones alone by when each
    /// ended, the last to end first, so that one that ends while a person pages through them comes
    /// before every page they have read, and is on none of the next. One
    /// bounded read, however many runs they have: `runs_owner` gives a person's newest first,
    /// `runs_ended` those that ended last, and
    /// `runs_state` those going (a few: [`Store::claim_run`] keeps them under the most at once),
    /// which are put in order here.
    pub fn run_page(
        &self,
        owner: &str,
        which: Which,
        before: Option<(i64, i64)>,
        limit: usize,
    ) -> Result<Vec<Listed>> {
        let (at, order) = before.unwrap_or((i64::MAX, i64::MAX));
        if which == Which::Going {
            let mut going: Vec<Listed> = self
                .conn
                .prepare(&format!(
                    "SELECT {LISTED} FROM runs r LEFT JOIN run_heads h ON h.run = r.id \
                     WHERE r.state IN {GOING_SQL} AND r.owner = ?1"
                ))?
                .query_map(params![owner], listed)?
                .collect::<crate::db::Result<_>>()?;
            going.retain(|l| (l.created_at, l.order) < (at, order));
            going.sort_by_key(|l| std::cmp::Reverse((l.created_at, l.order)));
            going.truncate(limit);
            return Ok(going);
        }
        Ok(self
            .conn
            .prepare(&page_sql(which))?
            .query_map(params![owner, at, order, limit as i64], listed)?
            .collect::<crate::db::Result<_>>()?)
    }

    /// The run `id`, as a list reads it.
    pub fn run_listed(&self, id: &str) -> Result<Option<Listed>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {LISTED} FROM runs r LEFT JOIN run_heads h ON h.run = r.id \
                     WHERE r.id = ?1"
                ),
                params![id],
                listed,
            )
            .optional()?)
    }

    /// The run `id` and its events after `after` (all of them for none), oldest first and at most
    /// `limit`, with its newest event's sequence number: in one read transaction, so that the run
    /// is as one write left it (a follower on another node than its driver's).
    pub fn run_events_after(
        &self,
        id: &str,
        after: Option<u64>,
        limit: usize,
    ) -> Result<Option<Followed>> {
        let tx = self.conn.unchecked_transaction()?;
        let Some(run) = tx
            .query_row(
                &format!(
                    "SELECT {LISTED} FROM runs r LEFT JOIN run_heads h ON h.run = r.id \
                     WHERE r.id = ?1"
                ),
                params![id],
                listed,
            )
            .optional()?
        else {
            tx.rollback()?;
            return Ok(None);
        };
        let from = after.map_or(-1, |a| a.min(i64::MAX as u64) as i64);
        let events: Vec<(u64, String)> = tx
            .prepare(
                "SELECT seq, event FROM run_events WHERE run = ?1 AND seq > ?2 \
                 ORDER BY seq LIMIT ?3",
            )?
            .query_map(params![id, from, limit as i64], |r| {
                Ok((r.get::<_, i64>(0)?.max(0) as u64, r.get(1)?))
            })?
            .collect::<crate::db::Result<_>>()?;
        let newest: Option<i64> = tx.query_row(
            "SELECT max(seq) FROM run_events WHERE run = ?1",
            params![id],
            |r| r.get(0),
        )?;
        tx.rollback()?;
        Ok(Some((run, events, newest.map(|n| n.max(0) as u64))))
    }

    /// The run `id`, with its events.
    pub fn kept_run(&self, id: &str) -> Result<Option<KeptRun>> {
        let tx = self.conn.unchecked_transaction()?;
        let row = tx
            .query_row(
                &format!(
                    "SELECT {ROW} FROM runs r LEFT JOIN run_heads h ON h.run = r.id \
                     WHERE r.id = ?1"
                ),
                params![id],
                run_row,
            )
            .optional()?;
        let kept = match row {
            None => None,
            Some(row) => {
                let events = tx
                    .prepare("SELECT seq, event FROM run_events WHERE run = ?1 ORDER BY seq")?
                    .query_map(params![id], |r| {
                        Ok((r.get::<_, i64>(0)?.max(0) as u64, r.get(1)?))
                    })?
                    .collect::<crate::db::Result<_>>()?;
                Some(KeptRun { row, events })
            }
        };
        tx.rollback()?;
        Ok(kept)
    }

    /// The runs this node drives that haven't ended, however many, oldest first, each with its
    /// events: what a node's start goes on with. Two reads in one read
    /// transaction, whatever the number of runs: their rows, then all their events. Through a CLI's
    /// connection, every node's; runs no node drives (kept before the store knew its nodes) are
    /// every node's own, as [`Store::kept_runs`] has them.
    pub fn going_runs(&self) -> Result<Vec<KeptRun>> {
        let tx = self.conn.unchecked_transaction()?;
        let node = self.node.as_deref().unwrap_or_default();
        let mine = format!(
            "r.state IN {GOING_SQL} AND (?1 = '' OR NOT EXISTS \
               (SELECT 1 FROM run_heads o WHERE o.run = r.id AND o.node != ?1))"
        );
        let rows: Vec<RunRow> = tx
            .prepare(&format!(
                "SELECT {ROW} FROM runs r LEFT JOIN run_heads h ON h.run = r.id WHERE {mine} \
                 ORDER BY r.created_at, r.rowid"
            ))?
            .query_map(params![node], run_row)?
            .collect::<crate::db::Result<_>>()?;
        let mut events: std::collections::HashMap<String, Vec<(u64, String)>> =
            std::collections::HashMap::new();
        {
            let mut read = tx.prepare(&format!(
                "SELECT e.run, e.seq, e.event FROM run_events e JOIN runs r ON r.id = e.run \
                 WHERE {mine} ORDER BY e.run, e.seq"
            ))?;
            let mut rows = read.query(params![node])?;
            while let Some(r) = rows.next()? {
                let run: String = r.get(0)?;
                let seq = r.get::<_, i64>(1)?.max(0) as u64;
                events.entry(run).or_default().push((seq, r.get(2)?));
            }
        }
        tx.rollback()?;
        Ok(rows
            .into_iter()
            .map(|row| {
                let events = events.remove(&row.id).unwrap_or_default();
                KeptRun { row, events }
            })
            .collect())
    }

    /// The run `id`'s conversation, if one was saved.
    pub fn conversation(&self, id: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .query_row("SELECT saved FROM runs WHERE id = ?1", params![id], |r| {
                r.get::<_, Option<Vec<u8>>>(0)
            })
            .optional()?
            .flatten())
    }

    /// Drops the conversations of at most `limit` ended runs that still have one, which a salsa
    /// from before their end dropped it wrote: how many. One short write each, so that a store of
    /// many old runs is never locked for long.
    pub fn drop_conversations(&mut self, limit: usize) -> Result<usize> {
        Ok(self.conn.execute(
            &format!(
                "UPDATE runs SET saved = NULL WHERE id IN \
                   (SELECT id FROM runs WHERE saved IS NOT NULL AND state NOT IN {GOING_SQL} \
                    LIMIT ?1)"
            ),
            params![limit as i64],
        )?)
    }

    /// The newest `limit` runs, oldest first, each with its events: in one read transaction, so
    /// that each run is as one [`Store::put_run`] left it. Read in two, a write between them gave
    /// a run's older row with its newer events: an ended run read back as `running`, with its
    /// `ended` event.
    ///
    /// Through a node's connection ([`Store::on_node`]) they are the runs it drives, and those no
    /// node does (kept before the store knew its nodes): another node's are its own.
    pub fn kept_runs(&self, limit: usize) -> Result<Vec<KeptRun>> {
        let tx = self.conn.unchecked_transaction()?;
        // A node's name is never empty: '' is no node's connection (a CLI's), which reads them all.
        let node = self.node.as_deref().unwrap_or_default();
        let rows: Vec<RunRow> = tx
            .prepare(&format!(
                "SELECT {ROW} FROM runs r LEFT JOIN run_heads h ON h.run = r.id WHERE r.id IN \
                   (SELECT id FROM runs WHERE ?2 = '' OR NOT EXISTS \
                     (SELECT 1 FROM run_heads h WHERE h.run = runs.id AND h.node != ?2) \
                   ORDER BY created_at DESC, rowid DESC LIMIT ?1) \
                 ORDER BY r.created_at, r.rowid"
            ))?
            .query_map(params![limit as i64, node], run_row)?
            .collect::<crate::db::Result<_>>()?;
        let mut events =
            tx.prepare_cached("SELECT seq, event FROM run_events WHERE run = ?1 ORDER BY seq")?;
        let kept = rows
            .into_iter()
            .map(|row| {
                let events = events
                    .query_map(params![row.id], |r| {
                        Ok((r.get::<_, i64>(0)?.max(0) as u64, r.get(1)?))
                    })?
                    .collect::<crate::db::Result<_>>()?;
                Ok(KeptRun { row, events })
            })
            .collect::<Result<_>>()?;
        drop(events);
        // A read: nothing to commit.
        tx.rollback()?;
        Ok(kept)
    }

    /// Forgets the run `id`, with its events: for the tests of what goes with a run's row.
    #[cfg(test)]
    pub(crate) fn delete_run(&mut self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM runs WHERE id = ?1", params![id])?
            == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, created_at: i64) -> RunRow {
        RunRow {
            id: id.to_owned(),
            owner: "dev".into(),
            spec: r#"{"task":"t"}"#.into(),
            state: "running".into(),
            tokens: 0,
            created_at,
            ended_at: None,
            stopped_by: None,
            unread: "[]".into(),
            wait: None,
            card: None,
        }
    }

    /// A run read back is as one write left it: never its row from before a write with its
    /// events from after, while another connection
    /// writes it as fast as it can, as the edge's keeping does beside its start's read.
    #[test]
    fn a_kept_run_is_read_as_one_write_left_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let at = |n: u64| {
            let mut r = row("ru-a", 10);
            r.state = n.to_string();
            r.ended_at = Some(99);
            r
        };
        store.put_run(&at(0), &[(0, "0".into())], 0).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer = {
            let (path, stop) = (dir.path().to_owned(), stop.clone());
            std::thread::spawn(move || {
                let mut store = Store::open(&path).unwrap();
                let mut n = 0;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    n += 1;
                    // Each write's state is its one event's sequence number.
                    store.put_run(&at(n), &[(n, n.to_string())], n).unwrap();
                }
            })
        };
        // Once the writer writes: a read before it would prove nothing.
        while store.kept_runs(10).unwrap()[0].row.state == "0" {
            std::thread::yield_now();
        }
        for _ in 0..2000 {
            let kept = store.kept_runs(10).unwrap();
            let state: u64 = kept[0].row.state.parse().unwrap();
            assert_eq!(kept[0].events, [(state, state.to_string())]);
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        writer.join().unwrap();
    }

    /// A store from before runs' heads keeps each run's driver and card in its head:
    /// `run_nodes`' and `run_cards`' rows, which go.
    #[test]
    fn a_store_from_before_heads_keeps_its_runs_drivers_and_cards() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        for id in ["ru-both", "ru-node", "ru-card", "ru-none"] {
            store.put_run(&row(id, 10), &[], 0).unwrap();
        }
        store
            .conn
            .execute_batch(
                "DELETE FROM run_heads; \
                 CREATE TABLE run_nodes (run TEXT PRIMARY KEY NOT NULL, node TEXT NOT NULL); \
                 CREATE TABLE run_cards (run TEXT PRIMARY KEY NOT NULL, card TEXT NOT NULL); \
                 INSERT INTO run_nodes (run, node) VALUES ('ru-both', 'a'), ('ru-node', 'b'); \
                 INSERT INTO run_cards (run, card) VALUES ('ru-both', '{}'), ('ru-card', '[]');",
            )
            .unwrap();
        store
            .set_version(crate::store::version_of("run_heads") - 1)
            .unwrap();
        drop(store);
        let store = Store::open(dir.path()).unwrap();
        let heads: Vec<(String, Option<String>, Option<String>)> = store
            .conn
            .prepare("SELECT run, node, card FROM run_heads ORDER BY run")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<crate::db::Result<_>>()
            .unwrap();
        let some = |s: &str| Some(s.to_owned());
        assert_eq!(
            heads,
            [
                ("ru-both".into(), some("a"), some("{}")),
                ("ru-card".into(), None, some("[]")),
                ("ru-node".into(), some("b"), None),
            ]
        );
        let gone: i64 = store
            .conn
            .query_row(
                "SELECT count(*) FROM run_heads WHERE run = 'ru-none'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(gone, 0);
    }

    /// A node's loss, without the writer lock: a write of
    /// a run's driver that meets another node taking the run on waits for it, and is then refused
    /// whole, with or without a card: the run is as the new driver read it.
    #[test]
    fn a_write_while_another_node_takes_the_run_on_waits_and_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        Store::open(dir.path()).unwrap();
        let mut a = Store::open(dir.path()).unwrap().on_node("a".into());
        for card in [Some(r#"{"n":1}"#.to_owned()), None] {
            let mut b = Store::open(dir.path()).unwrap().on_node("b".into());
            let id = format!("ru-{}", card.is_some());
            let mut first = row(&id, 10);
            first.card = card.clone();
            b.write_run(&first, &[(0, "e0".into())], 0, None, false)
                .unwrap();
            let tx = a
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            assert_eq!(
                take_runs_in(&tx, "b", "a").unwrap(),
                std::slice::from_ref(&id)
            );
            let mut later = first.clone();
            later.state = "stopped".into();
            later.ended_at = Some(99);
            later.card = card.as_ref().map(|_| r#"{"n":2}"#.to_owned());
            let writing = std::thread::spawn(move || {
                b.write_run(&later, &[(1, "e1".into())], 0, Some(b"x"), false)
                    .map_err(|e| e.to_string())
            });
            std::thread::sleep(std::time::Duration::from_millis(200));
            tx.commit().unwrap();
            let e = writing.join().unwrap().unwrap_err();
            assert!(e.contains("driven by the node a"), "{e}");
            let kept = a.kept_run(&id).unwrap().unwrap();
            assert_eq!(kept.row, first);
            assert_eq!(kept.events, [(0, "e0".to_owned())]);
            assert_eq!(a.conversation(&id).unwrap(), None);
            // Its new driver writes it.
            let next = RunRow {
                state: "sleeping".into(),
                ..first
            };
            a.write_run(&next, &[], 0, None, false).unwrap();
            assert_eq!(a.kept_run(&id).unwrap().unwrap().row, next);
        }
    }

    #[test]
    fn a_run_is_kept_with_its_events_and_its_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let mut a = row("ru-a", 10);
        store
            .put_run(&a, &[(0, "e0".into()), (1, "e1".into())], 0)
            .unwrap();
        store.put_run(&row("ru-b", 20), &[], 0).unwrap();
        // A later write changes where it is, and adds events; older ones go from `first`.
        a.state = "sleeping".into();
        a.tokens = 1500;
        a.wait = Some(r#"{"what":"x"}"#.into());
        a.unread = r#"["hi"]"#.into();
        store.put_run(&a, &[(2, "e2".into())], 1).unwrap();
        store.write_run(&a, &[], 1, Some(b"conv"), false).unwrap();
        // The row's write leaves the conversation as it was.
        store.put_run(&a, &[], 1).unwrap();
        assert_eq!(
            store.conversation("ru-a").unwrap().as_deref(),
            Some(&b"conv"[..])
        );
        assert_eq!(store.conversation("ru-b").unwrap(), None);
        assert_eq!(store.conversation("ru-none").unwrap(), None);

        let kept = store.kept_runs(10).unwrap();
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].row, a);
        assert_eq!(kept[0].events, [(1, "e1".into()), (2, "e2".into())]);
        assert_eq!(kept[1].row.id, "ru-b");
        // The newest `limit`, oldest first.
        let newest = store.kept_runs(1).unwrap();
        assert_eq!(newest.len(), 1);
        assert_eq!(newest[0].row.id, "ru-b");

        assert!(store.delete_run("ru-a").unwrap());
        assert_eq!(store.kept_runs(10).unwrap().len(), 1);
        let events: i64 = store
            .conn
            .query_row("SELECT count(*) FROM run_events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(events, 0, "a run's events go with it");
    }

    /// A write keeps every event however many it has (a few
    /// statements, [`EVENTS_A_STATEMENT`] events each), an event written again is its later
    /// text, and a runner's save writes the row, its events and the conversation at once; a
    /// write with none leaves the conversation as it was, and one of the same row writes only its
    /// head and events.
    #[test]
    fn a_write_keeps_every_event_and_a_save_its_conversation_with_them() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let events: Vec<(u64, String)> = (0..2 * EVENTS_A_STATEMENT as u64 + 3)
            .map(|seq| (seq, format!("e{seq}")))
            .collect();
        let mut a = row("ru-a", 10);
        store.put_run(&a, &events, 0).unwrap();
        assert_eq!(store.kept_runs(10).unwrap()[0].events, events);

        let last = events.len() as u64;
        a.state = "sleeping".into();
        let more = [(last - 1, "again".to_owned()), (last, "new".to_owned())];
        store.write_run(&a, &more, 2, Some(b"conv"), false).unwrap();
        let kept = &store.kept_runs(10).unwrap()[0];
        assert_eq!(kept.row, a);
        assert_eq!(kept.events.len(), events.len() - 1);
        assert_eq!(kept.events[0], (2, "e2".to_owned()));
        assert_eq!(kept.events[kept.events.len() - 2..], more);
        assert_eq!(
            store.conversation("ru-a").unwrap().as_deref(),
            Some(&b"conv"[..])
        );
        store.write_run(&a, &[], 2, None, false).unwrap();
        assert_eq!(
            store.conversation("ru-a").unwrap().as_deref(),
            Some(&b"conv"[..])
        );
        // A write of the same row writes its card and events, not the row: a row that differs
        // from the store's (which the edge never asks for) shows it. A save writes the row anyway.
        let mut other = a.clone();
        other.tokens = 7;
        other.card = Some("{}".into());
        store
            .write_run(&other, &[(last + 1, "same".into())], 2, None, true)
            .unwrap();
        let kept = &store.kept_runs(10).unwrap()[0];
        assert_eq!(kept.row.tokens, a.tokens);
        assert_eq!(kept.row.card.as_deref(), Some("{}"));
        assert_eq!(kept.events.last(), Some(&(last + 1, "same".to_owned())));
        store
            .write_run(&other, &[], 2, Some(b"conv2"), true)
            .unwrap();
        assert_eq!(store.kept_runs(10).unwrap()[0].row, other);
    }

    /// A run's conversation goes with the write of its end, and one saved after it isn't kept; a
    /// run going keeps its own through each of its states. Those an older salsa left at the end
    /// of its runs go a few at a time, and no run going loses one.
    #[test]
    fn an_ended_run_s_conversation_goes_and_a_going_one_s_stays() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        for state in GOING {
            let mut a = row(&format!("ru-{state}"), 10);
            store.write_run(&a, &[], 0, Some(b"conv"), false).unwrap();
            a.state = state.into();
            store.put_run(&a, &[], 0).unwrap();
        }
        for state in ["done", "failed", "stopped", "budget", "killed"] {
            let mut a = row(&format!("ru-{state}"), 20);
            store.write_run(&a, &[], 0, Some(b"conv"), false).unwrap();
            a.state = state.into();
            a.ended_at = Some(99);
            store.put_run(&a, &[], 0).unwrap();
            assert_eq!(store.conversation(&a.id).unwrap(), None, "{state}");
            // A save that was on its way as the run ended.
            store.write_run(&a, &[], 0, Some(b"late"), true).unwrap();
            assert_eq!(store.conversation(&a.id).unwrap(), None, "{state}");
            // As an older salsa left it.
            store
                .conn
                .execute(
                    "UPDATE runs SET saved = ?2 WHERE id = ?1",
                    params![a.id, &b"old"[..]],
                )
                .unwrap();
        }
        let dropped = [2, 2, 2, 2].map(|n| store.drop_conversations(n).unwrap());
        assert_eq!(dropped, [2, 2, 1, 0]);
        for state in ["done", "failed", "stopped", "budget", "killed"] {
            assert_eq!(store.conversation(&format!("ru-{state}")).unwrap(), None);
        }
        for state in GOING {
            let kept = store.conversation(&format!("ru-{state}")).unwrap();
            assert_eq!(kept.as_deref(), Some(&b"conv"[..]), "{state}");
        }
    }

    /// [`GOING_SQL`] is [`GOING`], as SQL's list.
    #[test]
    fn going_sql_is_going() {
        let listed: Vec<String> = GOING.iter().map(|s| format!("'{s}'")).collect();
        assert_eq!(GOING_SQL, format!("({})", listed.join(", ")));
    }

    /// A person's runs going are counted in the store when one starts, whichever
    /// node starts it, so that two nodes don't give them twice the most; one that ended makes room,
    /// and another person's don't count.
    #[test]
    fn a_person_s_runs_going_are_counted_on_every_node() {
        let dir = tempfile::tempdir().unwrap();
        Store::open(dir.path()).unwrap();
        let mut a = Store::open(dir.path()).unwrap().on_node("a".into());
        let mut b = Store::open(dir.path()).unwrap().on_node("b".into());
        let mine = |n: usize| {
            let mut r = row(&format!("ru-{n}"), n as i64);
            r.owner = "u-a".into();
            r
        };
        for n in 0..16 {
            let s = if n % 2 == 0 { &mut a } else { &mut b };
            assert_eq!(
                s.claim_run(&mine(n), &[(0, "e".into())], 0, 16, None)
                    .unwrap(),
                Claimed::New
            );
        }
        assert_eq!(
            a.run_page("u-a", Which::Going, None, 100).unwrap().len(),
            16
        );
        assert_eq!(
            a.claim_run(&mine(16), &[], 0, 16, None).unwrap(),
            Claimed::TooMany,
            "the 17th, on a"
        );
        assert_eq!(
            b.claim_run(&mine(16), &[], 0, 16, None).unwrap(),
            Claimed::TooMany,
            "the 17th, on b"
        );
        assert_eq!(
            a.run_listed("ru-16").unwrap(),
            None,
            "a refused start writes nothing"
        );
        // Each is its starting node's.
        assert_eq!(
            a.run_listed("ru-1").unwrap().unwrap().node.as_deref(),
            Some("b")
        );
        assert_eq!(
            b.claim_run(&row("ru-other", 1), &[], 0, 16, None).unwrap(),
            Claimed::New
        );
        // Ended by its driver, b (only a run's driver writes it).
        let mut done = mine(3);
        done.state = "done".into();
        done.ended_at = Some(99);
        b.put_run(&done, &[], 0).unwrap();
        assert_eq!(
            b.claim_run(&mine(16), &[], 0, 16, None).unwrap(),
            Claimed::New
        );
        assert_eq!(
            a.claim_run(&mine(17), &[], 0, 16, None).unwrap(),
            Claimed::TooMany
        );
    }

    /// A start sent again with its key is the run it began, on every node and once it has ended,
    /// though its owner has the most runs going; another person's same key is their own; and a run
    /// forgotten takes its key with it.
    #[test]
    fn a_start_s_key_is_one_run_on_every_node() {
        let dir = tempfile::tempdir().unwrap();
        Store::open(dir.path()).unwrap();
        let mut a = Store::open(dir.path()).unwrap().on_node("a".into());
        let mut b = Store::open(dir.path()).unwrap().on_node("b".into());
        let key = |body: &str| StartKey {
            key: "k1".into(),
            body: body.into(),
        };
        let mine = |n: usize| {
            let mut r = row(&format!("ru-{n}"), n as i64);
            r.owner = "u-a".into();
            r
        };
        let first = Keyed {
            run: "ru-1".into(),
            body: "h1".into(),
        };
        assert_eq!(a.run_keyed("u-a", "k1").unwrap(), None);
        let claimed = a.claim_run(&mine(1), &[], 0, 1, Some(&key("h1"))).unwrap();
        assert_eq!(claimed, Claimed::New);
        // Again on the other node, with the most going: the same run, and what it asked for, for
        // the caller to compare.
        for body in ["h1", "h2"] {
            let again = b.claim_run(&mine(2), &[], 0, 1, Some(&key(body))).unwrap();
            assert_eq!(again, Claimed::Before(first.clone()));
        }
        assert_eq!(b.run_listed("ru-2").unwrap(), None, "nothing was written");
        assert_eq!(b.run_keyed("u-a", "k1").unwrap(), Some(first.clone()));
        let mut done = mine(1);
        done.state = "done".into();
        done.ended_at = Some(99);
        a.put_run(&done, &[], 0).unwrap();
        let again = b.claim_run(&mine(2), &[], 0, 1, Some(&key("h1"))).unwrap();
        assert_eq!(again, Claimed::Before(first));
        let theirs = b
            .claim_run(&row("ru-other", 1), &[], 0, 1, Some(&key("h1")))
            .unwrap();
        assert_eq!(theirs, Claimed::New);
        // A start refused for the most going leaves its key unused.
        let k2 = StartKey {
            key: "k2".into(),
            body: "h".into(),
        };
        assert_eq!(
            b.claim_run(&mine(3), &[], 0, 0, Some(&k2)).unwrap(),
            Claimed::TooMany
        );
        assert_eq!(b.run_keyed("u-a", "k2").unwrap(), None);
        assert!(a.delete_run("ru-1").unwrap());
        assert_eq!(a.run_keyed("u-a", "k1").unwrap(), None);
    }

    #[test]
    fn a_run_isn_t_kept_as_ended_without_the_time_it_ended() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        for state in ["done", "failed", "stopped", "budget", "killed"] {
            let mut r = row("ru-a", 10);
            store.put_run(&r, &[], 0).unwrap();
            r.state = state.into();
            let e = store.put_run(&r, &[], 0).unwrap_err().to_string();
            assert_eq!(
                e,
                format!("the run ru-a is {state} and says no time at which it ended")
            );
            let kept = store.run_listed("ru-a").unwrap().unwrap();
            assert_eq!(kept.state, "running");
        }
    }

    /// The ended runs are paged by when they ended, whenever they began: a long one that ends while
    /// a person pages through them comes before what they have read, and the next page skips none
    /// and has none twice; two that ended in the same second go by the order they were written in.
    #[test]
    fn a_run_that_ends_between_two_pages_is_neither_skipped_nor_shown_twice() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let mut put = |id: &str, created: i64, ended: Option<i64>| {
            let mut r = row(id, created);
            r.owner = "u-a".into();
            r.ended_at = ended;
            if ended.is_some() {
                r.state = "done".into();
            }
            store.put_run(&r, &[], 0).unwrap();
            store.run_page("u-a", Which::Ended, None, 100).unwrap()
        };
        let ids = |page: &[Listed]| page.iter().map(|l| l.id.clone()).collect::<Vec<_>>();
        // Begun first and still going, begun next and ended last, and three between.
        put("ru-long", 1, None);
        put("ru-slow", 2, Some(90));
        put("ru-a", 10, Some(20));
        put("ru-b", 30, Some(40));
        let all = put("ru-c", 35, Some(40));
        assert_eq!(ids(&all), ["ru-slow", "ru-c", "ru-b", "ru-a"]);
        let read = &all[..2];
        let after = Some(read[1].key(Which::Ended));
        let all = put("ru-long", 1, Some(100));
        assert_eq!(all[0].id, "ru-long");
        let next = store.run_page("u-a", Which::Ended, after, 100).unwrap();
        assert_eq!(ids(&next), ["ru-b", "ru-a"]);
    }

    /// With 2,000 ended runs, a page is one bounded read, newest first, by the
    /// person's index (no scan of the runs, no sort), and pages back to the oldest; the runs going
    /// are read by their own index; a run's events are read after a sequence number with its card.
    #[test]
    fn a_person_s_runs_are_read_a_page_at_a_time_to_the_oldest() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        const MANY: usize = 2000;
        let tx_rows: Vec<RunRow> = (0..MANY)
            .map(|n| {
                let mut r = row(&format!("ru-{n:04}"), (n / 3) as i64);
                r.owner = "u-a".into();
                r.state = "done".into();
                r.ended_at = Some(9_000 + (n / 3) as i64);
                r.card = Some(format!(r#"{{"id":"ru-{n:04}"}}"#));
                r
            })
            .collect();
        for r in &tx_rows {
            store.put_run(r, &[(0, "e0".into())], 0).unwrap();
        }
        let mut going = row("ru-going", 10);
        going.owner = "u-a".into();
        store.put_run(&going, &[], 0).unwrap();
        store.put_run(&row("ru-theirs", 5000), &[], 0).unwrap();

        let page = store.run_page("u-a", Which::Ended, None, 51).unwrap();
        assert_eq!(page.len(), 51, "a page and one more, no more");
        assert_eq!(page[0].id, "ru-1999");
        assert_eq!(page[0].card.as_deref(), Some(r#"{"id":"ru-1999"}"#));
        // Created in the same second, they are in the order they were written in.
        assert_eq!(page[1].id, "ru-1998");
        let mut seen = Vec::new();
        let mut before = None;
        loop {
            let page = store.run_page("u-a", Which::Ended, before, 200).unwrap();
            let Some(last) = page.last() else { break };
            before = Some(last.key(Which::Ended));
            seen.extend(page.into_iter().map(|l| l.id));
        }
        assert_eq!(seen.len(), MANY);
        assert_eq!(seen.last().map(String::as_str), Some("ru-0000"));
        let want: Vec<String> = (0..MANY).rev().map(|n| format!("ru-{n:04}")).collect();
        assert_eq!(seen, want);
        let all = store.run_page("u-a", Which::All, None, 3).unwrap();
        let ids: Vec<&str> = all.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(ids, ["ru-1999", "ru-1998", "ru-1997"]);
        let going_ids: Vec<String> = store
            .run_page("u-a", Which::Going, None, 200)
            .unwrap()
            .into_iter()
            .map(|l| l.id)
            .collect();
        assert_eq!(going_ids, ["ru-going"]);

        // The reads' plans, on SQLite: each by its index, with no scan of the table and no sort.
        if store.backend() == crate::db::Backend::Sqlite {
            let plan = |sql: &str| -> String {
                let rows: Vec<String> = store
                    .conn
                    .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                    .unwrap()
                    .query_map(params!["u-a", 9, 9, 50], |r| r.get::<_, String>(3))
                    .unwrap()
                    .collect::<crate::db::Result<_>>()
                    .unwrap();
                rows.join("\n")
            };
            for (which, index) in [(Which::Ended, "runs_ended"), (Which::All, "runs_owner")] {
                let page = plan(&page_sql(which));
                assert!(
                    page.contains(&format!("SEARCH r USING INDEX {index}")),
                    "{page}"
                );
                assert!(!page.contains("TEMP B-TREE"), "{page}");
            }
            let going = plan(&format!(
                "SELECT {LISTED} FROM runs r LEFT JOIN run_heads h ON h.run = r.id \
                 WHERE r.state IN {GOING_SQL} AND r.owner = ?1 AND ?2 = ?3 AND ?4 = ?4"
            ));
            assert!(going.contains("SEARCH r USING INDEX runs_state"), "{going}");
        }

        // A run's events after a sequence number, with the run as a list has it.
        store
            .put_run(
                &going,
                &[(0, "e0".into()), (1, "e1".into()), (2, "e2".into())],
                0,
            )
            .unwrap();
        let (run, events, newest) = store
            .run_events_after("ru-going", Some(0), 1)
            .unwrap()
            .unwrap();
        assert_eq!(run.id, "ru-going");
        assert!(!run.ended());
        assert_eq!(events, [(1, "e1".to_owned())]);
        assert_eq!(newest, Some(2));
        let (_, events, _) = store
            .run_events_after("ru-going", None, 10)
            .unwrap()
            .unwrap();
        assert_eq!(events.len(), 3);
        assert!(
            store
                .run_events_after("ru-none", None, 10)
                .unwrap()
                .is_none()
        );
        let kept = store.kept_run("ru-0007").unwrap().unwrap();
        assert_eq!(kept.row.card.as_deref(), Some(r#"{"id":"ru-0007"}"#));
        assert_eq!(kept.events, [(0, "e0".to_owned())]);
    }

    /// A node's start reads every run of its own that hasn't ended, however many
    /// (more than the 500 runs it once read), each with its events, and none that ended or that
    /// another node drives.
    #[test]
    fn a_node_s_start_reads_every_run_of_its_own_going() {
        let dir = tempfile::tempdir().unwrap();
        Store::open(dir.path()).unwrap();
        let mut a = Store::open(dir.path()).unwrap().on_node("a".into());
        let mut b = Store::open(dir.path()).unwrap().on_node("b".into());
        for n in 0..700 {
            let mut r = row(&format!("ru-{n:03}"), n);
            if n % 7 == 0 {
                r.state = "done".into();
                r.ended_at = Some(99);
            }
            let events = [(5, format!("e5-{n}")), (6, format!("e6-{n}"))];
            if n % 10 == 3 {
                b.put_run(&r, &events, 5).unwrap();
            } else {
                a.put_run(&r, &events, 5).unwrap();
            }
        }
        let going = a.going_runs().unwrap();
        let want: Vec<String> = (0..700)
            .filter(|n| n % 7 != 0 && n % 10 != 3)
            .map(|n| format!("ru-{n:03}"))
            .collect();
        let ids: Vec<&str> = going.iter().map(|k| k.row.id.as_str()).collect();
        assert_eq!(ids, want);
        assert!(going.len() > 500);
        for kept in &going {
            let n = &kept.row.id[3..].trim_start_matches('0');
            let n = if n.is_empty() { "0" } else { n };
            assert_eq!(
                kept.events,
                [(5, format!("e5-{n}")), (6, format!("e6-{n}"))]
            );
        }
    }
}
