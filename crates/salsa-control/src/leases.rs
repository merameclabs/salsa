//! What one node does for the whole instance: every node of a cluster runs the
//! same code, and a few things must still happen once.
//!
//! - **A lease** ([`Store::lease_hold`]) is a duty one node holds while it works: the SIEM export.
//!   Its holder renews it before it runs out, and any other node takes it once it has run out, so
//!   a holder that dies is replaced within the lease's length. A clean stop gives it back
//!   ([`Store::lease_release`]).
//! - **A periodic duty** ([`Store::duty_due`]) is a job the instance does every so often (the
//!   jobs' purge, the login sweep): the first node to find it due takes it until it is due again,
//!   and the others find it taken.
//! - Both are one row of `leases`, written in an immediate transaction (the store's one writer
//!   lock), and timed by the store's clock against itself, never one machine's against another's:
//!   SQLite's is the one machine's, Postgres' the database server's.
//! - **The SIEM's cursor** ([`Store::siem_delivered`], [`Store::siem_deliver`]): the last audit
//!   entry sent to the SIEM at an address, so that whichever node exports carries on from it. Only
//!   the holder of the [`SIEM`] lease moves it.

use anyhow::{Result, bail};

use crate::db::{OptionalExtension, TransactionBehavior, params};
use crate::nodes::clock_ms;
use crate::store::Store;

/// The lease of the audit log's export to a SIEM.
pub const SIEM: &str = "siem";

/// A lease's holder, and until when (the store's clock, Unix milliseconds).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    pub node: String,
    pub until_ms: i64,
}

impl Store {
    fn lease_node(&self) -> Result<String> {
        match &self.node {
            Some(node) => Ok(node.clone()),
            None => bail!("only a node holds a lease"),
        }
    }

    /// The lease `name`'s holder, run out or not; `None` when no node took it.
    pub fn lease_holder(&self, name: &str) -> Result<Option<Holder>> {
        Ok(self
            .conn
            .query_row(
                "SELECT node, until_ms FROM leases WHERE name = ?1",
                params![name],
                |r| {
                    Ok(Holder {
                        node: r.get(0)?,
                        until_ms: r.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    /// Holds the lease `name` for `ttl_ms` from now, through this connection's node, when no node
    /// holds it, its holder's ran out, or it is this node's already: whether it is this node's now.
    pub fn lease_hold(&mut self, name: &str, ttl_ms: i64) -> Result<bool> {
        let me = self.lease_node()?;
        // A read first: a node that finds another's lease running takes no write lock.
        let now = clock_ms(&self.conn)?;
        if let Some(h) = self.lease_holder(name)?
            && h.node != me
            && h.until_ms > now
        {
            return Ok(false);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = clock_ms(&tx)?;
        let taken = tx.execute(
            "INSERT INTO leases (name, node, until_ms) VALUES (?1, ?2, ?3) \
             ON CONFLICT (name) DO UPDATE SET node = excluded.node, until_ms = excluded.until_ms \
             WHERE leases.node = excluded.node OR leases.until_ms <= ?4",
            params![name, me, now + ttl_ms, now],
        )? == 1;
        tx.commit()?;
        Ok(taken)
    }

    /// Gives the lease `name` back, if this connection's node holds it, so that another node takes
    /// it at once: whether it did.
    pub fn lease_release(&mut self, name: &str) -> Result<bool> {
        let me = self.lease_node()?;
        Ok(self.conn.execute(
            "DELETE FROM leases WHERE name = ?1 AND node = ?2",
            params![name, me],
        )? == 1)
    }

    /// Takes the periodic duty `name`, done every `every_ms`, through this connection's node, when
    /// no node took it in the last `every_ms`: whether this node is to do it now. Of the nodes
    /// that look at once, one takes it.
    pub fn duty_due(&mut self, name: &str, every_ms: i64) -> Result<bool> {
        let me = self.lease_node()?;
        let now = clock_ms(&self.conn)?;
        if self.lease_holder(name)?.is_some_and(|h| h.until_ms > now) {
            return Ok(false);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = clock_ms(&tx)?;
        let taken = tx.execute(
            "INSERT INTO leases (name, node, until_ms) VALUES (?1, ?2, ?3) \
             ON CONFLICT (name) DO UPDATE SET node = excluded.node, until_ms = excluded.until_ms \
             WHERE leases.until_ms <= ?4",
            params![name, me, now + every_ms, now],
        )? == 1;
        tx.commit()?;
        Ok(taken)
    }

    /// The last audit entry's `seq` sent to the SIEM at `address`; `None` when none was.
    pub fn siem_delivered(&self, address: &str) -> Result<Option<u64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT delivered FROM siem_cursor WHERE address = ?1",
                params![address],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .map(|d| d.max(0) as u64))
    }

    /// Sets the SIEM at `address`'s cursor to `delivered` and renews the [`SIEM`] lease for
    /// `ttl_ms`, if this connection's node holds it still: whether it did. Another address's
    /// cursor goes: a SIEM named again gets the whole log, as a new one does.
    pub fn siem_deliver(&mut self, address: &str, delivered: u64, ttl_ms: i64) -> Result<bool> {
        let me = self.lease_node()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = clock_ms(&tx)?;
        let held = tx.execute(
            "UPDATE leases SET until_ms = ?3 WHERE name = ?1 AND node = ?2",
            params![SIEM, me, now + ttl_ms],
        )? == 1;
        if !held {
            return Ok(false);
        }
        tx.execute(
            "DELETE FROM siem_cursor WHERE address <> ?1",
            params![address],
        )?;
        tx.execute(
            "INSERT INTO siem_cursor (address, delivered) VALUES (?1, ?2) \
             ON CONFLICT (address) DO UPDATE SET delivered = excluded.delivered",
            params![address, delivered as i64],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Sets the lease `name` to run out at `until_ms`: for tests that end a holder's lease.
    #[cfg(test)]
    pub(crate) fn set_lease_until_for_test(&mut self, name: &str, until_ms: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE leases SET until_ms = ?2 WHERE name = ?1",
            params![name, until_ms],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(dir: &std::path::Path, node: &str) -> Store {
        Store::open(dir).unwrap().on_node(node.to_owned())
    }

    /// One node holds a lease at a time; it renews its own, gives it back, and another takes it
    /// once it has run out. On both stores.
    #[test]
    fn a_lease_is_one_nodes_until_it_runs_out_or_is_given_back() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, mut b) = (on(dir.path(), "a"), on(dir.path(), "b"));
        assert!(
            Store::open(dir.path())
                .unwrap()
                .lease_hold(SIEM, 1000)
                .is_err()
        );
        assert!(a.lease_hold(SIEM, 60_000).unwrap());
        assert!(!b.lease_hold(SIEM, 60_000).unwrap());
        // Its holder renews it.
        let first = a.lease_holder(SIEM).unwrap().unwrap();
        assert_eq!(first.node, "a");
        assert!(a.lease_hold(SIEM, 120_000).unwrap());
        assert!(a.lease_holder(SIEM).unwrap().unwrap().until_ms > first.until_ms);
        // Run out: another takes it, and the first no longer holds it.
        a.set_lease_until_for_test(SIEM, 0).unwrap();
        assert!(b.lease_hold(SIEM, 60_000).unwrap());
        assert_eq!(b.lease_holder(SIEM).unwrap().unwrap().node, "b");
        assert!(!a.lease_hold(SIEM, 60_000).unwrap());
        // Given back: the other takes it at once.
        assert!(!a.lease_release(SIEM).unwrap());
        assert!(b.lease_release(SIEM).unwrap());
        assert!(a.lease_hold(SIEM, 60_000).unwrap());
    }

    /// A periodic duty is taken once in its period, whoever looks, and again once it is due.
    #[test]
    fn a_duty_is_taken_once_in_its_period() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, mut b) = (on(dir.path(), "a"), on(dir.path(), "b"));
        assert!(a.duty_due("jobs.purge", 3_600_000).unwrap());
        assert!(!b.duty_due("jobs.purge", 3_600_000).unwrap());
        assert!(!a.duty_due("jobs.purge", 3_600_000).unwrap());
        // Another duty is its own.
        assert!(b.duty_due("login.sweep", 60_000).unwrap());
        // Due again: the first to look takes it.
        a.set_lease_until_for_test("jobs.purge", 0).unwrap();
        assert!(b.duty_due("jobs.purge", 3_600_000).unwrap());
        assert!(!a.duty_due("jobs.purge", 3_600_000).unwrap());
    }

    /// Several nodes looking at once, as each node's loop does: of each period's looks, one takes
    /// the duty.
    #[test]
    fn nodes_looking_at_once_take_a_duty_once() {
        let dir = tempfile::tempdir().unwrap();
        Store::open(dir.path()).unwrap();
        let taken = std::sync::atomic::AtomicUsize::new(0);
        let start = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for n in 0..4 {
                let (taken, start, dir) = (&taken, &start, dir.path());
                scope.spawn(move || {
                    let mut store = on(dir, &format!("n{n}"));
                    start.wait();
                    for _ in 0..50 {
                        if store.duty_due("jobs.purge", 3_600_000).unwrap() {
                            taken.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        }
                    }
                });
            }
        });
        assert_eq!(taken.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// The SIEM's cursor moves only through the lease's holder, which it renews; a new address
    /// starts from none.
    #[test]
    fn the_siem_cursor_moves_only_through_the_leases_holder() {
        let dir = tempfile::tempdir().unwrap();
        let (mut a, mut b) = (on(dir.path(), "a"), on(dir.path(), "b"));
        assert_eq!(a.siem_delivered("siem:6514").unwrap(), None);
        assert!(!a.siem_deliver("siem:6514", 5, 10_000).unwrap());
        assert!(a.lease_hold(SIEM, 10_000).unwrap());
        assert!(a.siem_deliver("siem:6514", 5, 60_000).unwrap());
        assert!(!b.siem_deliver("siem:6514", 9, 60_000).unwrap());
        assert_eq!(b.siem_delivered("siem:6514").unwrap(), Some(5));
        assert!(
            a.lease_holder(SIEM).unwrap().unwrap().until_ms > clock_ms(&a.conn).unwrap() + 30_000
        );
        // Set back (a batch sent again), then another address: the first's cursor goes.
        assert!(a.siem_deliver("siem:6514", 3, 60_000).unwrap());
        assert_eq!(a.siem_delivered("siem:6514").unwrap(), Some(3));
        assert!(a.siem_deliver("other:6514", 1, 60_000).unwrap());
        assert_eq!(a.siem_delivered("siem:6514").unwrap(), None);
        assert_eq!(a.siem_delivered("other:6514").unwrap(), Some(1));
    }
}
