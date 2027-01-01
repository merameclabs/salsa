//! An agent's `[limits]` across the nodes: what one node keeps in its memory,
//! kept in the store while other nodes are up, so that N nodes don't
//! give an agent N times each.
//!
//! - **Its sessions, exactly:** each open in progress is a claim ([`Store::claim_agent_session`]),
//!   written in one immediate transaction (the store's writer lock, on both stores) after counting
//!   the agent's sessions and claims on the other nodes that aren't gone. The claiming node counts
//!   its own from its memory, which holds every one of them. A claim goes when its open ends
//!   ([`Store::unclaim_agent_session`]): by then an open session's place (`agent_nodes`) is
//!   written, so at every moment each session is counted once at least, never none.
//! - **Its calls a minute, exactly:** one bucket in the store ([`Store::take_call`]), taken from in
//!   one immediate transaction and refilled by the store's clock, so every node's calls come out
//!   of one bucket, in the order the store took them.
//! - **A node gone** counts for nothing: its rows are passed over, and its start deletes its claims.

use anyhow::Result;

use crate::db::{TransactionBehavior, params};
use crate::nodes::GONE_AFTER;
use crate::store::Store;

/// A call taken, or the calls left in the bucket when not.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Taken {
    Yes,
    /// Less than one call was left: how much.
    No {
        left: f64,
    },
}

/// A bucket untouched for this long is full, whatever was left in it.
const FULL_AFTER_MS: i64 = 60_000;

/// What counts a node's rows: it is up, by the store's clock `?2`.
const UP: &str = "n.stopped_at = 0 AND n.seen_at >= ?2";

impl Store {
    /// The store's clock less [`GONE_AFTER`]: a node seen since is up.
    fn up_since(&self) -> Result<i64> {
        Ok(self.store_clock_ms()? - GONE_AFTER.as_millis() as i64)
    }

    /// The sessions and opens in progress of `principal` on the nodes other than this
    /// connection's that are up.
    fn agent_sessions_elsewhere(
        conn: &crate::db::Connection,
        principal: &str,
        since: i64,
        me: &str,
    ) -> Result<u32> {
        let count = |table: &str| -> Result<i64> {
            Ok(conn.query_row(
                &format!(
                    "SELECT count(*) FROM {table} a JOIN nodes n ON n.name = a.node \
                     WHERE a.principal = ?1 AND {UP} AND a.node <> ?3"
                ),
                params![principal, since, me],
                |r| r.get(0),
            )?)
        };
        Ok((count("agent_nodes")? + count("agent_claims")?).clamp(0, u32::MAX as i64) as u32)
    }

    /// Claims one more session for `principal`, opening on this connection's node, which counts
    /// `here` of its sessions and opens already, this one among them: false, writing nothing, when
    /// those and the other up nodes' come to more than `most`. `claim` names it for
    /// [`Store::unclaim_agent_session`].
    pub fn claim_agent_session(
        &mut self,
        claim: &str,
        principal: &str,
        here: u32,
        most: u32,
    ) -> Result<bool> {
        let me = self.node.clone().unwrap_or_default();
        let now = self.store_clock_ms()?;
        let since = self.up_since()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let elsewhere = Self::agent_sessions_elsewhere(&tx, principal, since, &me)?;
        if u64::from(elsewhere) + u64::from(here) > u64::from(most) {
            tx.rollback()?;
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO agent_claims (id, principal, node, at) VALUES (?1, ?2, ?3, ?4)",
            params![claim, principal, me, now],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// The open that claimed `claim` ended.
    pub fn unclaim_agent_session(&mut self, claim: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM agent_claims WHERE id = ?1", params![claim])?;
        Ok(())
    }

    /// `principal`'s sessions and opens in progress on the nodes other than this connection's
    /// that are up: what [`Self::claim_agent_session`] counts, for its tests.
    #[cfg(test)]
    pub(crate) fn agent_sessions_on_others(&self, principal: &str) -> Result<u32> {
        let me = self.node.clone().unwrap_or_default();
        Self::agent_sessions_elsewhere(&self.conn, principal, self.up_since()?, &me)
    }

    /// One call of `principal`, whose bucket holds `per_minute` calls and refills continuously: taken
    /// from the instance's one bucket, or refused with what is left, taking nothing.
    ///
    /// One statement: the bucket's refill and the call taken
    /// from it in its upsert, by the store's clock read once. Its row's lock is all it needs, not
    /// the store's writer lock ([`crate::db::Connection::execute_unlocked`]): two nodes' calls at
    /// once take their bucket's row in turn, the second made of what the first left, and a clock
    /// read older than the bucket's time (the first's) refills nothing. A refusal writes nothing:
    /// the refill it would have kept is the next call's.
    pub fn take_call(&mut self, principal: &str, per_minute: u32) -> Result<Taken> {
        if per_minute == 0 {
            return Ok(Taken::No { left: 0.0 });
        }
        let cap = i64::from(per_minute) * 1000;
        let mut args: Vec<crate::db::Value> =
            vec![principal.into(), cap.into(), i64::from(per_minute).into()];
        let now = match self.conn.backend() {
            crate::db::Backend::Sqlite => {
                args.push((crate::store::now_ms() as i64).into());
                "?4"
            }
            crate::db::Backend::Postgres => {
                "CAST(EXTRACT(EPOCH FROM clock_timestamp()) * 1000 AS BIGINT)"
            }
        };
        // The refill: per_minute calls in 60,000 ms, so per_minute thousandths a ms over 60. Its
        // time never goes back: a clock behind the last call's refills nothing. `excluded.at` is
        // the clock's one reading.
        let elapsed = "CASE WHEN excluded.at > agent_buckets.at \
                       THEN excluded.at - agent_buckets.at ELSE 0 END";
        let refilled = format!(
            "CASE WHEN agent_buckets.left_milli + ({elapsed}) * ?3 / 60 > ?2 THEN ?2 \
             ELSE agent_buckets.left_milli + ({elapsed}) * ?3 / 60 END"
        );
        let taken = self.conn.execute_unlocked(
            &format!(
                "INSERT INTO agent_buckets (principal, left_milli, at) VALUES (?1, ?2 - 1000, {now}) \
                 ON CONFLICT (principal) DO UPDATE SET left_milli = {refilled} - 1000, \
                   at = CASE WHEN excluded.at > agent_buckets.at THEN excluded.at \
                     ELSE agent_buckets.at END \
                 WHERE {refilled} >= 1000"
            ),
            crate::db::params_from_iter(args),
        )? == 1;
        if taken {
            return Ok(Taken::Yes);
        }
        // Refused: what is left, as the refill stands now.
        let now = self.store_clock_ms()?;
        let (left, at): (i64, i64) = self.conn.query_row(
            "SELECT left_milli, at FROM agent_buckets WHERE principal = ?1",
            params![principal],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let refilled =
            left.saturating_add((now - at).max(0).saturating_mul(i64::from(per_minute)) / 60);
        Ok(Taken::No {
            left: cap.min(refilled) as f64 / 1000.0,
        })
    }

    /// Forgets the buckets untouched for a minute: they are full, and a full bucket needs no row.
    pub fn tidy_call_buckets(&mut self) -> Result<usize> {
        let now = self.store_clock_ms()?;
        Ok(self.conn.execute(
            "DELETE FROM agent_buckets WHERE at < ?1",
            params![now - FULL_AFTER_MS],
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nodes::{PublicKey, Starting};

    fn start(store: &mut Store, name: &str) {
        let starting = Starting {
            name: name.into(),
            id: format!("id-{name}"),
            machine: "m".into(),
            address: format!("{name}:8443"),
            version: "0".into(),
            key: PublicKey {
                kid: format!("nk-{name:0>16}"),
                public_key: vec![name.as_bytes()[0]; 32],
            },
        };
        store
            .node_start(&starting, crate::store::now_ms() as i64)
            .unwrap();
    }

    /// Two nodes' connections to one store.
    fn two() -> (tempfile::TempDir, Store, Store) {
        let dir = tempfile::tempdir().unwrap();
        let mut a = Store::open(dir.path()).unwrap().on_node("a".into());
        let mut b = Store::open(dir.path()).unwrap().on_node("b".into());
        start(&mut a, "a");
        start(&mut b, "b");
        (dir, a, b)
    }

    fn place(store: &mut Store, handle: &str, principal: &str) {
        store
            .place_agent(&crate::nodes::AgentPlace {
                handle: handle.into(),
                principal: principal.into(),
                run: String::new(),
                open_key: None,
                target: "t".into(),
                idle_ttl_ms: 1000,
                created: 1,
            })
            .unwrap();
    }

    /// An agent's sessions are counted on every node, its open sessions and
    /// its opens in progress, so two nodes don't give it twice its `[limits] sessions`; a gone
    /// node's count for nothing, and a node's start forgets its own claims.
    #[test]
    fn an_agent_s_sessions_are_counted_on_every_node_up() {
        let (_dir, mut a, mut b) = two();
        // a: one session open, one opening (it counts both itself: here = 2).
        place(&mut a, "sh-1", "dev");
        assert!(a.claim_agent_session("c-a1", "dev", 2, 2).unwrap());
        assert_eq!(b.agent_sessions_on_others("dev").unwrap(), 2);
        // b's first open: 2 elsewhere and its own 1 is over 2.
        assert!(!b.claim_agent_session("c-b1", "dev", 1, 2).unwrap());
        assert!(b.claim_agent_session("c-b1", "dev", 1, 3).unwrap());
        // Another agent's are its own.
        assert!(b.claim_agent_session("c-b2", "sp-other", 1, 1).unwrap());
        assert_eq!(a.agent_sessions_on_others("dev").unwrap(), 1);
        // The open ends: its claim goes.
        b.unclaim_agent_session("c-b1").unwrap();
        assert_eq!(a.agent_sessions_on_others("dev").unwrap(), 0);
        // a stops: gone, its rows count for nothing.
        assert!(a.node_stopped("a", "id-a").unwrap());
        assert_eq!(b.agent_sessions_on_others("dev").unwrap(), 0);
        assert!(b.claim_agent_session("c-b3", "dev", 1, 1).unwrap());
        // b starts again: its claims (and places) are gone with its last run.
        start(&mut b, "b");
        start(&mut a, "a");
        assert_eq!(a.agent_sessions_on_others("dev").unwrap(), 0);
        assert_eq!(a.agent_sessions_on_others("sp-other").unwrap(), 0);
    }

    /// An agent's calls come out of one bucket in the store, whichever node
    /// takes them: `per_minute` at once, then one each 60 / `per_minute` s; a refused call takes
    /// nothing, and says what is left.
    #[test]
    fn an_agent_s_calls_come_out_of_one_bucket_on_every_node() {
        let (_dir, mut a, mut b) = two();
        for i in 0..6 {
            let node = if i % 2 == 0 { &mut a } else { &mut b };
            assert_eq!(node.take_call("dev", 6).unwrap(), Taken::Yes, "call {i}");
        }
        let Taken::No { left } = b.take_call("dev", 6).unwrap() else {
            panic!("a seventh call in the minute");
        };
        assert!(left < 1.0, "{left}");
        let Taken::No { left: again } = a.take_call("dev", 6).unwrap() else {
            panic!("an eighth");
        };
        assert!(
            again >= left,
            "a refusal takes nothing: {left} then {again}"
        );
        // Another agent's bucket is its own.
        assert_eq!(a.take_call("sp-other", 6).unwrap(), Taken::Yes);
        // A call whose clock reads behind the last one's (it read it while that one held the
        // lock) refills nothing, and leaves the bucket's time where it was.
        a.conn
            .execute(
                "UPDATE agent_buckets SET at = at + 30000 WHERE principal = 'dev'",
                [],
            )
            .unwrap();
        let at = |s: &Store| -> i64 {
            s.conn
                .query_row(
                    "SELECT at FROM agent_buckets WHERE principal = 'dev'",
                    [],
                    |r| r.get(0),
                )
                .unwrap()
        };
        let ahead = at(&a);
        assert!(matches!(b.take_call("dev", 6).unwrap(), Taken::No { .. }));
        assert_eq!(at(&b), ahead, "the bucket's time never goes back");
        a.conn
            .execute(
                "UPDATE agent_buckets SET at = at - 30000 WHERE principal = 'dev'",
                [],
            )
            .unwrap();
        // Ten seconds later, by the store's clock, one more call (6 a minute).
        a.conn
            .execute("UPDATE agent_buckets SET at = at - 10000", [])
            .unwrap();
        assert_eq!(b.take_call("dev", 6).unwrap(), Taken::Yes);
        assert!(matches!(a.take_call("dev", 6).unwrap(), Taken::No { .. }));
        // A minute untouched: full, and its row goes.
        a.conn
            .execute("UPDATE agent_buckets SET at = at - 60001", [])
            .unwrap();
        assert_eq!(a.tidy_call_buckets().unwrap(), 2);
        for _ in 0..6 {
            assert_eq!(b.take_call("dev", 6).unwrap(), Taken::Yes);
        }
        assert!(matches!(a.take_call("dev", 6).unwrap(), Taken::No { .. }));
    }
}
