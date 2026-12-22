//! What one node begins and another finishes
//! (`docs/design/reliability-and-scale.md`, "Several nodes", point 3): behind a load balancer each
//! request of a sign-in may reach another node, so what a request leaves for the next is the
//! store's, never one node's memory.
//!
//! - **Signing keys** ([`Shared::publish_key`], `signing_keys`): each node signs tickets and
//!   access tokens with keys it makes and alone holds ([`crate::keyring`]), and publishes their
//!   public halves, with its edge id (the tokens' `aud`), until the last token they signed ends.
//!   Any node verifies a token by any published key ([`Shared::keys`]). No private key is in the
//!   store.
//! - **Used once** ([`Shared::first_use`], `spent_once`): a ticket's `jti`, a DPoP proof's, a
//!   client assertion's, by kind, kept until it would be refused by its own time check anyway.
//!   The first node to write one wins; every other use, on any node, is a replay.
//! - **Held** ([`Shared::hold`], `held`): what a sign-in or a launch keeps between its requests
//!   (a launch code, an OIDC flow, a passkey ceremony, an authorization request or code, an
//!   embed grant), by kind and the SHA-256 of its id, which the store never sees. It is taken out
//!   once ([`Shared::swap`] is a compare-and-swap: of two nodes that take it at once, one does).
//!
//! The edge's is the store ([`StoreShared`] here, the edge's pool there); [`Memory`] is a node's
//! memory alone, for the tests of the modules built on it. Every time is the caller's clock,
//! Unix seconds, so that a test's clock holds on both.

use std::collections::HashMap;
use std::sync::Mutex;

use anyhow::Result;

use crate::db::{OptionalExtension, TransactionBehavior, params};
use crate::store::Store;

/// What a cluster's nodes share of the sign-ins in progress. Every method is one store call.
pub trait Shared: Send + Sync {
    /// Publishes the public key `key` of `purpose`'s keys, made by `owner` (an edge id), which
    /// verifies until `ends_at`.
    fn publish_key(&self, purpose: &str, key: &[u8; 32], owner: &str, ends_at: i64) -> Result<()>;
    /// Every published key of `purpose` that verifies at `now`, with its owner.
    fn keys(&self, purpose: &str, now: i64) -> Result<Vec<([u8; 32], String)>>;
    /// Marks `id` of `kind` used, kept until `ends_at`: false when it already was.
    fn first_use(&self, kind: &str, id: &[u8], ends_at: i64) -> Result<bool>;
    /// How many uses of `kind` are kept.
    fn spent(&self, kind: &str) -> Result<usize>;
    /// Holds `body` as `id` of `kind` until `ends_at`, unless `max` of the kind are live at
    /// `now`: false then. An id held already is replaced.
    fn hold(
        &self,
        kind: &str,
        id: &[u8; 32],
        body: &[u8],
        now: i64,
        ends_at: i64,
        max: usize,
    ) -> Result<bool>;
    /// What `id` of `kind` holds, and when it ends, live or not.
    fn peek(&self, kind: &str, id: &[u8; 32]) -> Result<Option<(Vec<u8>, i64)>>;
    /// Replaces what `id` of `kind` holds with `new` (`None`: removes it), if it holds `old`:
    /// false when it doesn't (another node took or changed it first).
    fn swap(&self, kind: &str, id: &[u8; 32], old: &[u8], new: Option<&[u8]>) -> Result<bool>;
    /// Removes `id` of `kind`, if it is held.
    fn remove(&self, kind: &str, id: &[u8; 32]) -> Result<()>;
    /// How many of `kind` are live at `now`.
    fn count(&self, kind: &str, now: i64) -> Result<usize>;
    /// Forgets what ended before `now`: keys, uses and holds.
    fn tidy(&self, now: i64) -> Result<()>;
}

impl Store {
    /// [`Shared::publish_key`].
    pub fn signing_key_publish(
        &self,
        purpose: &str,
        key: &[u8; 32],
        owner: &str,
        ends_at: i64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO signing_keys (purpose, public_key, owner, ends_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (purpose, public_key) DO UPDATE SET owner = excluded.owner,
               ends_at = excluded.ends_at",
            params![purpose, &key[..], owner, ends_at],
        )?;
        Ok(())
    }

    /// [`Shared::keys`].
    pub fn signing_keys(&self, purpose: &str, now: i64) -> Result<Vec<([u8; 32], String)>> {
        let mut statement = self.conn.prepare(
            "SELECT public_key, owner FROM signing_keys WHERE purpose = ?1 AND ends_at > ?2
             ORDER BY ends_at DESC",
        )?;
        let rows = statement.query_map(params![purpose, now], |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut keys = Vec::new();
        for row in rows {
            let (key, owner) = row?;
            if let Ok(key) = <[u8; 32]>::try_from(key.as_slice()) {
                keys.push((key, owner));
            }
        }
        Ok(keys)
    }

    /// [`Shared::first_use`].
    pub fn spent_first_use(&self, kind: &str, id: &[u8], ends_at: i64) -> Result<bool> {
        let added = self.conn.execute(
            "INSERT OR IGNORE INTO spent_once (kind, id, ends_at) VALUES (?1, ?2, ?3)",
            params![kind, id, ends_at],
        )?;
        Ok(added == 1)
    }

    /// [`Shared::spent`].
    pub fn spent_count(&self, kind: &str) -> Result<usize> {
        let n: i64 = self.conn.query_row(
            "SELECT count(*) FROM spent_once WHERE kind = ?1",
            params![kind],
            |r| r.get(0),
        )?;
        Ok(usize::try_from(n).unwrap_or(0))
    }

    /// [`Shared::hold`].
    pub fn held_put(
        &mut self,
        kind: &str,
        id: &[u8; 32],
        body: &[u8],
        now: i64,
        ends_at: i64,
        max: usize,
    ) -> Result<bool> {
        if max == usize::MAX {
            self.conn.execute(
                "INSERT INTO held (kind, id, body, ends_at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (kind, id) DO UPDATE SET body = excluded.body,
                   ends_at = excluded.ends_at",
                params![kind, &id[..], body, ends_at],
            )?;
            return Ok(true);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let live: i64 = tx.query_row(
            "SELECT count(*) FROM held WHERE kind = ?1 AND ends_at > ?2",
            params![kind, now],
            |r| r.get(0),
        )?;
        if usize::try_from(live).unwrap_or(usize::MAX) >= max {
            tx.execute(
                "DELETE FROM held WHERE kind = ?1 AND ends_at <= ?2",
                params![kind, now],
            )?;
            tx.commit()?;
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO held (kind, id, body, ends_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (kind, id) DO UPDATE SET body = excluded.body, ends_at = excluded.ends_at",
            params![kind, &id[..], body, ends_at],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// [`Shared::peek`].
    pub fn held_get(&self, kind: &str, id: &[u8; 32]) -> Result<Option<(Vec<u8>, i64)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT body, ends_at FROM held WHERE kind = ?1 AND id = ?2",
                params![kind, &id[..]],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// [`Shared::swap`].
    pub fn held_swap(
        &self,
        kind: &str,
        id: &[u8; 32],
        old: &[u8],
        new: Option<&[u8]>,
    ) -> Result<bool> {
        let changed = match new {
            Some(new) => self.conn.execute(
                "UPDATE held SET body = ?4 WHERE kind = ?1 AND id = ?2 AND body = ?3",
                params![kind, &id[..], old, new],
            )?,
            None => self.conn.execute(
                "DELETE FROM held WHERE kind = ?1 AND id = ?2 AND body = ?3",
                params![kind, &id[..], old],
            )?,
        };
        Ok(changed == 1)
    }

    /// Replaces what `id` of `kind` holds while live at `now` (`None`: nothing, or ended) with
    /// what `f` makes of it, and when that ends (`None`: removes it), in one transaction that
    /// holds the writer lock: of two nodes' updates at once, the second is made of what the first
    /// left. What `f` returns besides.
    pub fn held_update<T>(
        &mut self,
        kind: &str,
        id: &[u8; 32],
        now: i64,
        f: impl FnOnce(Option<Vec<u8>>) -> (Option<(Vec<u8>, i64)>, T),
    ) -> Result<T> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let body: Option<Vec<u8>> = tx
            .query_row(
                "SELECT body FROM held WHERE kind = ?1 AND id = ?2 AND ends_at > ?3",
                params![kind, &id[..], now],
                |r| r.get(0),
            )
            .optional()?;
        let (new, out) = f(body);
        match new {
            Some((body, ends_at)) => tx.execute(
                "INSERT INTO held (kind, id, body, ends_at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (kind, id) DO UPDATE SET body = excluded.body,
                   ends_at = excluded.ends_at",
                params![kind, &id[..], body, ends_at],
            )?,
            None => tx.execute(
                "DELETE FROM held WHERE kind = ?1 AND id = ?2",
                params![kind, &id[..]],
            )?,
        };
        tx.commit()?;
        Ok(out)
    }

    /// [`Shared::remove`].
    pub fn held_remove(&self, kind: &str, id: &[u8; 32]) -> Result<()> {
        self.conn.execute(
            "DELETE FROM held WHERE kind = ?1 AND id = ?2",
            params![kind, &id[..]],
        )?;
        Ok(())
    }

    /// [`Shared::count`].
    pub fn held_count(&self, kind: &str, now: i64) -> Result<usize> {
        let n: i64 = self.conn.query_row(
            "SELECT count(*) FROM held WHERE kind = ?1 AND ends_at > ?2",
            params![kind, now],
            |r| r.get(0),
        )?;
        Ok(usize::try_from(n).unwrap_or(0))
    }

    /// [`Shared::tidy`].
    pub fn shared_tidy(&mut self, now: i64) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM signing_keys WHERE ends_at <= ?1", params![now])?;
        tx.execute("DELETE FROM spent_once WHERE ends_at <= ?1", params![now])?;
        tx.execute("DELETE FROM held WHERE ends_at <= ?1", params![now])?;
        tx.commit()?;
        Ok(())
    }
}

/// Every [`Shared`] call on one store connection: a CLI's, or a test's node.
pub struct StoreShared(Mutex<Store>);

impl StoreShared {
    pub fn new(store: Store) -> Self {
        Self(Mutex::new(store))
    }

    fn with<T>(&self, f: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
        f(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

impl Shared for StoreShared {
    fn publish_key(&self, purpose: &str, key: &[u8; 32], owner: &str, ends_at: i64) -> Result<()> {
        self.with(|s| s.signing_key_publish(purpose, key, owner, ends_at))
    }
    fn keys(&self, purpose: &str, now: i64) -> Result<Vec<([u8; 32], String)>> {
        self.with(|s| s.signing_keys(purpose, now))
    }
    fn first_use(&self, kind: &str, id: &[u8], ends_at: i64) -> Result<bool> {
        self.with(|s| s.spent_first_use(kind, id, ends_at))
    }
    fn spent(&self, kind: &str) -> Result<usize> {
        self.with(|s| s.spent_count(kind))
    }
    fn hold(
        &self,
        kind: &str,
        id: &[u8; 32],
        body: &[u8],
        now: i64,
        ends_at: i64,
        max: usize,
    ) -> Result<bool> {
        self.with(|s| s.held_put(kind, id, body, now, ends_at, max))
    }
    fn peek(&self, kind: &str, id: &[u8; 32]) -> Result<Option<(Vec<u8>, i64)>> {
        self.with(|s| s.held_get(kind, id))
    }
    fn swap(&self, kind: &str, id: &[u8; 32], old: &[u8], new: Option<&[u8]>) -> Result<bool> {
        self.with(|s| s.held_swap(kind, id, old, new))
    }
    fn remove(&self, kind: &str, id: &[u8; 32]) -> Result<()> {
        self.with(|s| s.held_remove(kind, id))
    }
    fn count(&self, kind: &str, now: i64) -> Result<usize> {
        self.with(|s| s.held_count(kind, now))
    }
    fn tidy(&self, now: i64) -> Result<()> {
        self.with(|s| s.shared_tidy(now))
    }
}

/// [`Shared`] in one process's memory: a node alone, for the tests of what is built on it.
#[derive(Default)]
pub struct Memory(Mutex<MemoryState>);

/// How a [`Faulty`] fails each call.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// As a store that is away does: its Postgres stopped ([`crate::store::is_away`]).
    Away,
    /// As a store does whose write lock another connection held past the busy timeout
    /// ([`crate::store::is_busy`]).
    Busy,
    /// As a store that failed otherwise does.
    Other,
}

/// [`Memory`] whose every call fails, while it is told to, as [`Fault`] says: for the tests of
/// what is built on a store that can't say.
#[cfg(any(test, feature = "test-support"))]
#[derive(Default)]
pub struct Faulty {
    memory: Memory,
    fault: Mutex<Option<Fault>>,
}

#[cfg(any(test, feature = "test-support"))]
impl Faulty {
    /// Fails each call from now as `fault` says, or none.
    pub fn fail(&self, fault: Option<Fault>) {
        *self.fault.lock().unwrap_or_else(|e| e.into_inner()) = fault;
    }

    fn call<T>(&self, f: impl FnOnce(&Memory) -> Result<T>) -> Result<T> {
        match *self.fault.lock().unwrap_or_else(|e| e.into_inner()) {
            Some(Fault::Away) => Err(crate::db::Error::Connection(
                "connecting to Postgres: Connection refused (os error 111)".into(),
            )
            .into()),
            Some(Fault::Busy) => Err(crate::db::Error::Database(
                crate::db::ErrorKind::Busy,
                "database is locked".into(),
            )
            .into()),
            Some(Fault::Other) => Err(anyhow::anyhow!("the disk is full")),
            None => f(&self.memory),
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Shared for Faulty {
    fn publish_key(&self, p: &str, k: &[u8; 32], o: &str, e: i64) -> Result<()> {
        self.call(|m| m.publish_key(p, k, o, e))
    }
    fn keys(&self, p: &str, n: i64) -> Result<Vec<([u8; 32], String)>> {
        self.call(|m| m.keys(p, n))
    }
    fn first_use(&self, k: &str, i: &[u8], e: i64) -> Result<bool> {
        self.call(|m| m.first_use(k, i, e))
    }
    fn spent(&self, k: &str) -> Result<usize> {
        self.call(|m| m.spent(k))
    }
    fn hold(&self, k: &str, i: &[u8; 32], b: &[u8], n: i64, e: i64, x: usize) -> Result<bool> {
        self.call(|m| m.hold(k, i, b, n, e, x))
    }
    fn peek(&self, k: &str, i: &[u8; 32]) -> Result<Option<(Vec<u8>, i64)>> {
        self.call(|m| m.peek(k, i))
    }
    fn swap(&self, k: &str, i: &[u8; 32], o: &[u8], n: Option<&[u8]>) -> Result<bool> {
        self.call(|m| m.swap(k, i, o, n))
    }
    fn remove(&self, k: &str, i: &[u8; 32]) -> Result<()> {
        self.call(|m| m.remove(k, i))
    }
    fn count(&self, k: &str, n: i64) -> Result<usize> {
        self.call(|m| m.count(k, n))
    }
    fn tidy(&self, n: i64) -> Result<()> {
        self.call(|m| m.tidy(n))
    }
}

#[derive(Default)]
struct MemoryState {
    keys: HashMap<(String, [u8; 32]), (String, i64)>,
    spent: HashMap<(String, Vec<u8>), i64>,
    held: HashMap<(String, [u8; 32]), (Vec<u8>, i64)>,
}

impl Memory {
    fn with<T>(&self, f: impl FnOnce(&mut MemoryState) -> T) -> Result<T> {
        Ok(f(&mut self.0.lock().unwrap_or_else(|e| e.into_inner())))
    }
}

impl Shared for Memory {
    fn publish_key(&self, purpose: &str, key: &[u8; 32], owner: &str, ends_at: i64) -> Result<()> {
        self.with(|m| {
            m.keys
                .insert((purpose.to_owned(), *key), (owner.to_owned(), ends_at));
        })
    }
    fn keys(&self, purpose: &str, now: i64) -> Result<Vec<([u8; 32], String)>> {
        self.with(|m| {
            m.keys
                .iter()
                .filter(|((p, _), (_, ends_at))| p == purpose && *ends_at > now)
                .map(|((_, key), (owner, _))| (*key, owner.clone()))
                .collect()
        })
    }
    fn first_use(&self, kind: &str, id: &[u8], ends_at: i64) -> Result<bool> {
        self.with(|m| {
            let key = (kind.to_owned(), id.to_vec());
            if m.spent.contains_key(&key) {
                return false;
            }
            m.spent.insert(key, ends_at);
            true
        })
    }
    fn spent(&self, kind: &str) -> Result<usize> {
        self.with(|m| m.spent.keys().filter(|(k, _)| k == kind).count())
    }
    fn hold(
        &self,
        kind: &str,
        id: &[u8; 32],
        body: &[u8],
        now: i64,
        ends_at: i64,
        max: usize,
    ) -> Result<bool> {
        self.with(|m| {
            let live = |m: &MemoryState| {
                m.held
                    .iter()
                    .filter(|((k, _), (_, e))| k == kind && *e > now)
                    .count()
            };
            if live(m) >= max {
                m.held.retain(|(k, _), (_, e)| k != kind || *e > now);
                return false;
            }
            m.held
                .insert((kind.to_owned(), *id), (body.to_vec(), ends_at));
            true
        })
    }
    fn peek(&self, kind: &str, id: &[u8; 32]) -> Result<Option<(Vec<u8>, i64)>> {
        self.with(|m| m.held.get(&(kind.to_owned(), *id)).cloned())
    }
    fn swap(&self, kind: &str, id: &[u8; 32], old: &[u8], new: Option<&[u8]>) -> Result<bool> {
        self.with(|m| {
            let key = (kind.to_owned(), *id);
            match m.held.get_mut(&key) {
                Some((body, _)) if body == old => {
                    match new {
                        Some(new) => *body = new.to_vec(),
                        None => {
                            m.held.remove(&key);
                        }
                    }
                    true
                }
                _ => false,
            }
        })
    }
    fn remove(&self, kind: &str, id: &[u8; 32]) -> Result<()> {
        self.with(|m| {
            m.held.remove(&(kind.to_owned(), *id));
        })
    }
    fn count(&self, kind: &str, now: i64) -> Result<usize> {
        self.with(|m| {
            m.held
                .iter()
                .filter(|((k, _), (_, e))| k == kind && *e > now)
                .count()
        })
    }
    fn tidy(&self, now: i64) -> Result<()> {
        self.with(|m| {
            m.keys.retain(|_, (_, e)| *e > now);
            m.spent.retain(|_, e| *e > now);
            m.held.retain(|_, (_, e)| *e > now);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two kinds of [`Shared`], each test run on both: memory, and two connections to one
    /// store (two nodes).
    fn both(dir: &std::path::Path) -> Vec<(Box<dyn Shared>, Box<dyn Shared>)> {
        let memory = std::sync::Arc::new(Memory::default());
        struct Same(std::sync::Arc<Memory>);
        impl Shared for Same {
            fn publish_key(&self, p: &str, k: &[u8; 32], o: &str, e: i64) -> Result<()> {
                self.0.publish_key(p, k, o, e)
            }
            fn keys(&self, p: &str, n: i64) -> Result<Vec<([u8; 32], String)>> {
                self.0.keys(p, n)
            }
            fn first_use(&self, k: &str, i: &[u8], e: i64) -> Result<bool> {
                self.0.first_use(k, i, e)
            }
            fn spent(&self, k: &str) -> Result<usize> {
                self.0.spent(k)
            }
            fn hold(
                &self,
                k: &str,
                i: &[u8; 32],
                b: &[u8],
                n: i64,
                e: i64,
                m: usize,
            ) -> Result<bool> {
                self.0.hold(k, i, b, n, e, m)
            }
            fn peek(&self, k: &str, i: &[u8; 32]) -> Result<Option<(Vec<u8>, i64)>> {
                self.0.peek(k, i)
            }
            fn swap(&self, k: &str, i: &[u8; 32], o: &[u8], n: Option<&[u8]>) -> Result<bool> {
                self.0.swap(k, i, o, n)
            }
            fn remove(&self, k: &str, i: &[u8; 32]) -> Result<()> {
                self.0.remove(k, i)
            }
            fn count(&self, k: &str, n: i64) -> Result<usize> {
                self.0.count(k, n)
            }
            fn tidy(&self, n: i64) -> Result<()> {
                self.0.tidy(n)
            }
        }
        vec![
            (
                Box::new(Same(memory.clone())) as Box<dyn Shared>,
                Box::new(Same(memory)) as Box<dyn Shared>,
            ),
            (
                Box::new(StoreShared::new(Store::open(dir).unwrap())),
                Box::new(StoreShared::new(Store::open(dir).unwrap())),
            ),
        ]
    }

    #[test]
    fn what_one_node_writes_the_other_reads() {
        let dir = tempfile::tempdir().unwrap();
        for (one, two) in both(dir.path()) {
            // Keys: published by one, read by the other until they end.
            one.publish_key("ticket", &[1; 32], "e-one", 100).unwrap();
            two.publish_key("ticket", &[2; 32], "e-two", 200).unwrap();
            two.publish_key("access", &[3; 32], "e-two", 200).unwrap();
            let mut keys = two.keys("ticket", 50).unwrap();
            keys.sort();
            assert_eq!(
                keys,
                vec![([1; 32], "e-one".into()), ([2; 32], "e-two".into())]
            );
            assert_eq!(
                one.keys("ticket", 100).unwrap(),
                vec![([2; 32], "e-two".into())]
            );

            // Used once: the first use wins, on either.
            assert!(one.first_use("jti", b"a", 100).unwrap());
            assert!(!two.first_use("jti", b"a", 100).unwrap());
            assert!(two.first_use("dpop", b"a", 100).unwrap());

            // Held: put by one, peeked and taken by the other once.
            let id = [7; 32];
            assert!(one.hold("launch", &id, b"x", 10, 40, 2).unwrap());
            assert_eq!(two.peek("launch", &id).unwrap(), Some((b"x".to_vec(), 40)));
            assert!(!two.swap("launch", &id, b"y", None).unwrap());
            assert!(two.swap("launch", &id, b"x", Some(b"z")).unwrap());
            assert!(!one.swap("launch", &id, b"x", None).unwrap());
            assert!(one.swap("launch", &id, b"z", None).unwrap());
            assert_eq!(two.peek("launch", &id).unwrap(), None);

            // The cap counts the live ones of the kind alone; a full one sweeps the ended.
            assert!(one.hold("code", &[1; 32], b"1", 10, 20, 2).unwrap());
            assert!(two.hold("code", &[2; 32], b"2", 10, 40, 2).unwrap());
            assert!(one.hold("other", &[3; 32], b"3", 10, 40, 2).unwrap());
            assert!(!two.hold("code", &[3; 32], b"3", 10, 40, 2).unwrap());
            assert_eq!(one.count("code", 10).unwrap(), 2);
            // At 20 the first has ended: room for one.
            assert!(two.hold("code", &[3; 32], b"3", 20, 40, 2).unwrap());
            assert_eq!(one.count("code", 20).unwrap(), 2);
            two.remove("code", &[3; 32]).unwrap();
            assert_eq!(one.count("code", 20).unwrap(), 1);

            // Tidy forgets what ended.
            one.tidy(150).unwrap();
            assert_eq!(
                two.keys("ticket", 0).unwrap(),
                vec![([2; 32], "e-two".into())]
            );
            assert!(two.first_use("jti", b"a", 300).unwrap());
            assert_eq!(two.count("code", 0).unwrap(), 0);
        }
    }

    /// [`Store::held_update`]: two nodes updating one held row at once each update what the
    /// other left, so that neither's is lost; one that ended is updated from nothing.
    #[test]
    fn updates_at_once_lose_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let id = [9; 32];
        let nodes: Vec<_> = (0..2u8)
            .map(|n| {
                let dir = dir.path().to_owned();
                std::thread::spawn(move || {
                    let mut store = Store::open(&dir).unwrap();
                    for i in 0..20u8 {
                        store
                            .held_update("list", &id, 10, |body| {
                                let mut list = body.unwrap_or_default();
                                list.push(n * 100 + i);
                                (Some((list, 40)), ())
                            })
                            .unwrap();
                    }
                })
            })
            .collect();
        for node in nodes {
            node.join().unwrap();
        }
        let mut store = Store::open(dir.path()).unwrap();
        let (mut list, _) = store.held_get("list", &id).unwrap().unwrap();
        list.sort_unstable();
        let all: Vec<u8> = (0..20).chain(100..120).collect();
        assert_eq!(list, all);
        // At 40 it has ended: the update gets nothing, and removes it.
        let had = store
            .held_update("list", &id, 40, |body| (None, body))
            .unwrap();
        assert_eq!(had, None);
        assert_eq!(store.held_get("list", &id).unwrap(), None);
    }
}
