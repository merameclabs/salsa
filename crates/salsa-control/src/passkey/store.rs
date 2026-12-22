//! Passkey rows.
//!
//! - A passkey row holds webauthn-rs's `Passkey` as JSON: its public key, counter and flags.
//!   Nothing in it is secret.
//! - A user's `passkey_handle` (16 random bytes, the WebAuthn user handle) is made at their first
//!   registration start, and never changes.
//! - A credential id is registered to one passkey, of one user.

use crate::db::{Connection, OptionalExtension, params};
use anyhow::Result;

use crate::store::Store;

/// The length of a user handle, in bytes: a UUID's.
pub const HANDLE_LEN: usize = 16;

/// A passkey, as its owner lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasskeyInfo {
    /// `pk-` and 24 lowercase hex digits.
    pub id: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
}

/// What [`Store::remove_own_passkey`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removal {
    Removed,
    /// No such passkey of the user's.
    NotFound,
    /// The caller's check refused it (its tag).
    Stale,
    /// It is a local account's last passkey: kept.
    LastOfLocal,
}

/// The passkey a sign-in found: its id, its user's, and its `Passkey` JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub id: String,
    pub user_id: String,
    pub passkey: String,
}

fn new_passkey_id() -> String {
    salsa_ipc::random_id::<12>("pk-")
}

/// [`Store::insert_passkey`] on `conn` (a transaction's, too).
pub(crate) fn insert_passkey(
    conn: &Connection,
    user_id: &str,
    credential_id: &[u8],
    passkey: &str,
    now: i64,
) -> Result<Option<PasskeyInfo>> {
    Ok(conn
        .query_row(
            "INSERT INTO passkeys (id, user_id, credential_id, passkey, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (credential_id) DO NOTHING \
             RETURNING id, created_at, last_used_at",
            params![new_passkey_id(), user_id, credential_id, passkey, now],
            info_of,
        )
        .optional()?)
}

fn info_of(row: &crate::db::Row<'_>) -> crate::db::Result<PasskeyInfo> {
    Ok(PasskeyInfo {
        id: row.get(0)?,
        created_at: row.get(1)?,
        last_used_at: row.get(2)?,
    })
}

impl Store {
    /// User `user_id`'s handle, made now if they have none: `None` when there is no such user.
    pub fn passkey_handle(&mut self, user_id: &str) -> Result<Option<[u8; HANDLE_LEN]>> {
        let mut fresh = [0u8; HANDLE_LEN];
        getrandom::fill(&mut fresh).expect("the OS random number generator works");
        self.conn.execute(
            "UPDATE users SET passkey_handle = ?2 WHERE id = ?1 AND passkey_handle IS NULL",
            params![user_id, fresh],
        )?;
        let handle: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT passkey_handle FROM users WHERE id = ?1",
                params![user_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(handle.and_then(|h| h.try_into().ok()))
    }

    /// The credential ids of user `user_id`'s passkeys.
    pub fn credential_ids(&self, user_id: &str) -> Result<Vec<Vec<u8>>> {
        Ok(self
            .conn
            .prepare_cached("SELECT credential_id FROM passkeys WHERE user_id = ?1 ORDER BY id")?
            .query_map(params![user_id], |r| r.get(0))?
            .collect::<crate::db::Result<_>>()?)
    }

    /// Registers a passkey for `user_id`: `None` when `credential_id` is already registered, to
    /// anyone.
    pub fn insert_passkey(
        &mut self,
        user_id: &str,
        credential_id: &[u8],
        passkey: &str,
        now: i64,
    ) -> Result<Option<PasskeyInfo>> {
        insert_passkey(&self.conn, user_id, credential_id, passkey, now)
    }

    /// User `user_id`'s passkeys, by `created_at`, then id.
    pub fn passkeys(&self, user_id: &str) -> Result<Vec<PasskeyInfo>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT id, created_at, last_used_at FROM passkeys WHERE user_id = ?1 \
                 ORDER BY created_at, id",
            )?
            .query_map(params![user_id], info_of)?
            .collect::<crate::db::Result<_>>()?)
    }

    /// Removes user `user_id`'s passkey `id` when `matches` accepts it, in one transaction:
    /// another user's is [`Removal::NotFound`]; a local account's last
    /// is kept, since it has no other way to sign in.
    pub fn remove_own_passkey(
        &mut self,
        user_id: &str,
        id: &str,
        matches: impl FnOnce(&PasskeyInfo) -> bool,
    ) -> Result<Removal> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let found = tx
            .prepare_cached(
                "SELECT id, created_at, last_used_at FROM passkeys WHERE id = ?1 AND user_id = ?2",
            )?
            .query_row(params![id, user_id], info_of)
            .optional()?;
        let Some(found) = found else {
            return Ok(Removal::NotFound);
        };
        if !matches(&found) {
            return Ok(Removal::Stale);
        }
        let (local, count): (bool, i64) = tx.query_row(
            "SELECT u.issuer = ?2, (SELECT count(*) FROM passkeys p WHERE p.user_id = u.id) \
             FROM users u WHERE u.id = ?1",
            params![user_id, crate::first_run::LOCAL_ISSUER],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if local && count <= 1 {
            return Ok(Removal::LastOfLocal);
        }
        tx.execute(
            "DELETE FROM passkeys WHERE id = ?1 AND user_id = ?2",
            params![id, user_id],
        )?;
        tx.commit()?;
        Ok(Removal::Removed)
    }

    /// Removes user `user_id`'s passkey `id`: whether they had it. Another user's is untouched.
    pub fn remove_passkey(&mut self, user_id: &str, id: &str) -> Result<bool> {
        Ok(self.conn.execute(
            "DELETE FROM passkeys WHERE id = ?1 AND user_id = ?2",
            params![id, user_id],
        )? > 0)
    }

    /// The passkey registered with `credential_id`, when it belongs to the user whose handle is
    /// `handle`.
    pub fn passkey_for_sign_in(
        &self,
        credential_id: &[u8],
        handle: &[u8],
    ) -> Result<Option<Found>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT p.id, p.user_id, p.passkey FROM passkeys p JOIN users u \
                 ON u.id = p.user_id WHERE p.credential_id = ?1 AND u.passkey_handle = ?2",
            )?
            .query_row(params![credential_id, handle], |r| {
                Ok(Found {
                    id: r.get(0)?,
                    user_id: r.get(1)?,
                    passkey: r.get(2)?,
                })
            })
            .optional()?)
    }

    /// A sign-in with passkey `id`: its last use is `now`, and its `Passkey` JSON becomes
    /// `passkey` when it changed (its counter).
    pub fn passkey_used(&mut self, id: &str, passkey: Option<&str>, now: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE passkeys SET last_used_at = ?2, passkey = coalesce(?3, passkey) WHERE id = ?1",
            params![id, now, passkey],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::Method;
    use crate::users::Identity;

    fn user(store: &mut Store, sub: &str) -> String {
        store
            .upsert_user(
                &Identity {
                    issuer: "https://idp.example".into(),
                    subject: sub.into(),
                    email: Some(format!("{sub}@example.test")),
                    email_verified: true,
                    name: None,
                },
                1,
            )
            .unwrap()
    }

    fn passkey_json(store: &Store, id: &str) -> (String, Option<i64>) {
        store
            .conn
            .query_row(
                "SELECT passkey, last_used_at FROM passkeys WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    }

    #[test]
    fn passkeys_are_stored_per_user() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_sqlite(dir.path()).unwrap();
        let alice = user(&mut store, "alice");
        let bob = user(&mut store, "bob");

        // A handle is made once, and stays; each user's is their own.
        let ha = store.passkey_handle(&alice).unwrap().unwrap();
        assert_eq!(store.passkey_handle(&alice).unwrap().unwrap(), ha);
        let hb = store.passkey_handle(&bob).unwrap().unwrap();
        assert_ne!(ha, hb);
        assert_eq!(store.passkey_handle("u-nobody").unwrap(), None);
        // The unique index holds even against a write that bypasses passkey_handle.
        assert!(
            store
                .conn
                .execute(
                    "UPDATE users SET passkey_handle = ?1 WHERE id = ?2",
                    params![ha, bob],
                )
                .is_err()
        );

        // Insert, then list by user, sorted by created_at, then id.
        let a2 = store
            .insert_passkey(&alice, b"cred-a2", "{\"n\":2}", 20)
            .unwrap()
            .unwrap();
        let a1 = store
            .insert_passkey(&alice, b"cred-a1", "{\"n\":1}", 10)
            .unwrap()
            .unwrap();
        let a3 = store
            .insert_passkey(&alice, b"cred-a3", "{\"n\":3}", 20)
            .unwrap()
            .unwrap();
        for p in [&a1, &a2, &a3] {
            assert!(p.id.starts_with("pk-") && p.id.len() == 27, "{}", p.id);
            assert!(
                p.id[3..]
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            );
            assert_eq!(p.last_used_at, None);
        }
        assert_eq!(a1.created_at, 10);
        let mut later = [a2.clone(), a3.clone()];
        later.sort_by(|x, y| x.id.cmp(&y.id));
        let want: Vec<PasskeyInfo> = [a1.clone()].into_iter().chain(later).collect();
        assert_eq!(store.passkeys(&alice).unwrap(), want);
        let b1 = store
            .insert_passkey(&bob, b"cred-b1", "{\"n\":9}", 5)
            .unwrap()
            .unwrap();
        assert_eq!(store.passkeys(&bob).unwrap(), std::slice::from_ref(&b1));
        assert_eq!(store.credential_ids(&bob).unwrap(), [b"cred-b1".to_vec()]);
        assert_eq!(store.credential_ids(&alice).unwrap().len(), 3);

        // A credential id is unique across users.
        assert_eq!(
            store.insert_passkey(&bob, b"cred-a1", "{}", 30).unwrap(),
            None
        );
        assert_eq!(
            store.insert_passkey(&alice, b"cred-a1", "{}", 30).unwrap(),
            None
        );

        // A sign-in finds a passkey by credential id, only with its own user's handle.
        assert_eq!(
            store.passkey_for_sign_in(b"cred-a1", &ha).unwrap(),
            Some(Found {
                id: a1.id.clone(),
                user_id: alice.clone(),
                passkey: "{\"n\":1}".into()
            })
        );
        assert_eq!(store.passkey_for_sign_in(b"cred-a1", &hb).unwrap(), None);
        assert_eq!(store.passkey_for_sign_in(b"cred-zz", &ha).unwrap(), None);

        // An updated Passkey and last_used_at persist; an unchanged one keeps its JSON.
        store.passkey_used(&a1.id, Some("{\"n\":11}"), 50).unwrap();
        assert_eq!(
            passkey_json(&store, &a1.id),
            ("{\"n\":11}".into(), Some(50))
        );
        store.passkey_used(&a1.id, None, 60).unwrap();
        assert_eq!(
            passkey_json(&store, &a1.id),
            ("{\"n\":11}".into(), Some(60))
        );
        drop(store);
        let mut store = Store::open_sqlite(dir.path()).unwrap();
        assert_eq!(store.passkeys(&alice).unwrap()[0].last_used_at, Some(60));

        // Removing: only one's own; another user's id is not found, and stays.
        assert!(!store.remove_passkey(&bob, &a2.id).unwrap());
        assert!(
            !store
                .remove_passkey(&alice, "pk-000000000000000000000000")
                .unwrap()
        );
        assert!(store.remove_passkey(&alice, &a2.id).unwrap());
        assert!(!store.remove_passkey(&alice, &a2.id).unwrap());
        assert_eq!(store.passkeys(&alice).unwrap().len(), 2);
        assert_eq!(store.passkeys(&bob).unwrap(), [b1]);

        // Deleting a user deletes their passkeys.
        store
            .conn
            .execute("DELETE FROM users WHERE id = ?1", params![alice])
            .unwrap();
        let left: i64 = store
            .conn
            .query_row("SELECT count(*) FROM passkeys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 1);

        // Login sessions record how they were made.
        store.create_session(&bob, Method::Oidc, 600, 100).unwrap();
        store
            .create_session(&bob, Method::Passkey, 600, 101)
            .unwrap();
        let methods: Vec<String> = store
            .conn
            .prepare("SELECT method FROM login_sessions ORDER BY created_at")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<crate::db::Result<_>>()
            .unwrap();
        assert_eq!(methods, ["oidc", "passkey"]);
    }
}
