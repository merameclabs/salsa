//! First run: a server with no admin is set up from the
//! browser, once.
//!
//! - **Open** in login mode while the store has no `first_run` row, and no grant and no service
//!   principal holds a role of `[admin] roles` ([`Store::first_run_open`]).
//! - **The code** ([`Code`]): 20 symbols of Crockford's base32 alphabet (100 bits) from the OS's
//!   random source, made at a start of the edge. It is shown once, on stderr's first-run line
//!   ([`line`]), in the link's fragment. It is never logged or audited, and has no attempt
//!   limit: 100 bits can't be guessed. The store keeps its SHA-256 alone, as the instance's one
//!   code, so that any node takes the code one node printed
//!   ([`Store::first_run_code_claim`]): a node's start makes a new one unless another node that is
//!   up made the one there is.
//! - **Completing it** ([`Store::complete_first_run`]) checks it is still open, and writes the
//!   local account, its passkey, the grant of the first admin role, the `first_run` row and both
//!   audit entries in one transaction, so two finishes can't both make an admin.
//! - **A local account** is a `users` row whose issuer is [`LOCAL_ISSUER`] and whose subject is
//!   its own id: its email is the one the person typed, taken as verified. It signs in with
//!   passkeys alone.

use crate::db::{OptionalExtension, params};
use anyhow::Result;
use zeroize::Zeroizing;

use crate::audit::{self, Event};
use crate::passkey::store::{HANDLE_LEN, insert_passkey};
use crate::store::Store;
use crate::users;

/// A local account's issuer. An OIDC issuer is always an `https` URL, so the two never meet.
pub const LOCAL_ISSUER: &str = "local";

/// The code's alphabet: Crockford's base32.
pub const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// How many symbols a code has.
pub const CODE_LEN: usize = 20;
/// The longest a name may be, in characters.
pub const NAME_CHARS: std::ops::RangeInclusive<usize> = 1..=128;

/// The first-run code. No `Debug`, and zeroized on drop.
pub struct Code(Zeroizing<String>);

impl Code {
    /// A new code from the OS's random source.
    pub fn generate() -> Self {
        let mut bytes = [0u8; CODE_LEN];
        getrandom::fill(&mut bytes).expect("the OS random number generator works");
        // 256 is a multiple of 32: taking the low five bits of each byte is uniform.
        let code = bytes
            .iter()
            .map(|b| ALPHABET[(b & 31) as usize] as char)
            .collect::<String>();
        bytes.fill(0);
        Self(Zeroizing::new(code))
    }

    /// The code as a person reads it: five groups of four, joined by `-`.
    pub fn display(&self) -> Zeroizing<String> {
        let mut out = String::with_capacity(CODE_LEN + 4);
        for (i, c) in self.0.chars().enumerate() {
            if i > 0 && i % 4 == 0 {
                out.push('-');
            }
            out.push(c);
        }
        Zeroizing::new(out)
    }

    /// The SHA-256 of the code, as [`digest_of`] makes it of the code typed (an
    /// invitation is found by it, and the store keeps nothing else of its code).
    pub fn digest(&self) -> [u8; 32] {
        digest_of(&self.0).expect("a code is CODE_LEN symbols of the alphabet")
    }
}

/// `typed` without its `-` and spaces, uppercased: a code as [`digest_of`] reads it.
fn normal(typed: &str) -> Zeroizing<Vec<u8>> {
    Zeroizing::new(
        typed
            .bytes()
            .filter(|b| *b != b'-' && *b != b' ')
            .map(|b| b.to_ascii_uppercase())
            .collect(),
    )
}

/// The SHA-256 of `typed` as a code, once its `-` and spaces are removed and it is uppercased:
/// `None` unless it is [`CODE_LEN`] symbols of [`ALPHABET`].
pub fn digest_of(typed: &str) -> Option<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let normal = normal(typed);
    if normal.len() != CODE_LEN || !normal.iter().all(|b| ALPHABET.contains(b)) {
        return None;
    }
    Some(Sha256::digest(normal.as_slice()).into())
}

/// The kind of `held` row ([`crate::shared`]) the instance's first-run code is: by its SHA-256,
/// the name of the node that printed it.
pub const HELD_KIND: &str = "first-run";
/// How long the store keeps a first-run code: until first run is done, in practice.
const HELD_S: i64 = 10 * 365 * 86_400;

/// The one line `salsa serve` writes on stderr while first run is open: the link, with the code
/// in its fragment so that no request line or proxy log holds it.
pub fn line(public_url: &str, code: &Code) -> Zeroizing<String> {
    Zeroizing::new(format!(
        "salsa serve: first run: open {}/app/setup#code={} to make the first admin",
        public_url.trim_end_matches('/'),
        code.display().as_str()
    ))
}

/// A first-run name's rule (an invitation's too): 1–128 characters, with no control character,
/// and not only spaces.
pub fn check_name(name: &str) -> Result<(), String> {
    if !NAME_CHARS.contains(&name.chars().count()) || name.chars().any(char::is_control) {
        Err("it must be 1 to 128 characters, with no control character".into())
    } else if name.trim().is_empty() {
        Err("it must have a character that isn't a space".into())
    } else {
        Ok(())
    }
}

/// The first admin, as first run's finish writes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstAdmin {
    /// The email (lowercased) and the name the person typed.
    pub email: String,
    pub name: String,
    /// The WebAuthn user handle the registration used.
    pub handle: [u8; HANDLE_LEN],
    /// The passkey's credential id and webauthn-rs's `Passkey` JSON.
    pub credential_id: Vec<u8>,
    pub passkey: String,
    /// The role it is granted: the first of `[admin] roles`.
    pub role: String,
}

/// Why first run's finish wrote nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotDone {
    /// First run isn't open (any more).
    Closed,
    /// The credential is registered already.
    AlreadyRegistered,
}

/// Whether a role of `admin_roles` is held by a grant or a service principal, or first run is done.
fn closed(conn: &crate::db::Connection, admin_roles: &[String]) -> Result<bool> {
    let done: Option<i64> = conn
        .query_row("SELECT 1 FROM first_run WHERE id = 1", [], |r| r.get(0))
        .optional()?;
    if done.is_some() {
        return Ok(true);
    }
    let mut held = conn.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM role_grants WHERE role = ?1) \
           OR EXISTS (SELECT 1 FROM principal_roles WHERE role = ?1)",
    )?;
    for role in admin_roles {
        if held.query_row(params![role], |r| r.get::<_, bool>(0))? {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Store {
    /// Makes the code whose SHA-256 is `digest` the instance's first-run code, printed by `node`
    /// at `now` (Unix seconds), unless another node that is up printed the one there is: then
    /// that node's name. A code of this node's from an earlier start, or of a node that is gone,
    /// is replaced.
    pub fn first_run_code_claim(
        &mut self,
        digest: &[u8; 32],
        node: &str,
        now: i64,
    ) -> Result<Option<String>> {
        // Whether the code's maker is up is read in the same transaction as the code, so that a
        // node that started a moment ago and claimed first is seen by the one that claims next.
        let now_ms = self.store_clock_ms()?;
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let maker: Option<Vec<u8>> = tx
            .query_row(
                "SELECT body FROM held WHERE kind = ?1 ORDER BY ends_at DESC LIMIT 1",
                params![HELD_KIND],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(maker) = maker.map(|m| String::from_utf8_lossy(&m).into_owned())
            && maker != node
        {
            let seen: Option<(i64, i64)> = tx
                .query_row(
                    "SELECT stopped_at, seen_at FROM nodes WHERE name = ?1",
                    params![&maker],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let gone_after = crate::nodes::GONE_AFTER.as_millis() as i64;
            if seen.is_some_and(|(stopped, seen_at)| stopped == 0 && now_ms - seen_at <= gone_after)
            {
                return Ok(Some(maker));
            }
        }
        tx.execute("DELETE FROM held WHERE kind = ?1", params![HELD_KIND])?;
        tx.execute(
            "INSERT INTO held (kind, id, body, ends_at) VALUES (?1, ?2, ?3, ?4)",
            params![HELD_KIND, &digest[..], node.as_bytes(), now + HELD_S],
        )?;
        tx.commit()?;
        Ok(None)
    }

    /// Whether `typed` is the instance's first-run code.
    pub fn first_run_code_is(&self, typed: &str) -> Result<bool> {
        let Some(digest) = digest_of(typed) else {
            return Ok(false);
        };
        Ok(self.held_get(HELD_KIND, &digest)?.is_some())
    }

    /// Whether first run is open: no `first_run` row, and no grant (to an email,
    /// signed in or not) and no service principal holds a role of `admin_roles`.
    pub fn first_run_open(&self, admin_roles: &[String]) -> Result<bool> {
        Ok(!closed(&self.conn, admin_roles)?)
    }

    /// First run's finish, in one transaction: while first run is still
    /// open, the local account, its passkey, the grant of `admin.role` to its email, the
    /// `first_run` row, and `role.granted` and `setup.completed` audited as the new user. Its id.
    pub fn complete_first_run(
        &mut self,
        admin: &FirstAdmin,
        admin_roles: &[String],
        now: i64,
    ) -> Result<Result<String, NotDone>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        if closed(&tx, admin_roles)? {
            return Ok(Err(NotDone::Closed));
        }
        let id = users::new_user_id();
        tx.execute(
            "INSERT INTO users (id, issuer, subject, email, email_verified, name, created_at, \
               last_login_at, passkey_handle) VALUES (?1, ?2, ?1, ?3, 1, ?4, ?5, ?5, ?6)",
            params![
                id,
                LOCAL_ISSUER,
                admin.email,
                admin.name,
                now,
                admin.handle.to_vec()
            ],
        )?;
        if insert_passkey(&tx, &id, &admin.credential_id, &admin.passkey, now)?.is_none() {
            return Ok(Err(NotDone::AlreadyRegistered));
        }
        let roles = vec![admin.role.clone()];
        users::insert_grants(&tx, &admin.email, &roles, now)?;
        tx.execute(
            "INSERT INTO first_run (id, user_id, done_at) VALUES (1, ?1, ?2)",
            params![id, now],
        )?;
        tx.execute("DELETE FROM held WHERE kind = ?1", params![HELD_KIND])?;
        let granted = Event::RoleGranted { roles };
        audit::append(&tx, &id, &admin.email, &granted, now)?;
        let completed = Event::SetupCompleted {
            email: admin.email.clone(),
            role: admin.role.clone(),
        };
        audit::append(&tx, &id, &id, &completed, now)?;
        tx.commit()?;
        Ok(Ok(id))
    }
}

#[cfg(test)]
mod tests;
