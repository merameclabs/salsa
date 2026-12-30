//! What keeps the instance's keys the same on every node
//! (`docs/design/reliability-and-scale.md`, "Several nodes", point 8). The store holds no key and
//! no secret's value in the clear: what it carries, the keys processes sealed.
//!
//! - **The instance key's id** (`instance`, one row): the first node to start writes its own
//!   ([`Store::instance_key`]), and a node whose instance key has another id isn't this
//!   instance's: it refuses to start.
//! - **The vault's files** (`vault_entries`): each node's keys process seals a file it wrote, and
//!   its edge puts it here with the next `seq` ([`Store::vault_entry_put`]); every node takes the
//!   entries after the last `seq` it took ([`Store::vault_entries_since`]), about each second, and
//!   its keys process opens them and writes the files. An entry with nothing sealed is a removal.
//!   A CLI that writes a node's vault files (`salsa secret set`) and that node's sync each hold
//!   the state directory's [`VaultLock`] while they do, so that the sync never takes an older
//!   entry of a name over a file the CLI wrote and hasn't put here yet.
//! - **Join tokens** (`join_tokens`): `salsa node token` keeps a token's id, when it ends
//!   ([`JOIN_TOKEN_TTL_S`]) and its bundle sealed under the token's secret, which the store never
//!   sees ([`Store::join_token_add`]). `salsa serve --join` uses it once
//!   ([`Store::join_token_claim`]): the bundle goes, and the row says when and by whom, so that a
//!   second use is refused with that reason.
//! - **Instance files** (`instance_files`): the instance's keys sealed under an
//!   instance file's secret, which the store never sees. The first node started from a file on an
//!   empty store writes the `instance` row and the file's in one transaction
//!   ([`Store::instance_file_first`]): of several started at once, one makes the instance's keys,
//!   and the others open its bundle ([`Store::instance_file`]). `salsa node file` on a node
//!   replaces every other file's row with its own ([`Store::instance_file_replace`]).

use std::path::Path;
use std::sync::Arc;

use anyhow::Result;

use crate::db::{OptionalExtension, TransactionBehavior, params};
use crate::store::Store;

/// How long a join token is good for, in seconds: an hour, as a client's enrolment code.
pub const JOIN_TOKEN_TTL_S: i64 = 3600;
/// How long a used or ended token's row stays, to say why it is refused: a day.
const JOIN_TOKEN_KEPT_S: i64 = 86_400;

/// The file in a node's state directory whose lock a CLI's vault write and the node's vault sync
/// hold ([`VaultLock`]).
pub const VAULT_LOCK_FILE: &str = "vault.lock";

/// The lock that keeps a node's vault files and what the store has of them in step: a CLI holds
/// it from its write of a vault file until the store has the entry, and the node's sync while it
/// puts its own changes in the store, reads the entries put since it last did, and writes them
/// into its files. Without it a sync that read a name's older entry before the CLI put the new
/// one wrote the older value over the CLI's file, and the CLI
/// then put that older value in the store. An exclusive `flock` on [`VAULT_LOCK_FILE`]: each
/// open of the file is a holder of its own, and the lock ends when [`VaultLock::release`] is
/// called or the holder's file is closed.
#[derive(Debug, Clone)]
pub struct VaultLock(Arc<std::fs::File>);

impl VaultLock {
    /// Opens (or makes, 0600) `state_dir`'s lock file, without taking the lock: the edge opens it
    /// before its sandbox, which then refuses the state directory's other files.
    pub fn open(state_dir: &Path) -> Result<Self> {
        use anyhow::Context;
        use std::os::unix::fs::OpenOptionsExt;
        let path = state_dir.join(VAULT_LOCK_FILE);
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        Ok(Self(Arc::new(file)))
    }

    /// Waits for the lock, and takes it: held until [`VaultLock::release`], or until every clone
    /// of this holder is dropped.
    pub fn acquire(&self) -> Result<()> {
        self.0
            .lock()
            .map_err(|e| anyhow::anyhow!("locking {VAULT_LOCK_FILE}: {e}"))
    }

    /// Opens `state_dir`'s lock file and waits for the lock: a CLI's, held until the value is
    /// dropped.
    pub fn hold(state_dir: &Path) -> Result<Self> {
        let lock = Self::open(state_dir)?;
        lock.acquire()?;
        Ok(lock)
    }

    /// Gives the lock up.
    pub fn release(&self) {
        let _ = self.0.unlock();
    }
}

/// The file in a node's state directory that its server holds locked ([`ServeLock`]). Its name
/// starts with `.`, as what a backup leaves out does.
pub const SERVE_LOCK_FILE: &str = ".serve.lock";

/// One `salsa serve` at a time on a state directory: what a server appends to there (the anchor
/// log, a witness's cursor) it has read once, at its start, so two would each write what follows
/// it. An exclusive `flock` on [`SERVE_LOCK_FILE`] that `salsa serve` itself holds for as long as
/// it runs: the edges it starts one after another don't take it, nor does a command run beside
/// the server, and it ends with the process, however that ends. The file stays, and says nothing
/// by being there.
#[derive(Debug)]
pub struct ServeLock(#[expect(dead_code, reason = "held for its lock")] std::fs::File);

impl ServeLock {
    /// Takes `state_dir`'s lock: `None` when another server holds it.
    pub fn take(state_dir: &Path) -> Result<Option<Self>> {
        use anyhow::Context;
        use std::os::unix::fs::OpenOptionsExt;
        let path = state_dir.join(SERVE_LOCK_FILE);
        // No link is followed: the directory may be another user's than a root salsa serve's. And
        // every user may read the file, which is all a lock needs, so that one a server run as
        // root made is still the lock of one run as the directory's owner.
        let mut options = std::fs::OpenOptions::new();
        options.read(true).custom_flags(nix::libc::O_NOFOLLOW);
        let file = match options.open(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => options
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o644)
                .open(&path),
            opened => opened,
        }
        .with_context(|| format!("opening {}", path.display()))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self(file))),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(e)) => {
                Err(e).with_context(|| format!("locking {}", path.display()))
            }
        }
    }
}

/// A vault entry as the store has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultRow {
    pub name: String,
    /// `None`: removed.
    pub sealed: Option<Vec<u8>>,
    pub seq: i64,
}

/// A join token's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinToken {
    pub expires_at: i64,
    /// When it was used, and by what (the joining state directory's host and path).
    pub used: Option<(i64, String)>,
    /// Its sealed bundle: `None` once it is used.
    pub bundle: Option<Vec<u8>>,
}

impl JoinToken {
    /// Why it can't be used at `now`, if it can't.
    pub fn refusal(&self, now: i64) -> Option<String> {
        use crate::store::rfc3339;
        if let Some((at, by)) = &self.used {
            return Some(format!(
                "this join token was used at {} (by {by}), and a token joins one node: make \
                 another with salsa node token",
                rfc3339(*at)
            ));
        }
        if self.expires_at <= now || self.bundle.is_none() {
            return Some(format!(
                "this join token ended at {}: a token is good for an hour; make another with \
                 salsa node token",
                rfc3339(self.expires_at)
            ));
        }
        None
    }
}

/// An instance file's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceFileRow {
    /// The instance's: its instance key's id.
    pub instance_key_id: String,
    pub created_at: i64,
    /// Its sealed bundle: `None` once it is replaced.
    pub bundle: Option<Vec<u8>>,
    /// When another file replaced it.
    pub replaced_at: Option<i64>,
}

impl Store {
    /// The instance file `id`'s row, if there is one.
    pub fn instance_file(&self, id: &str) -> Result<Option<InstanceFileRow>> {
        Ok(self
            .conn
            .query_row(
                "SELECT instance_key_id, created_at, bundle, replaced_at FROM instance_files \
                 WHERE id = ?1",
                params![id],
                |r| {
                    Ok(InstanceFileRow {
                        instance_key_id: r.get(0)?,
                        created_at: r.get(1)?,
                        bundle: r.get(2)?,
                        replaced_at: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    /// A new instance's first node, started from the file `id`: the store's instance is
    /// `instance_key_id`, and the file's row keeps the instance's keys `bundle` (sealed under the
    /// file), both written at `now` in one transaction. False when the store has an instance
    /// already: another node made it first, or it was there before.
    pub fn instance_file_first(
        &mut self,
        id: &str,
        instance_key_id: &str,
        bundle: &[u8],
        now: i64,
    ) -> Result<bool> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let there: Option<String> = tx
            .query_row("SELECT key_id FROM instance WHERE one = 1", [], |r| {
                r.get(0)
            })
            .optional()?;
        if there.is_some() {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO instance (one, key_id, created_at) VALUES (1, ?1, ?2)",
            params![instance_key_id, now],
        )?;
        tx.execute(
            "INSERT INTO instance_files (id, instance_key_id, bundle, created_at) \
             VALUES (?1, ?2, ?3, ?4)",
            params![id, instance_key_id, bundle, now],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// The instance file `id`, made at `now` on a node of the instance `instance_key_id`, with
    /// its `bundle`: every other file's row is replaced (its bundle goes). The ids replaced.
    /// Refused when the store's instance isn't `instance_key_id`.
    pub fn instance_file_replace(
        &mut self,
        id: &str,
        instance_key_id: &str,
        bundle: &[u8],
        now: i64,
    ) -> Result<Vec<String>> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let there: Option<String> = tx
            .query_row("SELECT key_id FROM instance WHERE one = 1", [], |r| {
                r.get(0)
            })
            .optional()?;
        match there {
            Some(there) if there == instance_key_id => {}
            Some(there) => anyhow::bail!(
                "this node's instance key is {instance_key_id}, and the store's instance is \
                 {there}'s"
            ),
            None => anyhow::bail!("no node has started on this store yet: start this node first"),
        }
        let replaced = tx
            .prepare("SELECT id FROM instance_files WHERE replaced_at IS NULL ORDER BY id")?
            .query_map([], |r| r.get(0))?
            .collect::<crate::db::Result<Vec<String>>>()?;
        tx.execute(
            "UPDATE instance_files SET bundle = NULL, replaced_at = ?1 WHERE replaced_at IS NULL",
            params![now],
        )?;
        tx.execute(
            "INSERT INTO instance_files (id, instance_key_id, bundle, created_at) \
             VALUES (?1, ?2, ?3, ?4)",
            params![id, instance_key_id, bundle, now],
        )?;
        tx.commit()?;
        Ok(replaced)
    }

    /// Says the instance key's id is `mine` at its first node's start (`now`, Unix seconds):
    /// `Ok(None)` when it is (or was written now), `Ok(Some(theirs))` when the instance's is
    /// another.
    pub fn instance_key(&mut self, mine: &str, now: i64) -> Result<Option<String>> {
        self.conn.execute(
            "INSERT OR IGNORE INTO instance (one, key_id, created_at) VALUES (1, ?1, ?2)",
            params![mine, now],
        )?;
        Ok(self.instance_key_id()?.filter(|theirs| theirs != mine))
    }

    /// The instance key's id, once a node has started.
    pub fn instance_key_id(&self) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT key_id FROM instance WHERE one = 1", [], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// Puts the vault entry `name` (`sealed`; `None`, removed), written by `node` at `now`, with
    /// the next `seq`: that `seq`. With `if_absent` only when the store has no entry of the name
    /// (a node's first start, or a key that the first node to make it gives the others), `None`
    /// when it has one.
    pub fn vault_entry_put(
        &mut self,
        name: &str,
        sealed: Option<&[u8]>,
        node: &str,
        now: i64,
        if_absent: bool,
    ) -> Result<Option<i64>> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if if_absent {
            let there: Option<i64> = tx
                .query_row(
                    "SELECT seq FROM vault_entries WHERE name = ?1",
                    params![name],
                    |r| r.get(0),
                )
                .optional()?;
            if there.is_some() {
                return Ok(None);
            }
        }
        let seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM vault_entries",
            [],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT INTO vault_entries (name, sealed, seq, node, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT (name) DO UPDATE SET sealed = excluded.sealed, seq = excluded.seq, \
             node = excluded.node, updated_at = excluded.updated_at",
            params![name, sealed, seq, node, now],
        )?;
        tx.commit()?;
        Ok(Some(seq))
    }

    /// The vault entries put after `seq`, in the order they were put.
    pub fn vault_entries_since(&self, seq: i64) -> Result<Vec<VaultRow>> {
        let rows = self
            .conn
            .prepare("SELECT name, sealed, seq FROM vault_entries WHERE seq > ?1 ORDER BY seq")?
            .query_map(params![seq], |r| {
                Ok(VaultRow {
                    name: r.get(0)?,
                    sealed: r.get(1)?,
                    seq: r.get(2)?,
                })
            })?
            .collect::<crate::db::Result<_>>()?;
        Ok(rows)
    }

    /// Keeps a new join token `id`, its sealed `bundle`, made at `now`: when it ends. Rows of
    /// tokens that ended or were used more than a day ago go.
    pub fn join_token_add(&mut self, id: &str, bundle: &[u8], now: i64) -> Result<i64> {
        let expires_at = now + JOIN_TOKEN_TTL_S;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM join_tokens WHERE expires_at < ?1",
            params![now - JOIN_TOKEN_KEPT_S],
        )?;
        tx.execute(
            "INSERT INTO join_tokens (id, bundle, created_at, expires_at) VALUES (?1, ?2, ?3, ?4)",
            params![id, bundle, now, expires_at],
        )?;
        tx.commit()?;
        Ok(expires_at)
    }

    /// The join token `id`'s row, if there is one.
    pub fn join_token(&self, id: &str) -> Result<Option<JoinToken>> {
        Ok(self
            .conn
            .query_row(
                "SELECT expires_at, used_at, used_by, bundle FROM join_tokens WHERE id = ?1",
                params![id],
                |r| {
                    let used_at: Option<i64> = r.get(1)?;
                    let used_by: Option<String> = r.get(2)?;
                    Ok(JoinToken {
                        expires_at: r.get(0)?,
                        used: used_at.map(|at| (at, used_by.unwrap_or_default())),
                        bundle: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    /// Uses the join token `id` at `now`, `by` the joining node: its bundle goes. False when it
    /// was used, or had ended, first.
    pub fn join_token_claim(&mut self, id: &str, by: &str, now: i64) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE join_tokens SET used_at = ?2, used_by = ?3, bundle = NULL \
             WHERE id = ?1 AND used_at IS NULL AND expires_at > ?2",
            params![id, now, by],
        )?;
        Ok(changed == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_server_at_a_time_holds_a_state_directory() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let held = ServeLock::take(a.path())
            .unwrap()
            .expect("nothing holds it");
        assert!(ServeLock::take(a.path()).unwrap().is_none());
        // Another node's directory, and this one's vault, are locked apart.
        assert!(ServeLock::take(b.path()).unwrap().is_some());
        VaultLock::hold(a.path()).unwrap();
        // The file left behind holds nothing.
        drop(held);
        let file = a.path().join(SERVE_LOCK_FILE);
        assert!(file.exists());
        // One that can't be written (another user's) is still the lock.
        std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o444))
            .unwrap();
        let held = ServeLock::take(a.path())
            .unwrap()
            .expect("nothing holds it");
        assert!(ServeLock::take(a.path()).unwrap().is_none());
        drop(held);
        // A link is refused, not followed.
        std::os::unix::fs::symlink("elsewhere", b.path().join("link")).unwrap();
        std::fs::rename(b.path().join("link"), b.path().join(SERVE_LOCK_FILE)).unwrap();
        assert!(ServeLock::take(b.path()).is_err());
        assert!(!b.path().join("elsewhere").exists());
        assert!(ServeLock::take(a.path()).unwrap().is_some());
    }

    #[test]
    fn the_first_node_s_instance_key_is_the_instance_s() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        assert_eq!(store.instance_key_id().unwrap(), None);
        assert_eq!(store.instance_key("ik-1", 10).unwrap(), None);
        assert_eq!(store.instance_key("ik-1", 20).unwrap(), None);
        assert_eq!(store.instance_key("ik-2", 30).unwrap(), Some("ik-1".into()));
        assert_eq!(store.instance_key_id().unwrap(), Some("ik-1".into()));
    }

    #[test]
    fn an_instance_file_makes_the_instance_once_and_a_new_one_replaces_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        assert_eq!(store.instance_file("f1").unwrap(), None);
        // Before any node: nothing to replace on.
        assert!(store.instance_file_replace("f0", "ik-1", b"x", 1).is_err());
        assert!(store.instance_file_first("f1", "ik-1", b"B1", 10).unwrap());
        assert_eq!(store.instance_key_id().unwrap(), Some("ik-1".into()));
        // A second node of the same file, or another file, finds the instance made.
        assert!(!store.instance_file_first("f1", "ik-2", b"B2", 11).unwrap());
        assert!(!store.instance_file_first("f9", "ik-9", b"B9", 11).unwrap());
        assert_eq!(store.instance_file("f9").unwrap(), None);
        let row = store.instance_file("f1").unwrap().unwrap();
        assert_eq!(
            row,
            InstanceFileRow {
                instance_key_id: "ik-1".into(),
                created_at: 10,
                bundle: Some(b"B1".to_vec()),
                replaced_at: None,
            }
        );
        // The node that starts on it writes its instance key as the store's: the same.
        assert_eq!(store.instance_key("ik-1", 12).unwrap(), None);
        // Another instance's node can't replace it.
        assert!(
            store
                .instance_file_replace("f2", "ik-2", b"B2", 20)
                .is_err()
        );
        assert_eq!(
            store
                .instance_file_replace("f2", "ik-1", b"B2", 20)
                .unwrap(),
            vec!["f1".to_owned()]
        );
        let old = store.instance_file("f1").unwrap().unwrap();
        assert_eq!((old.bundle, old.replaced_at), (None, Some(20)));
        let new = store.instance_file("f2").unwrap().unwrap();
        assert_eq!((new.bundle, new.replaced_at), (Some(b"B2".to_vec()), None));
        // A plain node's store: no file, an instance.
        let plain = tempfile::tempdir().unwrap();
        let mut store = Store::open(plain.path()).unwrap();
        assert_eq!(store.instance_key("ik-3", 1).unwrap(), None);
        assert!(!store.instance_file_first("f3", "ik-4", b"B", 2).unwrap());
        assert_eq!(store.instance_key_id().unwrap(), Some("ik-3".into()));
        assert!(
            store
                .instance_file_replace("f3", "ik-3", b"B", 3)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn vault_entries_come_in_the_order_they_were_put() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        assert_eq!(
            store
                .vault_entry_put("secret/a", Some(b"A1"), "n1", 1, false)
                .unwrap(),
            Some(1)
        );
        assert_eq!(
            store
                .vault_entry_put("push", Some(b"P1"), "n1", 1, true)
                .unwrap(),
            Some(2)
        );
        // The first node's push key stays.
        assert_eq!(
            store
                .vault_entry_put("push", Some(b"P2"), "n2", 2, true)
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .vault_entry_put("secret/a", Some(b"A2"), "n2", 3, false)
                .unwrap(),
            Some(3)
        );
        assert_eq!(
            store
                .vault_entry_put("secret/b", None, "n2", 4, false)
                .unwrap(),
            Some(4)
        );
        let all = store.vault_entries_since(0).unwrap();
        let got: Vec<_> = all
            .iter()
            .map(|r| (r.name.as_str(), r.sealed.as_deref(), r.seq))
            .collect();
        assert_eq!(
            got,
            [
                ("push", Some(&b"P1"[..]), 2),
                ("secret/a", Some(&b"A2"[..]), 3),
                ("secret/b", None, 4)
            ]
        );
        assert_eq!(store.vault_entries_since(3).unwrap().len(), 1);
        assert!(store.vault_entries_since(4).unwrap().is_empty());
    }

    #[test]
    fn a_join_token_is_used_once_and_within_its_hour() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let now = 1_800_000_000;
        assert_eq!(
            store.join_token_add("t1", b"sealed", now).unwrap(),
            now + 3600
        );
        let row = store.join_token("t1").unwrap().unwrap();
        assert_eq!(row.refusal(now + 10), None);
        assert_eq!(row.bundle.as_deref(), Some(&b"sealed"[..]));
        assert!(store.join_token("nope").unwrap().is_none());
        // Ended: refused, and it can't be claimed.
        let e = row.refusal(now + 3600).unwrap();
        assert!(
            e.contains("ended at") && e.contains("salsa node token"),
            "{e}"
        );
        assert!(!store.join_token_claim("t1", "host:/s", now + 3600).unwrap());
        // Used once: the bundle goes, and a second use says when and by whom.
        assert!(store.join_token_claim("t1", "host:/s", now + 5).unwrap());
        assert!(!store.join_token_claim("t1", "host:/t", now + 6).unwrap());
        let used = store.join_token("t1").unwrap().unwrap();
        assert_eq!(used.bundle, None);
        let e = used.refusal(now + 7).unwrap();
        assert!(e.contains("was used at") && e.contains("host:/s"), "{e}");
        // A row is kept for a day after its end, then goes with the next token.
        store
            .join_token_add("t2", b"x", now + 3600 + 86_401)
            .unwrap();
        assert!(store.join_token("t1").unwrap().is_none());
    }
}
