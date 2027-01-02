//! Users and role grants.
//!
//! - A user is created at their first sign-in, keyed by (issuer, `sub`); each sign-in updates
//!   their email, `email_verified`, name and last sign-in time.
//! - Grants are by email, stored lowercase, and compared with the user's email after ASCII
//!   lowercasing. A user holds a grant's role only when their last ID token said
//!   `email_verified: true`.
//! - Roles are read for every request, with no cache.

use crate::db::{Connection, OptionalExtension, params};
use anyhow::Result;

use crate::store::Store;

/// A user, as the store holds them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    /// `u-` and 24 lowercase hex digits.
    pub id: String,
    pub issuer: String,
    pub subject: String,
    pub email: Option<String>,
    pub email_verified: bool,
    pub name: Option<String>,
    pub created_at: i64,
    pub last_login_at: i64,
}

/// What a sign-in's ID token says about its user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub issuer: String,
    pub subject: String,
    pub email: Option<String>,
    pub email_verified: bool,
    pub name: Option<String>,
}

/// A grant: an email (lowercase) and a role.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Grant {
    pub email: String,
    pub role: String,
}

pub(crate) fn new_user_id() -> String {
    salsa_ipc::random_id::<12>("u-")
}

pub(crate) fn user_of(row: &crate::db::Row<'_>) -> crate::db::Result<User> {
    Ok(User {
        id: row.get(0)?,
        issuer: row.get(1)?,
        subject: row.get(2)?,
        email: row.get(3)?,
        email_verified: row.get::<_, i64>(4)? == 1,
        name: row.get(5)?,
        created_at: row.get(6)?,
        last_login_at: row.get(7)?,
    })
}

const USER_COLUMNS: &str =
    "id, issuer, subject, email, email_verified, name, created_at, last_login_at";

/// The user with id `id`, on `conn` (a transaction's, too).
pub(crate) fn user(conn: &Connection, id: &str) -> Result<Option<User>> {
    Ok(conn
        .prepare_cached(&format!("SELECT {USER_COLUMNS} FROM users WHERE id = ?1"))?
        .query_row(params![id], user_of)
        .optional()?)
}

/// Grants each of `roles` to `email` on `conn`; roles already granted are no-ops.
pub(crate) fn insert_grants(
    conn: &Connection,
    email: &str,
    roles: &[String],
    now: i64,
) -> Result<()> {
    for role in roles {
        conn.execute(
            "INSERT OR IGNORE INTO role_grants (email, role, created_at) VALUES (?1, ?2, ?3)",
            params![email, role, now],
        )?;
    }
    Ok(())
}

/// Revokes each of `roles` from `email` on `conn`; roles not granted are no-ops.
pub(crate) fn delete_grants(conn: &Connection, email: &str, roles: &[String]) -> Result<()> {
    for role in roles {
        conn.execute(
            "DELETE FROM role_grants WHERE email = ?1 AND role = ?2",
            params![email, role],
        )?;
    }
    Ok(())
}

/// The roles user `?1` holds now: those granted to their email, once it is verified, unless an
/// admin turned them off.
pub(crate) const USER_ROLES: &str = "SELECT g.role FROM role_grants g JOIN users u \
    ON g.email = lower(u.email) WHERE u.id = ?1 AND u.email_verified = 1 \
    AND NOT EXISTS (SELECT 1 FROM disabled_users d WHERE d.user_id = u.id)";

impl Store {
    /// A sign-in: creates the user of (issuer, subject), or updates their email,
    /// `email_verified`, name and last sign-in time. Their id.
    pub fn upsert_user(&mut self, identity: &Identity, now: i64) -> Result<String> {
        let id: String = self.conn.query_row(
            "INSERT INTO users (id, issuer, subject, email, email_verified, name, created_at, \
               last_login_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7) \
             ON CONFLICT (issuer, subject) DO UPDATE SET email = excluded.email, \
               email_verified = excluded.email_verified, name = excluded.name, \
               last_login_at = excluded.last_login_at \
             RETURNING id",
            params![
                new_user_id(),
                identity.issuer,
                identity.subject,
                identity.email,
                identity.email_verified as i64,
                identity.name,
                now
            ],
            |r| r.get(0),
        )?;
        Ok(id)
    }

    /// A sign-in that isn't through the IdP (a passkey's): user `id`'s last sign-in is `now`.
    pub fn signed_in_now(&mut self, id: &str, now: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE users SET last_login_at = ?2 WHERE id = ?1",
            params![id, now],
        )?;
        Ok(())
    }

    /// The user with id `id`.
    pub fn user(&self, id: &str) -> Result<Option<User>> {
        user(&self.conn, id)
    }

    /// The ids of the users whose email is `email`, ASCII case aside, sorted (the audit
    /// log found by who).
    pub fn users_with_email(&self, email: &str) -> Result<Vec<String>> {
        Ok(self
            .conn
            .prepare_cached("SELECT id FROM users WHERE lower(email) = lower(?1) ORDER BY id")?
            .query_map(params![email], |r| r.get(0))?
            .collect::<crate::db::Result<_>>()?)
    }

    /// The roles user `id` holds now, sorted.
    pub fn roles_of(&self, id: &str) -> Result<Vec<String>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT DISTINCT role FROM ({USER_ROLES}) ORDER BY role"
            ))?
            .query_map(params![id], |r| r.get(0))?
            .collect::<crate::db::Result<_>>()?)
    }

    /// The ids of the users who hold one of `roles` now (by their verified email's grants, and
    /// not turned off), sorted: an approval's approvers (approver role).
    pub fn holders_of(&self, roles: &[String]) -> Result<Vec<String>> {
        if roles.is_empty() {
            return Ok(Vec::new());
        }
        let marks = (1..=roles.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        Ok(self
            .conn
            .prepare(&format!(
                "SELECT DISTINCT u.id FROM users u JOIN role_grants g ON g.email = lower(u.email) \
                 WHERE u.email_verified = 1 AND g.role IN ({marks}) \
                 AND NOT EXISTS (SELECT 1 FROM disabled_users d WHERE d.user_id = u.id) \
                 ORDER BY u.id"
            ))?
            .query_map(crate::db::params_from_iter(roles.iter()), |r| r.get(0))?
            .collect::<crate::db::Result<_>>()?)
    }

    /// Grants `role` to `email` (already checked and lowercased); granting twice is a no-op.
    pub fn grant(&mut self, email: &str, role: &str, now: i64) -> Result<()> {
        self.grant_roles(email, &[role.to_owned()], now)
    }

    /// `salsa user grant`: grants each of `roles` to `email` (checked and lowercased), in one
    /// transaction with its audit entry. Roles already granted are no-ops.
    pub fn grant_roles(&mut self, email: &str, roles: &[String], now: i64) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        insert_grants(&tx, email, roles, now)?;
        let event = crate::audit::Event::RoleGranted {
            roles: roles.to_vec(),
        };
        crate::audit::append_as(self.actor.as_deref(), &tx, email, &event, now)?;
        tx.commit()?;
        Ok(())
    }

    /// `salsa user revoke`: revokes each of `roles` from `email`, in one transaction with its
    /// audit entry. Roles not granted are no-ops.
    pub fn revoke_roles(&mut self, email: &str, roles: &[String], now: i64) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        delete_grants(&tx, email, roles)?;
        let event = crate::audit::Event::RoleRevoked {
            roles: roles.to_vec(),
        };
        crate::audit::append_as(self.actor.as_deref(), &tx, email, &event, now)?;
        tx.commit()?;
        Ok(())
    }

    /// Revokes `role` from `email`; revoking what isn't granted is a no-op.
    pub fn revoke(&mut self, email: &str, role: &str) -> Result<()> {
        self.revoke_roles(email, &[role.to_owned()], crate::store::now())
    }

    /// Every user, oldest first, with the roles each holds now.
    pub fn list_users(&self) -> Result<Vec<(User, Vec<String>)>> {
        let users: Vec<User> = self
            .conn
            .prepare_cached(&format!(
                "SELECT {USER_COLUMNS} FROM users ORDER BY created_at, id"
            ))?
            .query_map([], user_of)?
            .collect::<crate::db::Result<_>>()?;
        users
            .into_iter()
            .map(|u| {
                let roles = self.roles_of(&u.id)?;
                Ok((u, roles))
            })
            .collect()
    }

    /// Every grant, sorted by email, then role.
    pub fn list_grants(&self) -> Result<Vec<Grant>> {
        Ok(self
            .conn
            .prepare_cached("SELECT email, role FROM role_grants ORDER BY email, role")?
            .query_map([], |r| {
                Ok(Grant {
                    email: r.get(0)?,
                    role: r.get(1)?,
                })
            })?
            .collect::<crate::db::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Principal;
    use crate::inventory::TargetInput;

    fn identity(sub: &str, email: Option<&str>, verified: bool) -> Identity {
        Identity {
            issuer: "https://idp.example".into(),
            subject: sub.into(),
            email: email.map(Into::into),
            email_verified: verified,
            name: Some("Someone".into()),
        }
    }

    fn add(store: &mut Store, name: &str, roles: &[&str]) {
        let entry = TargetInput {
            group: None,
            client: false,
            client_of: None,
            name: name.into(),
            kind: crate::inventory::TargetKind::Ssh,
            host: Some("10.0.0.1".into()),
            port: Some(22),
            url: None,
            headers: Vec::new(),
            user: "u".into(),
            host_key_sha256: Some("SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg".into()),
            host_ca: None,
            max_sessions: None,
            sudo_path: None,
            password_ref: None,
            osc52: None,
            osc8_schemes: None,
            roles: roles.iter().map(|r| (*r).to_owned()).collect(),
            tags: Vec::new(),
            cert_sha256: None,
            cert_ca: None,
            clipboard: None,
            clipboard_max_bytes: None,
            clipboard_formats: None,
            clipboard_max_image_bytes: None,
            files: None,
            files_via: None,
            class: None,
            audio: None,
            session_hosts: Vec::new(),
            rdp_login: Default::default(),
        }
        .check()
        .unwrap();
        store.add_target(&entry, false, 1).unwrap();
    }

    fn names(store: &Store, p: &Principal) -> Vec<String> {
        store
            .usable_targets(p)
            .unwrap()
            .into_iter()
            .map(|(n, _)| n)
            .collect()
    }

    /// Approver role: who holds a role now, by a verified email's grant, and not turned off.
    #[test]
    fn the_holders_of_roles_are_found() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let mut user = |sub: &str, email: &str, verified: bool| {
            store
                .upsert_user(&identity(sub, Some(email), verified), 1)
                .unwrap()
        };
        let ann = user("a", "Ann@example.test", true);
        let bob = user("b", "bob@example.test", true);
        let eve = user("e", "eve@example.test", false);
        let off = user("o", "off@example.test", true);
        for (email, role) in [
            ("ann@example.test", "approve"),
            ("bob@example.test", "admin"),
            ("eve@example.test", "approve"),
            ("off@example.test", "approve"),
            ("ann@example.test", "ops"),
        ] {
            store.grant(email, role, 1).unwrap();
        }
        store
            .conn
            .execute(
                "INSERT INTO disabled_users VALUES (?1, 2, 'u-admin')",
                params![off],
            )
            .unwrap();
        let roles = |names: &[&str]| names.iter().map(|r| (*r).to_owned()).collect::<Vec<_>>();
        let mut both = vec![ann.clone(), bob.clone()];
        both.sort();
        assert_eq!(
            store.holders_of(&roles(&["approve", "admin"])).unwrap(),
            both
        );
        assert_eq!(store.holders_of(&roles(&["approve"])).unwrap(), [ann]);
        assert!(store.holders_of(&[]).unwrap().is_empty());
        assert!(
            !store
                .holders_of(&roles(&["approve"]))
                .unwrap()
                .contains(&eve)
        );
    }

    #[test]
    fn roles_follow_verified_email_grants() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        add(&mut store, "dev-ssh", &["ops"]);
        add(&mut store, "lab-ssh", &["lab"]);
        add(&mut store, "both", &["lab", "ops"]);
        add(&mut store, "nobody", &[]);

        // Grants are stored lowercase (the CLI lowercases); the user's email isn't.
        store.grant("alice@example.test", "ops", 1).unwrap();
        store.grant("alice@example.test", "ops", 1).unwrap();
        let alice = store
            .upsert_user(&identity("a", Some("Alice@Example.TEST"), true), 10)
            .unwrap();
        assert!(alice.starts_with("u-") && alice.len() == 26, "{alice}");
        assert!(
            alice[2..]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        let a = Principal::User(alice.clone());
        assert_eq!(store.roles_of(&alice).unwrap(), ["ops"]);
        assert_eq!(names(&store, &a), ["both", "dev-ssh"]);
        assert!(store.usable_target(&a, "dev-ssh").unwrap().is_some());
        assert!(store.usable_target(&a, "lab-ssh").unwrap().is_none());
        assert!(store.usable_target(&a, "missing").unwrap().is_none());
        // A target with no roles is no one's.
        assert!(store.usable_target(&a, "nobody").unwrap().is_none());

        // The same subject signs in again: the same user, updated.
        let again = store
            .upsert_user(&identity("a", Some("alice@example.test"), true), 20)
            .unwrap();
        assert_eq!(again, alice);
        assert_eq!(store.user(&alice).unwrap().unwrap().last_login_at, 20);
        assert_eq!(store.user(&alice).unwrap().unwrap().created_at, 10);

        // An unverified email holds no role, though a grant names it.
        store.grant("mallory@example.test", "ops", 1).unwrap();
        let mallory = store
            .upsert_user(&identity("m", Some("mallory@example.test"), false), 10)
            .unwrap();
        let m = Principal::User(mallory.clone());
        assert!(store.roles_of(&mallory).unwrap().is_empty());
        assert!(names(&store, &m).is_empty());
        assert!(store.usable_target(&m, "dev-ssh").unwrap().is_none());
        // …until a sign-in says it is verified.
        store
            .upsert_user(&identity("m", Some("mallory@example.test"), true), 11)
            .unwrap();
        assert_eq!(store.roles_of(&mallory).unwrap(), ["ops"]);
        // No email at all: no roles.
        let anon = store.upsert_user(&identity("x", None, true), 10).unwrap();
        assert!(names(&store, &Principal::User(anon)).is_empty());

        // A revoke applies to the next read.
        store.grant("alice@example.test", "lab", 1).unwrap();
        assert_eq!(names(&store, &a), ["both", "dev-ssh", "lab-ssh"]);
        store.revoke("alice@example.test", "ops").unwrap();
        store.revoke("alice@example.test", "ops").unwrap();
        assert_eq!(store.roles_of(&alice).unwrap(), ["lab"]);
        assert_eq!(names(&store, &a), ["both", "lab-ssh"]);

        // The dev user holds every target, roles or none.
        assert_eq!(
            names(&store, &Principal::Dev),
            ["both", "dev-ssh", "lab-ssh", "nobody"]
        );
        assert!(
            store
                .usable_target(&Principal::Dev, "nobody")
                .unwrap()
                .is_some()
        );

        // The listings.
        assert_eq!(
            store.list_grants().unwrap(),
            [
                Grant {
                    email: "alice@example.test".into(),
                    role: "lab".into()
                },
                Grant {
                    email: "mallory@example.test".into(),
                    role: "ops".into()
                },
            ]
        );
        let users = store.list_users().unwrap();
        assert_eq!(users.len(), 3);
        let (_, roles) = users.iter().find(|(u, _)| u.id == alice).unwrap();
        assert_eq!(roles, &["lab"]);
    }
}
