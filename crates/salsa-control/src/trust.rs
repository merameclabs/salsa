//! How the nodes of an instance know each other
//! (`docs/design/reliability-and-scale.md`, "Several nodes", points 4 and 8).
//!
//! - **Each node's key:** its keys process holds an Ed25519 key of its own (`keys/node.key`), and
//!   its start writes the public key in `node_keys` ([`Store::node_start`]).
//! - **A hello** ([`NodeHello`]): a node says who it is (`from`), to which node (`to`), when (its
//!   clock) and once (a nonce), signed with its key. The node it is for checks it ([`check_hello`]):
//!   for it, from a node whose key the store has, signed by that key, within [`HELLO_WINDOW`] of
//!   its own clock, and a nonce not seen within that window ([`Nonces`]). Each refusal says why.
//! - **Removing a node** ([`Store::node_remove`]): its row and its key go, and its state
//!   directory's id and its key's id go in `removed_nodes`. A node that runs on finds its row gone
//!   at its next beat, and this says why ([`Store::node_removed`]); its state directory's next
//!   start is refused, naming `--join`; its hellos are refused. A new state directory joined with
//!   a new token may take its name again.
//!
//! What it doesn't do: a removed node's machine still has the instance key and the store's
//! credentials it was given. A machine that may be in another's hands is also taken off the
//! store (its Postgres role, or the SQLite file's machine) and the instance's secrets changed.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::Result;
use ring::signature::{ED25519, UnparsedPublicKey};
use salsa_ipc::keys::NodeHello;

use crate::db::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use crate::nodes::{GONE_AFTER, PublicKey};
use crate::store::Store;

/// How far a hello's time may be from the clock of the node it is for, either way.
pub const HELLO_WINDOW: Duration = Duration::from_secs(60);

/// A node an admin removed: its name, and when (Unix milliseconds, the store's clock).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    pub name: String,
    pub removed_at_ms: i64,
}

impl Removed {
    /// What a removed node's start says.
    pub fn refusal(&self) -> String {
        self.said("its state directory never starts again")
    }

    /// What a running node says as it finds, at its beat, that it was removed.
    pub fn stopping(&self) -> String {
        self.said("it stops now, and its sessions end. Its state directory never starts again")
    }

    fn said(&self, what: &str) -> String {
        format!(
            "this node, {name}, was removed from the instance at {at} (salsa node remove {name}): \
             {what}. To add this machine again, make a join token on a node of the instance \
             (salsa node token) and start a new state directory with it: salsa serve --join TOKEN \
             --config FILE --state-dir NEW_DIR; or start a new state directory from the \
             instance's file: salsa serve --instance-file FILE",
            name = self.name,
            at = salsa_ipc::time::rfc3339(self.removed_at_ms / 1000),
        )
    }
}

/// A removal, as `salsa node remove` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    pub name: String,
    /// It was up: it stops at its next beat.
    pub was_up: bool,
    /// The sessions it held, by its last beat.
    pub sessions: u32,
}

/// Why `salsa node remove` removed nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoveRefused {
    /// No node of that name.
    NoSuchNode,
    /// It is up, and the removal wasn't forced: what it holds.
    Up { sessions: u32, address: String },
}

/// The removal of the node whose state directory is `id` or whose key is `kid`, if an admin
/// removed it: read by a start inside its transaction.
pub(crate) fn removed_in(conn: &Connection, id: &str, kid: &str) -> Result<Option<Removed>> {
    Ok(conn
        .query_row(
            "SELECT name, removed_at FROM removed_nodes WHERE id = ?1 OR kid = ?2 \
             ORDER BY removed_at DESC LIMIT 1",
            params![id, kid],
            removal,
        )
        .optional()?)
}

/// A row of `removed_nodes`: its name and `removed_at`.
fn removal(r: &Row<'_>) -> crate::db::Result<Removed> {
    Ok(Removed {
        name: r.get(0)?,
        removed_at_ms: r.get(1)?,
    })
}

impl Store {
    /// The removal of the node whose state directory is `id` or whose key is `kid`, if an admin
    /// removed it.
    pub fn node_removed(&self, id: &str, kid: &str) -> Result<Option<Removed>> {
        removed_in(&self.conn, id, kid)
    }

    /// The latest removal of a node named `name`, if any.
    pub fn node_removed_named(&self, name: &str) -> Result<Option<Removed>> {
        Ok(self
            .conn
            .query_row(
                "SELECT name, removed_at FROM removed_nodes WHERE name = ?1 \
                 ORDER BY removed_at DESC LIMIT 1",
                params![name],
                removal,
            )
            .optional()?)
    }

    /// Every node's public key, by name.
    pub fn node_keys(&self) -> Result<Vec<(String, PublicKey)>> {
        Ok(self
            .conn
            .prepare("SELECT name, kid, public_key FROM node_keys ORDER BY name")?
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    PublicKey {
                        kid: r.get(1)?,
                        public_key: r.get(2)?,
                    },
                ))
            })?
            .collect::<crate::db::Result<_>>()?)
    }

    /// Removes the node `name` (`salsa node remove`): its row and its key go, and its state
    /// directory and key are kept in `removed_nodes`, so that neither starts again. A node that is
    /// up is removed only when `force`: it stops at its next beat, and its sessions end.
    pub fn node_remove(
        &mut self,
        name: &str,
        force: bool,
    ) -> Result<std::result::Result<Removal, RemoveRefused>> {
        let now = self.store_clock_ms()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        type Row = (String, String, i64, i64, i64);
        let row: Option<Row> = tx
            .query_row(
                "SELECT id, address, seen_at, stopped_at, sessions FROM nodes WHERE name = ?1",
                params![name],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let key: Option<(String, String)> = tx
            .query_row(
                "SELECT id, kid FROM node_keys WHERE name = ?1",
                params![name],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (id, was_up, sessions, address) = match (&row, &key) {
            (None, None) => return Ok(Err(RemoveRefused::NoSuchNode)),
            (Some((id, address, seen_at, stopped_at, sessions)), _) => (
                id.clone(),
                *stopped_at == 0 && now - seen_at <= GONE_AFTER.as_millis() as i64,
                (*sessions).clamp(0, u32::MAX as i64) as u32,
                address.clone(),
            ),
            (None, Some((id, _))) => (id.clone(), false, 0, String::new()),
        };
        if was_up && !force {
            return Ok(Err(RemoveRefused::Up { sessions, address }));
        }
        let kid = key.map(|(_, kid)| kid).unwrap_or_default();
        tx.execute("DELETE FROM nodes WHERE name = ?1", params![name])?;
        tx.execute("DELETE FROM node_keys WHERE name = ?1", params![name])?;
        tx.execute("DELETE FROM node_drains WHERE name = ?1", params![name])?;
        tx.execute("DELETE FROM node_urls WHERE name = ?1", params![name])?;
        tx.execute(
            "INSERT INTO removed_nodes (id, name, kid, removed_at) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (id) DO UPDATE SET name = excluded.name, kid = excluded.kid, \
               removed_at = excluded.removed_at",
            params![id, name, kid, now],
        )?;
        tx.commit()?;
        Ok(Ok(Removal {
            name: name.to_owned(),
            was_up,
            sessions,
        }))
    }

    /// Checks `hello`, signed `signature`, for the node `me` whose clock reads `now_ms`, against
    /// the store's keys ([`check_hello`]).
    pub fn check_hello(
        &self,
        hello: &NodeHello,
        signature: &[u8],
        me: &str,
        now_ms: i64,
    ) -> Result<std::result::Result<(), HelloRefused>> {
        let keys = self.node_keys()?;
        let removed = if keys.iter().any(|(name, _)| *name == hello.from) {
            None
        } else {
            self.node_removed_named(&hello.from)?
        };
        Ok(check_hello(hello, signature, me, now_ms, &keys, removed))
    }
}

/// Why a hello is refused: a code, and the reason for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelloRefused {
    /// `malformed`, `not_for_me`, `unknown_node`, `removed`, `another_node`, `bad_signature`,
    /// `stale` or `replayed`.
    pub code: &'static str,
    pub reason: String,
}

fn refused(code: &'static str, reason: String) -> std::result::Result<(), HelloRefused> {
    Err(HelloRefused { code, reason })
}

/// Checks `hello`, signed `signature`, for the node `me` whose clock reads `now_ms`, given every
/// node's key (`keys`) and, when `from` has none, its removal: for `me`, from a node whose key
/// is there, signed by that key, and made within [`HELLO_WINDOW`]. Its nonce is the caller's
/// ([`Nonces`]).
pub fn check_hello(
    hello: &NodeHello,
    signature: &[u8],
    me: &str,
    now_ms: i64,
    keys: &[(String, PublicKey)],
    removed: Option<Removed>,
) -> std::result::Result<(), HelloRefused> {
    if !hello.well_formed() {
        return refused(
            "malformed",
            "not a hello: two node names, a time and a 32-digit hex nonce".into(),
        );
    }
    if hello.to != me {
        return refused(
            "not_for_me",
            format!("the hello is for {}, and this node is {me}", hello.to),
        );
    }
    let message = hello.message();
    let signed_by = |key: &PublicKey| {
        UnparsedPublicKey::new(&ED25519, &key.public_key)
            .verify(&message, signature)
            .is_ok()
    };
    let Some((_, key)) = keys.iter().find(|(name, _)| *name == hello.from) else {
        return match removed {
            Some(removed) => refused(
                "removed",
                format!(
                    "{} was removed from the instance at {} (salsa node remove): a removed node \
                     is trusted no more",
                    hello.from,
                    salsa_ipc::time::rfc3339(removed.removed_at_ms / 1000)
                ),
            ),
            None => refused(
                "unknown_node",
                format!(
                    "no node named {} has a key in the store: a node's start writes its key there",
                    hello.from
                ),
            ),
        };
    };
    if !signed_by(key) {
        return match keys.iter().find(|(_, other)| signed_by(other)) {
            Some((other, _)) => refused(
                "another_node",
                format!(
                    "the hello says it is from {}, and {other}'s key signed it: a node speaks for \
                     itself alone",
                    hello.from
                ),
            ),
            None => refused(
                "bad_signature",
                format!(
                    "the hello isn't signed by {}'s key ({}), nor by any node's",
                    hello.from, key.kid
                ),
            ),
        };
    }
    let off = now_ms - hello.at_ms;
    if off.unsigned_abs() > HELLO_WINDOW.as_millis() as u64 {
        let (how, when) = if off > 0 {
            ("made", "ago")
        } else {
            ("dated", "ahead")
        };
        return refused(
            "stale",
            format!(
                "the hello was {how} {:.1} s {when} by this node's clock: a hello is good for {} s \
                 (is a clock off? salsa node list shows each node's)",
                off.unsigned_abs() as f64 / 1000.0,
                HELLO_WINDOW.as_secs()
            ),
        );
    }
    Ok(())
}

/// The nonces of the hellos taken within the last [`HELLO_WINDOW`] and a little: a hello is
/// taken once.
#[derive(Debug, Default)]
pub struct Nonces {
    /// Nonce → when it was taken, Unix milliseconds.
    seen: HashMap<String, i64>,
}

impl Nonces {
    /// Takes `nonce` at `now_ms`: refused when it was taken before. Forgets those older than
    /// twice the window, which no hello can carry again.
    pub fn take(&mut self, nonce: &str, now_ms: i64) -> std::result::Result<(), HelloRefused> {
        let keep = 2 * HELLO_WINDOW.as_millis() as i64;
        self.seen.retain(|_, at| now_ms - *at <= keep);
        if self.seen.contains_key(nonce) {
            return refused(
                "replayed",
                "this hello was taken already: each hello is used once".into(),
            );
        }
        self.seen.insert(nonce.to_owned(), now_ms);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use ring::signature::{Ed25519KeyPair, KeyPair};

    use super::*;
    use crate::nodes::Starting;

    struct Key(Ed25519KeyPair);

    impl Key {
        fn new(seed: u8) -> Self {
            Self(Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap())
        }
        fn public(&self) -> PublicKey {
            PublicKey {
                kid: format!("nk-{}", self.0.public_key().as_ref()[0]),
                public_key: self.0.public_key().as_ref().to_vec(),
            }
        }
        fn sign(&self, hello: &NodeHello) -> Vec<u8> {
            self.0.sign(&hello.message()).as_ref().to_vec()
        }
    }

    const NOW: i64 = 1_765_000_000_000;

    fn hello(from: &str, to: &str, at_ms: i64) -> NodeHello {
        NodeHello {
            from: from.into(),
            to: to.into(),
            at_ms,
            nonce: "0123456789abcdef0123456789abcdef".into(),
            binding: None,
        }
    }

    #[test]
    fn a_hello_is_taken_from_its_node_s_key_alone_within_a_minute_and_each_refusal_says_why() {
        let (n2, n3, stranger) = (Key::new(2), Key::new(3), Key::new(9));
        let keys = [
            ("n2".to_owned(), n2.public()),
            ("n3".to_owned(), n3.public()),
        ];
        let check = |h: &NodeHello, sig: &[u8]| check_hello(h, sig, "n1", NOW, &keys, None);
        let good = hello("n2", "n1", NOW - 2_000);
        check(&good, &n2.sign(&good)).unwrap();
        // A minute either way is good; past it, too old (or ahead).
        let edge = hello("n2", "n1", NOW - 60_000);
        check(&edge, &n2.sign(&edge)).unwrap();
        let old = hello("n2", "n1", NOW - 61_500);
        let e = check(&old, &n2.sign(&old)).unwrap_err();
        assert_eq!(e.code, "stale");
        assert!(e.reason.contains("made 61.5 s ago"), "{}", e.reason);
        let ahead = hello("n2", "n1", NOW + 90_000);
        let e = check(&ahead, &n2.sign(&ahead)).unwrap_err();
        assert_eq!(e.code, "stale");
        assert!(e.reason.contains("90.0 s ahead"), "{}", e.reason);
        // Signed by no node's key.
        let e = check(&good, &stranger.sign(&good)).unwrap_err();
        assert_eq!(e.code, "bad_signature");
        assert!(
            e.reason.contains("isn't signed by n2's key"),
            "{}",
            e.reason
        );
        let e = check(&good, &[0u8; 3]).unwrap_err();
        assert_eq!(e.code, "bad_signature");
        // By another node's key: n3 speaking as n2.
        let e = check(&good, &n3.sign(&good)).unwrap_err();
        assert_eq!(e.code, "another_node");
        assert!(e.reason.contains("n3's key signed it"), "{}", e.reason);
        // A signature over another hello: the time changed after it was signed.
        let mut moved = good.clone();
        moved.at_ms += 1;
        assert_eq!(
            check(&moved, &n2.sign(&good)).unwrap_err().code,
            "bad_signature"
        );
        // For another node.
        let e = check(&hello("n2", "n3", NOW), &n2.sign(&hello("n2", "n3", NOW))).unwrap_err();
        assert_eq!(e.code, "not_for_me");
        assert!(
            e.reason.contains("for n3, and this node is n1"),
            "{}",
            e.reason
        );
        // From a name with no key, removed or never known.
        let unknown = hello("n4", "n1", NOW);
        let e = check(&unknown, &stranger.sign(&unknown)).unwrap_err();
        assert_eq!(e.code, "unknown_node");
        let removed = Removed {
            name: "n4".into(),
            removed_at_ms: NOW - 5_000,
        };
        let e = check_hello(&unknown, &[], "n1", NOW, &keys, Some(removed)).unwrap_err();
        assert_eq!(e.code, "removed");
        assert!(e.reason.contains("n4 was removed"), "{}", e.reason);
        let mut bad = good.clone();
        bad.nonce = "xyz".into();
        assert_eq!(check(&bad, &n2.sign(&bad)).unwrap_err().code, "malformed");
    }

    #[test]
    fn a_nonce_is_taken_once_and_forgotten_after_two_windows() {
        let mut nonces = Nonces::default();
        nonces.take("a", NOW).unwrap();
        assert_eq!(nonces.take("a", NOW + 1).unwrap_err().code, "replayed");
        nonces.take("b", NOW + 1).unwrap();
        nonces.take("a", NOW + 120_002).unwrap();
        assert_eq!(nonces.seen.len(), 1);
    }

    fn starting(name: &str, id: &str, key: &Key) -> Starting {
        Starting {
            name: name.into(),
            id: id.into(),
            machine: "m".into(),
            address: format!("127.0.0.1:{}", 9000 + name.len()),
            version: "0.1.0".into(),
            key: key.public(),
        }
    }

    fn now() -> i64 {
        crate::store::now_ms() as i64
    }

    #[test]
    fn a_node_s_key_is_in_the_store_from_its_start_and_a_removed_node_is_trusted_no_more() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let (k1, k2, k2b) = (Key::new(1), Key::new(2), Key::new(22));
        store
            .node_start(&starting("n1", "id-1", &k1), now())
            .unwrap();
        store
            .node_start(&starting("n2", "id-2", &k2), now())
            .unwrap();
        let listed = store.node("n2").unwrap().unwrap();
        assert_eq!(listed.key, Some(k2.public()));
        let hi = hello("n2", "n1", now());
        store
            .check_hello(&hi, &k2.sign(&hi), "n1", now())
            .unwrap()
            .unwrap();

        // Up: refused without force, saying what it holds.
        assert!(
            store
                .node_beat(
                    "n2",
                    "id-2",
                    now(),
                    crate::nodes::Room {
                        sessions: 3,
                        ..Default::default()
                    },
                )
                .unwrap()
                .written()
        );
        assert_eq!(
            store.node_remove("n2", false).unwrap(),
            Err(RemoveRefused::Up {
                sessions: 3,
                address: "127.0.0.1:9002".into()
            })
        );
        assert_eq!(
            store.node_remove("n9", true).unwrap(),
            Err(RemoveRefused::NoSuchNode)
        );
        let removal = store.node_remove("n2", true).unwrap().unwrap();
        assert!(removal.was_up && removal.sessions == 3, "{removal:?}");
        assert!(store.node("n2").unwrap().is_none());
        assert_eq!(store.node_keys().unwrap().len(), 1);
        // Its beat finds its row gone, and why.
        assert!(
            !store
                .node_beat("n2", "id-2", now(), Default::default())
                .unwrap()
                .written()
        );
        let removed = store.node_removed("id-2", "").unwrap().unwrap();
        assert_eq!(removed.name, "n2");
        // Its hello is refused, its state directory's start too, naming --join; so is its key on
        // another state directory.
        let e = store
            .check_hello(&hi, &k2.sign(&hi), "n1", now())
            .unwrap()
            .unwrap_err();
        assert_eq!(e.code, "removed");
        let e = store
            .node_start(&starting("n2", "id-2", &k2), now())
            .unwrap_err()
            .to_string();
        assert!(e.contains("was removed") && e.contains("--join"), "{e}");
        let e = store
            .node_start(&starting("n5", "id-5", &k2), now())
            .unwrap_err()
            .to_string();
        assert!(e.contains("was removed"), "{e}");
        assert!(store.node("n5").unwrap().is_none());
        // A new state directory with a new key takes the name again.
        store
            .node_start(&starting("n2", "id-2b", &k2b), now())
            .unwrap();
        assert_eq!(store.node("n2").unwrap().unwrap().key, Some(k2b.public()));
        let e = store
            .check_hello(&hi, &k2.sign(&hi), "n1", now())
            .unwrap()
            .unwrap_err();
        assert_eq!(e.code, "bad_signature");
        // A gone node is removed with no force.
        store.node_stopped("n2", "id-2b").unwrap();
        let removal = store.node_remove("n2", false).unwrap().unwrap();
        assert!(!removal.was_up);
    }
}
