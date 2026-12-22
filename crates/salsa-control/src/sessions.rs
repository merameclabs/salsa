//! Login sessions.
//!
//! - A session's token is 32 random bytes in base64url without padding (43 characters). It
//!   lives only in the browser's `__Host-salsa_session` cookie: the store keeps its SHA-256.
//! - Sessions are absolute: no idle timeout and no refresh. A lookup needs `expires_at > now`,
//!   and deletes an expired row.
//! - **Audited**: a sign-in ([`Store::sign_in`]) as `login.signed_in`,
//!   with its method and address, and every end as `login.ended`, with why: signed out, expired
//!   (at a lookup, or the edge's sweep), replaced by a new sign-in, or its person turned off or
//!   removed. Each entry's subject is the session's id ([`login_session_id`]), in the same
//!   transaction as the row's change. A test's session ([`Store::create_session`]) is neither.

use crate::audit::{self, Event};
use crate::db::{OptionalExtension, TransactionBehavior, params};
use anyhow::Result;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::store::Store;

/// A session token's length: 32 bytes in base64url, unpadded.
pub const TOKEN_LEN: usize = 43;

/// The range of `[login] session_ttl_s`, and its default (12 h).
pub const SESSION_TTL_S: std::ops::RangeInclusive<i64> = 300..=604_800;
pub const DEFAULT_SESSION_TTL_S: i64 = 43_200;

/// How a login session was made: `login_sessions.method`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// A sign-in through the IdP.
    Oidc,
    /// A sign-in with a passkey alone.
    Passkey,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Oidc => "oidc",
            Self::Passkey => "passkey",
        }
    }
}

/// A session token: the cookie's value. No `Debug`, and zeroized on drop.
pub struct SessionToken(Zeroizing<String>);

impl SessionToken {
    fn generate() -> Self {
        Self(crate::oidc::random_b64())
    }

    /// The cookie's value.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl zeroize::ZeroizeOnDrop for SessionToken {}

/// A login session that is valid now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginSession {
    /// Its id ([`login_session_id`]): what its sign-in's and its end's audit entries name, and
    /// what a ticket its launches made carries (a sign-out detaches the connections it made).
    pub id: String,
    pub user_id: String,
    pub method: String,
    pub created_at: i64,
    pub expires_at: i64,
}

/// SHA-256 of a token: the store's key. A value that can't be a token never matches a row.
fn token_hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

/// A login session's id in the audit log: `ls-` and 16 hex digits of
/// the SHA-256 of its token's SHA-256, the store's key. It names the session in the entries of
/// its sign-in and of its end, and nothing can be learnt of the token from it.
pub fn login_session_id(token_sha256: &[u8]) -> String {
    format!(
        "ls-{}",
        &salsa_ipc::hex(&Sha256::digest(token_sha256))[..16]
    )
}

/// Why a login session ended, in its `login.ended` entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    /// Its person signed out.
    SignedOut,
    /// It reached its `expires_at`: found by a request, or by the edge's sweep.
    Expired,
    /// The browser signed in again: the new session replaced it.
    Replaced,
    /// An admin turned its person off.
    TurnedOff,
    /// An admin removed its person.
    Removed,
}

impl Ended {
    fn as_str(self) -> &'static str {
        match self {
            Self::SignedOut => "signed_out",
            Self::Expired => "expired",
            Self::Replaced => "replaced",
            Self::TurnedOff => "turned_off",
            Self::Removed => "removed",
        }
    }
}

/// A login session's row, as its end audits it.
struct Row {
    token_sha256: Vec<u8>,
    user_id: String,
    method: String,
    address: Option<String>,
}

/// A login session's row with its address, each column named `l.` (the row) or `a.` (its address).
const ROW: &str = "SELECT l.token_sha256, l.user_id, l.method, a.address FROM login_sessions l \
                   LEFT JOIN login_session_addresses a ON a.token_sha256 = l.token_sha256";

fn row(r: &crate::db::Row<'_>) -> crate::db::Result<Row> {
    Ok(Row {
        token_sha256: r.get(0)?,
        user_id: r.get(1)?,
        method: r.get(2)?,
        address: r.get(3)?,
    })
}

/// Deletes each of `rows` and audits its end, `why`, by `actor` (its own person when `None`), on
/// `conn`, which is inside a write transaction.
fn end(
    conn: &crate::db::Connection,
    rows: &[Row],
    why: Ended,
    actor: Option<&str>,
    now: i64,
) -> Result<()> {
    for r in rows {
        conn.execute(
            "DELETE FROM login_sessions WHERE token_sha256 = ?1",
            params![r.token_sha256],
        )?;
        let event = Event::LoginEnded {
            reason: why.as_str(),
            method: r.method.clone(),
            address: r.address.clone(),
            owner: actor.map(|_| r.user_id.clone()),
        };
        let subject = login_session_id(&r.token_sha256);
        audit::append(conn, actor.unwrap_or(&r.user_id), &subject, &event, now)?;
    }
    Ok(())
}

/// The rows `sql` (after [`ROW`]) finds with `args`.
fn rows(conn: &crate::db::Connection, sql: &str, args: impl crate::db::Params) -> Result<Vec<Row>> {
    Ok(conn
        .prepare(&format!("{ROW} {sql}"))?
        .query_map(args, row)?
        .collect::<crate::db::Result<_>>()?)
}

/// Ends every login session of `user_id`, audited as `turned_off` by `actor`
/// (an admin turned them off), on `conn`, inside the admin's write transaction.
pub(crate) fn end_turned_off(
    conn: &crate::db::Connection,
    user_id: &str,
    actor: &str,
    now: i64,
) -> Result<()> {
    let found = rows(conn, "WHERE l.user_id = ?1", params![user_id])?;
    end(conn, &found, Ended::TurnedOff, Some(actor), now)
}

/// Ends every login session of `user_id`, audited as `removed` by `actor` (admin roles: an admin
/// removed them), on `conn`, inside the admin's write transaction.
pub(crate) fn end_removed(
    conn: &crate::db::Connection,
    user_id: &str,
    actor: &str,
    now: i64,
) -> Result<()> {
    let found = rows(conn, "WHERE l.user_id = ?1", params![user_id])?;
    end(conn, &found, Ended::Removed, Some(actor), now)
}

impl Store {
    /// A new session for `user_id`, made by `method`, from `now` for `ttl_s` seconds: its token.
    /// Not audited, and with no address: a test's. A person's is [`Self::sign_in`]'s.
    pub fn create_session(
        &mut self,
        user_id: &str,
        method: Method,
        ttl_s: i64,
        now: i64,
    ) -> Result<SessionToken> {
        insert(&self.conn, user_id, method, ttl_s, now, None)
    }

    /// The session whose cookie holds `token`, if it is valid at `now` and its user isn't turned
    /// off. An expired one is deleted, and its end audited (`expired`).
    pub fn session(&mut self, token: &str, now: i64) -> Result<Option<LoginSession>> {
        if token.len() != TOKEN_LEN {
            return Ok(None);
        }
        let hash = token_hash(token);
        let found = self
            .conn
            .prepare_cached(
                "SELECT user_id, method, created_at, expires_at FROM login_sessions l \
                 WHERE token_sha256 = ?1 AND NOT EXISTS \
                   (SELECT 1 FROM disabled_users d WHERE d.user_id = l.user_id)",
            )?
            .query_row(params![hash], |r| {
                Ok(LoginSession {
                    id: login_session_id(&hash),
                    user_id: r.get(0)?,
                    method: r.get(1)?,
                    created_at: r.get(2)?,
                    expires_at: r.get(3)?,
                })
            })
            .optional()?;
        match found {
            Some(s) if s.expires_at > now => Ok(Some(s)),
            Some(_) => {
                let tx = self
                    .conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)?;
                // Read again in the transaction: another request may have ended it meanwhile.
                let expired = rows(&tx, "WHERE l.token_sha256 = ?1", params![hash])?;
                end(&tx, &expired, Ended::Expired, None, now)?;
                tx.commit()?;
                Ok(None)
            }
            None => Ok(None),
        }
    }

    /// Signs out the session whose cookie holds `token`: deletes it and audits its end
    /// (`signed_out`). Whether there was one.
    pub fn sign_out(&mut self, token: &str, now: i64) -> Result<bool> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let found = rows(&tx, "WHERE l.token_sha256 = ?1", params![token_hash(token)])?;
        end(&tx, &found, Ended::SignedOut, None, now)?;
        tx.commit()?;
        Ok(!found.is_empty())
    }

    /// Which of `ids` (login sessions' ids, [`login_session_id`]) name a session that is still
    /// valid at `now`: its row is there, unexpired, and its person isn't turned off. The edge
    /// detaches the SWP connections whose sign-in is gone (a sign-out, an expiry, a new sign-in
    /// that replaced it, its person turned off). It reads every valid row, one per signed-in
    /// browser, since the id is a hash of the row's key.
    pub fn live_logins(
        &mut self,
        ids: &std::collections::HashSet<String>,
        now: i64,
    ) -> Result<std::collections::HashSet<String>> {
        if ids.is_empty() {
            return Ok(Default::default());
        }
        let hashes: Vec<Vec<u8>> = self
            .conn
            .prepare_cached(
                "SELECT token_sha256 FROM login_sessions l WHERE expires_at > ?1 AND NOT EXISTS \
                 (SELECT 1 FROM disabled_users d WHERE d.user_id = l.user_id)",
            )?
            .query_map(params![now], |r| r.get(0))?
            .collect::<crate::db::Result<_>>()?;
        let live = hashes
            .iter()
            .map(|hash| login_session_id(hash))
            .filter(|id| ids.contains(id))
            .collect();
        Ok(live)
    }

    /// Deletes every session expired at `now`, each one's end audited (`expired`): how many.
    pub fn purge_expired_sessions(&mut self, now: i64) -> Result<usize> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let expired = rows(&tx, "WHERE l.expires_at <= ?1", params![now])?;
        end(&tx, &expired, Ended::Expired, None, now)?;
        tx.commit()?;
        Ok(expired.len())
    }

    /// A sign-in's session (audited as `login.signed_in`, with the
    /// `address` the request came from): ends the session `presented` names, if any
    /// (`replaced`), then makes a new one, in one transaction.
    pub fn sign_in(
        &mut self,
        presented: Option<&str>,
        user_id: &str,
        method: Method,
        ttl_s: i64,
        now: i64,
        address: &str,
    ) -> Result<SessionToken> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(old) = presented {
            let found = rows(&tx, "WHERE l.token_sha256 = ?1", params![token_hash(old)])?;
            end(&tx, &found, Ended::Replaced, None, now)?;
        }
        let token = insert(&tx, user_id, method, ttl_s, now, Some(address))?;
        let event = Event::LoginSignedIn {
            method: method.as_str(),
            address: address.to_owned(),
        };
        let subject = login_session_id(&token_hash(token.expose()));
        audit::append(&tx, user_id, &subject, &event, now)?;
        tx.commit()?;
        Ok(token)
    }
}

/// Inserts a new session's row on `conn`: its token.
fn insert(
    conn: &crate::db::Connection,
    user_id: &str,
    method: Method,
    ttl_s: i64,
    now: i64,
    address: Option<&str>,
) -> Result<SessionToken> {
    let token = SessionToken::generate();
    let hash = token_hash(token.expose());
    conn.execute(
        "INSERT INTO login_sessions (token_sha256, user_id, method, created_at, expires_at) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![hash, user_id, method.as_str(), now, now + ttl_s],
    )?;
    if let Some(address) = address {
        conn.execute(
            "INSERT INTO login_session_addresses (token_sha256, address) VALUES (?1, ?2)",
            params![hash, address],
        )?;
    }
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::users::Identity;

    fn alice(store: &mut Store) -> String {
        store
            .upsert_user(
                &Identity {
                    issuer: "https://idp.example".into(),
                    subject: "a".into(),
                    email: Some("alice@example.test".into()),
                    email_verified: true,
                    name: None,
                },
                1,
            )
            .unwrap()
    }

    fn rows(store: &Store) -> Vec<Vec<u8>> {
        store
            .conn
            .prepare("SELECT token_sha256 FROM login_sessions ORDER BY created_at")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<crate::db::Result<_>>()
            .unwrap()
    }

    #[test]
    fn login_sessions_are_hashed_and_expire() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let user = alice(&mut store);

        // The store holds SHA-256 of the token only.
        let token = store
            .create_session(&user, Method::Oidc, 600, 1000)
            .unwrap();
        let t = token.expose().to_owned();
        assert_eq!(t.len(), 43);
        assert!(
            t.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        let hash: Vec<u8> = Sha256::digest(t.as_bytes()).to_vec();
        assert_eq!(rows(&store), [hash]);
        drop(store);
        for f in std::fs::read_dir(dir.path()).unwrap() {
            let bytes = std::fs::read(f.unwrap().path()).unwrap();
            assert!(
                !bytes.windows(t.len()).any(|w| w == t.as_bytes()),
                "a file holds the token"
            );
        }
        let mut store = Store::open(dir.path()).unwrap();

        // Valid until expires_at, not at it; an expired session is refused and deleted.
        let s = store.session(&t, 1599).unwrap().unwrap();
        assert_eq!(
            (
                s.user_id.as_str(),
                s.method.as_str(),
                s.created_at,
                s.expires_at
            ),
            (user.as_str(), "oidc", 1000, 1600)
        );
        assert!(store.session(&t, 1600).unwrap().is_none());
        assert!(rows(&store).is_empty(), "the expired row is deleted");
        assert!(store.session(&t, 1000).unwrap().is_none());

        // Values that aren't tokens match nothing.
        assert!(store.session("", 0).unwrap().is_none());
        assert!(store.session(&"x".repeat(43), 0).unwrap().is_none());

        // Signing out deletes it.
        let token = store
            .create_session(&user, Method::Oidc, 600, 2000)
            .unwrap();
        assert!(store.session(token.expose(), 2001).unwrap().is_some());
        assert!(store.sign_out(token.expose(), 2002).unwrap());
        assert!(store.session(token.expose(), 2001).unwrap().is_none());
        assert!(!store.sign_out(token.expose(), 2003).unwrap());

        // Each sign-in makes a new token, and deletes a presented one.
        let first = store
            .sign_in(None, &user, Method::Oidc, 600, 3000, "192.0.2.1")
            .unwrap();
        let second = store
            .sign_in(
                Some(first.expose()),
                &user,
                Method::Passkey,
                600,
                3001,
                "192.0.2.1",
            )
            .unwrap();
        assert_ne!(first.expose(), second.expose());
        assert!(store.session(first.expose(), 3002).unwrap().is_none());
        assert!(store.session(second.expose(), 3002).unwrap().is_some());
        assert_eq!(rows(&store).len(), 1);

        // Expired rows go at startup's purge.
        store
            .create_session(&user, Method::Oidc, 300, 4000)
            .unwrap();
        assert_eq!(store.purge_expired_sessions(4300).unwrap(), 2);
        assert!(rows(&store).is_empty());
    }

    /// A sign-in, and each way a login session ends, is one entry in
    /// the same transaction, the session's id its subject, with its person, method and address.
    #[test]
    fn sign_ins_and_their_ends_are_audited() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let user = alice(&mut store);
        let entries = |store: &Store| -> Vec<(String, String, String, serde_json::Value)> {
            store
                .audit_entries(100)
                .unwrap()
                .into_iter()
                .map(|e| (e.actor, e.action, e.subject, e.detail))
                .collect()
        };
        let id = |token: &SessionToken| login_session_id(&token_hash(token.expose()));

        let first = store
            .sign_in(None, &user, Method::Passkey, 600, 1000, "192.0.2.7")
            .unwrap();
        let second = store
            .sign_in(
                Some(first.expose()),
                &user,
                Method::Oidc,
                600,
                1001,
                "2001:db8::1",
            )
            .unwrap();
        assert!(store.sign_out(second.expose(), 1002).unwrap());
        let third = store
            .sign_in(None, &user, Method::Oidc, 300, 1003, "192.0.2.8")
            .unwrap();
        // Found expired by a request.
        assert!(store.session(third.expose(), 1303).unwrap().is_none());
        let fourth = store
            .sign_in(None, &user, Method::Passkey, 300, 1400, "192.0.2.9")
            .unwrap();
        // Found expired by the sweep; a test's session has no address.
        let made = store
            .create_session(&user, Method::Oidc, 300, 1400)
            .unwrap();
        assert_eq!(store.purge_expired_sessions(1800).unwrap(), 2);
        assert!(store.audit_verify().unwrap().is_ok(), "the chain holds");

        let signed_in = |token, method: &str, address: &str| {
            (
                user.clone(),
                "login.signed_in".to_owned(),
                id(token),
                serde_json::json!({"method": method, "address": address}),
            )
        };
        let ended = |token, reason: &str, method: &str, address: Option<&str>| {
            (
                user.clone(),
                "login.ended".to_owned(),
                id(token),
                serde_json::json!({"reason": reason, "method": method, "address": address}),
            )
        };
        let mut want = vec![
            signed_in(&first, "passkey", "192.0.2.7"),
            ended(&first, "replaced", "passkey", Some("192.0.2.7")),
            signed_in(&second, "oidc", "2001:db8::1"),
            ended(&second, "signed_out", "oidc", Some("2001:db8::1")),
            signed_in(&third, "oidc", "192.0.2.8"),
            ended(&third, "expired", "oidc", Some("192.0.2.8")),
            signed_in(&fourth, "passkey", "192.0.2.9"),
        ];
        let mut got = entries(&store);
        // The sweep's two, in either order.
        let swept: Vec<_> = got.split_off(want.len());
        assert_eq!(got, want);
        want = vec![
            ended(&fourth, "expired", "passkey", Some("192.0.2.9")),
            ended(&made, "expired", "oidc", None),
        ];
        assert_eq!(swept.len(), 2);
        for w in &want {
            assert!(swept.contains(w), "{w:?} in {swept:?}");
        }
        // A sign-out of no session audits nothing.
        assert!(!store.sign_out(second.expose(), 1900).unwrap());
        assert_eq!(entries(&store).len(), 9);
    }

    /// The ids a session is known by, and which are
    /// still valid: signed out, expired or replaced, an id is gone; another browser's stays.
    #[test]
    fn live_logins_are_the_valid_sessions_by_id() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let user = alice(&mut store);
        let id = |token: &SessionToken| login_session_id(&token_hash(token.expose()));
        let one = store
            .sign_in(None, &user, Method::Oidc, 600, 1000, "192.0.2.1")
            .unwrap();
        let two = store
            .sign_in(None, &user, Method::Oidc, 600, 1000, "192.0.2.2")
            .unwrap();
        let short = store
            .sign_in(None, &user, Method::Oidc, 300, 1000, "192.0.2.3")
            .unwrap();
        assert_eq!(
            store.session(one.expose(), 1001).unwrap().unwrap().id,
            id(&one),
            "a lookup names its session"
        );
        let all: std::collections::HashSet<String> = [&one, &two, &short]
            .into_iter()
            .map(id)
            .chain(["ls-0000000000000000".to_owned()])
            .collect();
        let live = |store: &mut Store, now| {
            let mut v: Vec<String> = store.live_logins(&all, now).unwrap().into_iter().collect();
            v.sort();
            v
        };
        let sorted = |mut v: Vec<String>| {
            v.sort();
            v
        };
        assert_eq!(
            live(&mut store, 1001),
            sorted(vec![id(&one), id(&two), id(&short)])
        );
        // Expired, before any sweep deleted its row.
        assert_eq!(live(&mut store, 1300), sorted(vec![id(&one), id(&two)]));
        assert!(store.sign_out(one.expose(), 1301).unwrap());
        assert_eq!(live(&mut store, 1302), vec![id(&two)]);
        let three = store
            .sign_in(
                Some(two.expose()),
                &user,
                Method::Oidc,
                600,
                1303,
                "192.0.2.2",
            )
            .unwrap();
        assert!(
            live(&mut store, 1304).is_empty(),
            "a new sign-in replaced it"
        );
        assert!(
            store
                .live_logins(&Default::default(), 1304)
                .unwrap()
                .is_empty()
        );
        let mut with_three = all.clone();
        with_three.insert(id(&three));
        assert_eq!(
            store.live_logins(&with_three, 1304).unwrap(),
            [id(&three)].into_iter().collect()
        );
    }
}
