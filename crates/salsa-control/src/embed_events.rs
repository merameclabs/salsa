//! The embed kit's events stream, in the store: every
//! node writes what happens on it here, and any node reads what happened on all of them, so that
//! an embedder's backend follows one stream whichever node each of its requests reaches.
//!
//! - **A `seq` is the store's,** given in the writer's transaction: the newest given (the mark
//!   `last`) + 1. Writes take turns (one writer at a time on both stores: [`crate::db`]), so the
//!   order of the `seq`s is the order they are committed in, and a follower that read up to one
//!   never finds a lower one later. A store's first is one above the `base` its first writer
//!   gives (the edge's clock, in microseconds): above every `seq` a server gave before its events
//!   were the store's, as each of its starts' were above the one before.
//! - **Kept:** each owner's newest [`KEEP`], and of those the newest that are [`KEEP_BYTES`]
//!   together: an answer has all of them at once, so their size is what a read holds in memory. The mark `dropped:OWNER` is the newest of the owner's
//!   dropped for room.
//! - **Open sessions:** `embed_sessions` has the `session.started` of each of an owner's sessions
//!   that hasn't ended, by the session, with the node that holds it.
//! - **A node's start** ([`Store::embed_events_start`]) forgets that node's open sessions (a
//!   restart ends them all), and, when the node had started before, takes a `seq` that no event
//!   has as the mark `started`, the newest restart's. Its restart lost what its memory held: the
//!   ends of its sessions, if it stopped unclean, and the confirmations held on it, which it
//!   forgets with no event of their own (`approvals_forget_node`). So an `after` below `started`
//!   is `missed`, as one server's restart's always was. A node's first start loses nothing and
//!   says nothing, but a store's first start is its `started`.
//! - **Bodies** are the edge's, sealed: a held command is the agent's words.

use anyhow::Result;

use crate::db::{Connection, OptionalExtension, TransactionBehavior, params};
use crate::store::Store;

/// How many of an owner's events are kept.
pub const KEEP: usize = 256;

/// How many bytes of an owner's events are kept, their bodies together (the newest one always).
pub const KEEP_BYTES: usize = 1 << 20;

/// What an event does to its owner's open sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sessions<'a> {
    /// Nothing.
    Same,
    /// `session.started` of this session: it is open.
    Opens(&'a str),
    /// `session.ended` of this session: it isn't.
    Ends(&'a str),
}

/// One event to write: its owner, its body (sealed by the edge) and what it does to the owner's
/// open sessions.
#[derive(Debug, Clone, Copy)]
pub struct NewEvent<'a> {
    pub owner: &'a str,
    pub body: &'a [u8],
    pub sessions: Sessions<'a>,
}

/// One answer to a follower: the owner's events after its `after` (each `seq` and body), the
/// `after` to ask with next (the newest `seq` given), whether some were missed, and its sessions
/// open now (each `session.started`'s `seq` and body) when it starts or starts again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    pub events: Vec<(i64, Vec<u8>)>,
    pub after: i64,
    pub missed: bool,
    pub sessions: Option<Vec<(i64, Vec<u8>)>>,
}

fn mark(conn: &Connection, name: &str) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT seq FROM embed_marks WHERE name = ?1",
            params![name],
            |r| r.get(0),
        )
        .optional()?)
}

fn set_mark(conn: &Connection, name: &str, seq: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO embed_marks (name, seq) VALUES (?1, ?2) \
         ON CONFLICT (name) DO UPDATE SET seq = excluded.seq",
        params![name, seq],
    )?;
    Ok(())
}

/// Takes `n` `seq`s, in a writer's transaction: the first of them.
fn take(conn: &Connection, n: usize, base: i64) -> Result<i64> {
    let first = mark(conn, "last")?.unwrap_or(base) + 1;
    set_mark(conn, "last", first + i64::try_from(n)? - 1)?;
    Ok(first)
}

/// Forgets through `tx` the open sessions of the node `node`, which another node gave up,
/// as its own start would: they ended with it, unsaid, and so did the
/// confirmations held on it. So the mark `started` moves, to a `seq` no event has, and a follower
/// from before it is told it missed events, and reads the sessions open now. How many were
/// forgotten. A store whose stream never began moves no mark.
pub(crate) fn forget_node_in(tx: &Connection, node: &str) -> Result<usize> {
    let forgotten = tx.execute("DELETE FROM embed_sessions WHERE node = ?1", params![node])?;
    if let Some(last) = mark(tx, "last")? {
        let seq = take(tx, 1, last)?;
        set_mark(tx, "started", seq)?;
    }
    Ok(forgotten)
}

/// An owner's events after a `seq`, each with its own `seq` and its sealed body, and whether some
/// after it are gone.
pub type Since = (Vec<(i64, Vec<u8>)>, bool);

impl Store {
    /// This connection's node starts (`base`: the edge's clock in microseconds): its open sessions
    /// are forgotten, and a restart of it, or the store's first start, is the mark `started`.
    /// The newest `seq` given after it.
    pub fn embed_events_start(&mut self, base: i64) -> Result<i64> {
        let node = self.node.clone().unwrap_or_default();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM embed_sessions WHERE node = ?1", params![node])?;
        let first = mark(&tx, "last")?.is_none();
        let own = format!("start:{node}");
        let again = mark(&tx, &own)?.is_some();
        let last = if first || again {
            let seq = take(&tx, 1, base)?;
            set_mark(&tx, "started", seq)?;
            seq
        } else {
            mark(&tx, "last")?.unwrap_or_default()
        };
        set_mark(&tx, &own, last)?;
        tx.commit()?;
        Ok(last)
    }

    /// Writes `events`, in order, each with the next `seq` (the first one above `base` when the
    /// store has given none), keeping each owner's newest ([`KEEP`], [`KEEP_BYTES`]): their `seq`s.
    pub fn embed_events_append(&mut self, events: &[NewEvent<'_>], base: i64) -> Result<Vec<i64>> {
        if events.is_empty() {
            return Ok(Vec::new());
        }
        let node = self.node.clone().unwrap_or_default();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let first = take(&tx, events.len(), base)?;
        let mut seqs = Vec::with_capacity(events.len());
        let mut owners: Vec<&str> = Vec::new();
        for (seq, event) in (first..).zip(events) {
            tx.execute(
                "INSERT INTO embed_events (seq, owner, node, body) VALUES (?1, ?2, ?3, ?4)",
                params![seq, event.owner, node, event.body],
            )?;
            match event.sessions {
                Sessions::Same => {}
                Sessions::Opens(session) => {
                    tx.execute(
                        "INSERT INTO embed_sessions (session, owner, node, seq, body) \
                         VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (session) DO UPDATE SET \
                         owner = excluded.owner, node = excluded.node, seq = excluded.seq, \
                         body = excluded.body",
                        params![session, event.owner, node, seq, event.body],
                    )?;
                }
                Sessions::Ends(session) => {
                    tx.execute(
                        "DELETE FROM embed_sessions WHERE session = ?1 AND owner = ?2",
                        params![session, event.owner],
                    )?;
                }
            }
            if !owners.contains(&event.owner) {
                owners.push(event.owner);
            }
            seqs.push(seq);
        }
        for owner in owners {
            // The newest of the owner's that isn't kept, if any.
            let gone: Option<i64> = tx
                .query_row(
                    "SELECT seq FROM (SELECT seq, \
                     ROW_NUMBER() OVER (ORDER BY seq DESC) AS n, \
                     SUM(LENGTH(body)) OVER (ORDER BY seq DESC) AS bytes \
                     FROM embed_events WHERE owner = ?1) AS kept \
                     WHERE n > ?2 OR (n > 1 AND bytes > ?3) ORDER BY seq DESC LIMIT 1",
                    params![owner, i64::try_from(KEEP)?, i64::try_from(KEEP_BYTES)?],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(gone) = gone {
                tx.execute(
                    "DELETE FROM embed_events WHERE owner = ?1 AND seq <= ?2",
                    params![owner, gone],
                )?;
                set_mark(&tx, &format!("dropped:{owner}"), gone)?;
            }
        }
        tx.commit()?;
        Ok(seqs)
    }

    /// The newest `seq` given: what a node that waits for another's events looks at.
    pub fn embed_events_last(&self) -> Result<Option<i64>> {
        mark(&self.conn, "last")
    }

    /// The last `seq` that the webhook `id` was sent, or passed over: `None` before its first.
    pub fn webhook_cursor(&self, id: &str) -> Result<Option<i64>> {
        mark(&self.conn, &format!("webhook:{id}"))
    }

    /// Moves the webhook `id`'s cursor on to `seq`: never back.
    pub fn webhook_sent(&self, id: &str, seq: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO embed_marks (name, seq) VALUES (?1, ?2) ON CONFLICT (name) DO UPDATE \
             SET seq = excluded.seq WHERE excluded.seq > embed_marks.seq",
            params![format!("webhook:{id}"), seq],
        )?;
        Ok(())
    }

    /// `owner`'s events after `seq` that are still kept, oldest first, and whether some were
    /// dropped for room: a webhook's, whose receiver may be away over a restart, which loses it
    /// none of them (as it loses a follower none that it says it `missed`).
    pub fn embed_events_since(&self, owner: &str, seq: i64) -> Result<Since> {
        let events = self
            .conn
            .prepare(
                "SELECT seq, body FROM embed_events WHERE owner = ?1 AND seq > ?2 ORDER BY seq",
            )?
            .query_map(params![owner, seq], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<crate::db::Result<Vec<_>>>()?;
        let dropped = mark(&self.conn, &format!("dropped:{owner}"))?.unwrap_or_default();
        Ok((events, dropped > seq))
    }

    /// `owner`'s events after `after` (all those kept, with none or 0), read as of one moment:
    /// - an `after` below the newest restart (`started`), or beyond the newest `seq`, is from
    ///   before it, or another store's: `missed`, with the events from the restart on;
    /// - one below the newest of the owner's dropped for room: `missed`, with all kept;
    /// - with no `after`, or `missed`, the owner's sessions open now.
    pub fn embed_events_read(&mut self, owner: &str, after: Option<i64>) -> Result<Read> {
        let tx = self.conn.transaction()?;
        let after = after.filter(|&a| a > 0);
        let last = mark(&tx, "last")?.unwrap_or_default();
        let started = mark(&tx, "started")?.unwrap_or_default();
        let dropped = mark(&tx, &format!("dropped:{owner}"))?.unwrap_or_default();
        let restarted = after.is_some_and(|a| a < started || a > last);
        let from = if restarted {
            started
        } else {
            after.unwrap_or(0)
        };
        let missed = restarted || after.is_some_and(|a| a < dropped);
        let rows = |sql: &str, args: &[&dyn crate::db::ToSql]| -> Result<Vec<(i64, Vec<u8>)>> {
            Ok(tx
                .prepare(sql)?
                .query_map(args, |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<crate::db::Result<Vec<_>>>()?)
        };
        let events = rows(
            "SELECT seq, body FROM embed_events WHERE owner = ?1 AND seq > ?2 ORDER BY seq",
            &[&owner, &from],
        )?;
        let sessions = if after.is_none() || missed {
            Some(rows(
                "SELECT seq, body FROM embed_sessions WHERE owner = ?1 ORDER BY seq",
                &[&owner],
            )?)
        } else {
            None
        };
        tx.commit()?;
        Ok(Read {
            events,
            after: last,
            missed,
            sessions,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "sp-a";
    const B: &str = "sp-b";
    const BASE: i64 = 1_000;

    fn node(dir: &std::path::Path, name: &str) -> Store {
        Store::open(dir).unwrap().on_node(name.to_owned())
    }

    fn event<'a>(owner: &'a str, body: &'a str) -> NewEvent<'a> {
        NewEvent {
            owner,
            body: body.as_bytes(),
            sessions: Sessions::Same,
        }
    }

    fn bodies(list: &[(i64, Vec<u8>)]) -> Vec<String> {
        list.iter()
            .map(|(_, b)| String::from_utf8(b.clone()).unwrap())
            .collect()
    }

    /// Two nodes of one store write one stream: each `seq` once and in order, which a follower
    /// that reads from either in turn follows with its `after`, missing nothing and reading
    /// nothing twice.
    #[test]
    fn two_nodes_write_one_stream() {
        let dir = tempfile::tempdir().unwrap();
        let (mut one, mut two) = (node(dir.path(), "n1"), node(dir.path(), "n2"));
        let start = one.embed_events_start(BASE).unwrap();
        assert_eq!(start, BASE + 1, "a store's first start takes the first seq");
        assert_eq!(
            two.embed_events_start(BASE * 9).unwrap(),
            start,
            "a node's first start in a store that has begun takes none"
        );
        let mut after = None;
        let mut seen = Vec::new();
        for i in 0..6 {
            let (writer, reader) = if i % 2 == 0 {
                (&mut one, &mut two)
            } else {
                (&mut two, &mut one)
            };
            let body = format!("e{i}");
            let seqs = writer
                .embed_events_append(&[event(A, &body), event(B, "theirs")], BASE)
                .unwrap();
            assert_eq!(seqs.len(), 2);
            let read = reader.embed_events_read(A, after).unwrap();
            assert!(!read.missed);
            assert_eq!(read.sessions.is_some(), after.is_none());
            assert_eq!(read.after, seqs[1]);
            seen.extend(bodies(&read.events));
            after = Some(read.after);
        }
        assert_eq!(seen, ["e0", "e1", "e2", "e3", "e4", "e5"]);
        assert_eq!(one.embed_events_last().unwrap(), after);
    }

    /// A session opened on one node is open at the other's read; its end closes it; a node's
    /// restart forgets its own and is `missed` to an `after` from before it, with the events from
    /// the restart on.
    #[test]
    fn a_restart_forgets_its_nodes_sessions_and_is_missed() {
        let dir = tempfile::tempdir().unwrap();
        let (mut one, mut two) = (node(dir.path(), "n1"), node(dir.path(), "n2"));
        one.embed_events_start(BASE).unwrap();
        two.embed_events_start(BASE).unwrap();
        let open = |s: &'static str| NewEvent {
            owner: A,
            body: s.as_bytes(),
            sessions: Sessions::Opens(s),
        };
        one.embed_events_append(&[open("s1"), open("s2")], BASE)
            .unwrap();
        two.embed_events_append(&[open("s3")], BASE).unwrap();
        let ended = NewEvent {
            owner: A,
            body: b"s1 ended",
            sessions: Sessions::Ends("s1"),
        };
        one.embed_events_append(&[ended], BASE).unwrap();
        let read = two.embed_events_read(A, None).unwrap();
        assert_eq!(bodies(read.sessions.as_ref().unwrap()), ["s2", "s3"]);
        let before = read.after;
        // Node 1 restarts: its s2 is no longer open, and an after from before is missed.
        let restart = one.embed_events_start(BASE).unwrap();
        assert_eq!(restart, before + 1);
        two.embed_events_append(&[event(A, "new")], BASE).unwrap();
        let read = two.embed_events_read(A, Some(before)).unwrap();
        assert!(read.missed);
        assert_eq!(bodies(&read.events), ["new"]);
        assert_eq!(bodies(read.sessions.as_ref().unwrap()), ["s3"]);
        let next = one.embed_events_read(A, Some(read.after)).unwrap();
        assert!(!next.missed && next.events.is_empty() && next.sessions.is_none());
        // An after beyond the newest is another store's.
        let far = one.embed_events_read(A, Some(read.after + 5)).unwrap();
        assert!(far.missed);
        assert_eq!(bodies(&far.events), ["new"]);
        // An after from before the store gave its first seq (a server whose events were in its
        // memory) is missed too.
        assert!(one.embed_events_read(A, Some(BASE - 7)).unwrap().missed);
    }

    /// However large an owner's events are, those kept are at most KEEP_BYTES together, which is
    /// what a read holds; what was dropped for it is missed, and another owner's stay.
    #[test]
    fn an_owners_events_are_bounded_by_their_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let mut one = node(dir.path(), "n1");
        one.embed_events_start(BASE).unwrap();
        one.embed_events_append(&[event(B, "theirs")], BASE)
            .unwrap();
        let large = "x".repeat(KEEP_BYTES / 10);
        let mut first = None;
        for _ in 0..KEEP / 8 {
            let seqs = one
                .embed_events_append(&[event(A, &large), event(A, &large)], BASE)
                .unwrap();
            first.get_or_insert(seqs[0]);
        }
        let held = |read: &Read| read.events.iter().map(|(_, b)| b.len()).sum::<usize>();
        let read = one.embed_events_read(A, first).unwrap();
        assert!(read.missed, "what was dropped is said");
        assert_eq!(read.events.len(), 10);
        assert!(held(&read) <= KEEP_BYTES, "{}", held(&read));
        assert_eq!(read.events.last().unwrap().0, read.after, "the newest stay");
        let last = read.events[0].0;
        assert!(!one.embed_events_read(A, Some(last)).unwrap().missed);
        // One larger than that alone is kept while it is the newest.
        let huge = "y".repeat(KEEP_BYTES + 1);
        one.embed_events_append(&[event(A, &huge)], BASE).unwrap();
        assert_eq!(one.embed_events_read(A, None).unwrap().events.len(), 1);
        one.embed_events_append(&[event(A, "small")], BASE).unwrap();
        assert_eq!(
            bodies(&one.embed_events_read(A, None).unwrap().events),
            ["small"]
        );
        assert_eq!(one.embed_events_read(B, None).unwrap().events.len(), 1);
    }

    /// Each owner's newest KEEP are kept; an after below the newest dropped is missed.
    #[test]
    fn an_owners_newest_are_kept_and_older_ones_missed() {
        let dir = tempfile::tempdir().unwrap();
        let mut one = node(dir.path(), "n1");
        one.embed_events_start(BASE).unwrap();
        let first = one.embed_events_append(&[event(A, "first")], BASE).unwrap()[0];
        let many: Vec<NewEvent<'_>> = (0..KEEP).map(|_| event(A, "more")).collect();
        one.embed_events_append(&many, BASE).unwrap();
        one.embed_events_append(&[event(B, "b")], BASE).unwrap();
        let read = one.embed_events_read(A, Some(first - 1)).unwrap();
        assert!(read.missed);
        assert_eq!(read.events.len(), KEEP);
        assert!(read.sessions.is_some());
        let read = one.embed_events_read(A, Some(first)).unwrap();
        assert!(!read.missed);
        assert_eq!(read.events.len(), KEEP);
        assert_eq!(one.embed_events_read(B, None).unwrap().events.len(), 1);
    }
}
