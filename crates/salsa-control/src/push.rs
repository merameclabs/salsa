//! A person's push subscriptions: one row per browser that turned notifications
//! on in Preferences, in the store's `push_subscriptions` table.
//!
//! - **Its id** is `ps-` and the first 24 hex digits of the SHA-256 of its endpoint ([`id_of`]),
//!   so a browser that knows its own subscription knows its id, and one endpoint is one row.
//! - **Its endpoint** is a capability URL: whoever holds it can send to the browser (through the
//!   push service, which needs the push key's signature). It is never answered whole by the API
//!   nor logged: its origin alone.
//! - **Its keys** are the browser's: `p256dh`, an uncompressed P-256 point (65 bytes), and
//!   `auth`, 16 bytes (RFC 8291).
//! - **A browser's new owner:** writing an endpoint another principal holds moves it (the
//!   browser signed in as someone else). A principal keeps at most [`MAX_PER_PRINCIPAL`]: the
//!   oldest goes.

use crate::db::{OptionalExtension, params};
use anyhow::Result;
use sha2::{Digest, Sha256};

use crate::store::Store;

/// The most subscriptions one principal keeps.
pub const MAX_PER_PRINCIPAL: usize = 10;
/// The longest endpoint, in bytes.
pub const MAX_ENDPOINT: usize = 2048;
/// The longest user agent kept, in characters.
pub const MAX_USER_AGENT: usize = 256;

/// One browser's push subscription.
#[derive(Clone, PartialEq, Eq)]
pub struct Subscription {
    pub id: String,
    pub principal: String,
    pub endpoint: String,
    pub p256dh: Vec<u8>,
    pub auth: Vec<u8>,
    /// The browser's `User-Agent` when it subscribed, for the person to tell their browsers apart.
    pub user_agent: String,
    pub created_at: i64,
}

/// The endpoint is a capability: `Debug` shows its origin alone.
impl std::fmt::Debug for Subscription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Subscription")
            .field("id", &self.id)
            .field("principal", &self.principal)
            .field("origin", &origin_of(&self.endpoint))
            .field("created_at", &self.created_at)
            .finish_non_exhaustive()
    }
}

/// A subscription's id: `ps-` and the first 24 hex digits of its endpoint's SHA-256.
pub fn id_of(endpoint: &str) -> String {
    let digest = Sha256::digest(endpoint.as_bytes());
    format!("ps-{}", &salsa_ipc::hex(&digest)[..24])
}

/// Whether `id` is a subscription's id's shape.
pub fn is_id(id: &str) -> bool {
    id.strip_prefix("ps-").is_some_and(|hex| {
        hex.len() == 24
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// An endpoint's `scheme://authority`, for logs: never its path, which is the capability.
pub fn origin_of(endpoint: &str) -> String {
    let after = endpoint.find("://").map_or(0, |i| i + 3);
    let end = endpoint[after..]
        .find(['/', '?', '#'])
        .map_or(endpoint.len(), |i| after + i);
    endpoint[..end].to_owned()
}

/// Checks a subscription's keys: `p256dh` an uncompressed P-256 point, `auth` 16 bytes.
pub fn check_keys(p256dh: &[u8], auth: &[u8]) -> Result<(), (&'static str, &'static str)> {
    if p256dh.len() != 65 || p256dh[0] != 4 {
        return Err((
            "p256dh",
            "must be an uncompressed P-256 point: 65 bytes, base64url",
        ));
    }
    if auth.len() != 16 {
        return Err(("auth", "must be 16 bytes, base64url"));
    }
    Ok(())
}

fn row(r: &crate::db::Row<'_>) -> crate::db::Result<Subscription> {
    Ok(Subscription {
        id: r.get(0)?,
        principal: r.get(1)?,
        endpoint: r.get(2)?,
        p256dh: r.get(3)?,
        auth: r.get(4)?,
        user_agent: r.get(5)?,
        created_at: r.get(6)?,
    })
}

const COLUMNS: &str = "id, principal, endpoint, p256dh, auth, user_agent, created_at";

impl Store {
    /// Writes `sub` (its id [`id_of`] its endpoint), replacing a row of that endpoint whoever's
    /// it was, then removes the principal's oldest beyond [`MAX_PER_PRINCIPAL`]: whether the
    /// principal didn't hold the endpoint before. In one transaction.
    pub fn put_push_subscription(&mut self, sub: &Subscription) -> Result<bool> {
        let tx = self.conn.transaction()?;
        let before: Option<String> = tx
            .query_row(
                "SELECT principal FROM push_subscriptions WHERE id = ?1",
                [&sub.id],
                |r| r.get(0),
            )
            .optional()?;
        tx.execute(
            "INSERT INTO push_subscriptions (id, principal, endpoint, p256dh, auth, user_agent, \
               created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
             ON CONFLICT (id) DO UPDATE SET principal = ?2, endpoint = ?3, p256dh = ?4, \
               auth = ?5, user_agent = ?6, created_at = ?7",
            params![
                sub.id,
                sub.principal,
                sub.endpoint,
                sub.p256dh,
                sub.auth,
                sub.user_agent,
                sub.created_at
            ],
        )?;
        tx.execute(
            "DELETE FROM push_subscriptions WHERE principal = ?1 AND id NOT IN (SELECT id FROM \
               push_subscriptions WHERE principal = ?1 ORDER BY created_at DESC, rowid DESC \
               LIMIT ?2)",
            params![sub.principal, MAX_PER_PRINCIPAL as i64],
        )?;
        tx.commit()?;
        Ok(before.as_deref() != Some(sub.principal.as_str()))
    }

    /// `principal`'s subscriptions, newest first.
    pub fn push_subscriptions(&self, principal: &str) -> Result<Vec<Subscription>> {
        Ok(self
            .conn
            .prepare(&format!(
                "SELECT {COLUMNS} FROM push_subscriptions WHERE principal = ?1 \
                 ORDER BY created_at DESC, rowid DESC"
            ))?
            .query_map([principal], row)?
            .collect::<crate::db::Result<_>>()?)
    }

    /// Removes `principal`'s subscription `id`: whether there was one.
    pub fn remove_push_subscription(&mut self, principal: &str, id: &str) -> Result<bool> {
        Ok(self.conn.execute(
            "DELETE FROM push_subscriptions WHERE principal = ?1 AND id = ?2",
            params![principal, id],
        )? == 1)
    }

    /// Removes the subscription `id`, if its endpoint is still `endpoint`: the push service said
    /// it is gone (404 or 410).
    pub fn forget_push_subscription(&mut self, id: &str, endpoint: &str) -> Result<bool> {
        Ok(self.conn.execute(
            "DELETE FROM push_subscriptions WHERE id = ?1 AND endpoint = ?2",
            params![id, endpoint],
        )? == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub(principal: &str, endpoint: &str, at: i64) -> Subscription {
        Subscription {
            id: id_of(endpoint),
            principal: principal.into(),
            endpoint: endpoint.into(),
            p256dh: [&[4u8][..], &[7; 64]].concat(),
            auth: vec![1; 16],
            user_agent: "Firefox".into(),
            created_at: at,
        }
    }

    #[test]
    fn ids_origins_and_keys() {
        let id = id_of("https://push.example/a");
        assert!(is_id(&id), "{id}");
        assert_eq!(id.len(), 27);
        assert_ne!(id, id_of("https://push.example/b"));
        assert!(!is_id("ps-XYZ") && !is_id("ps-") && !is_id(&format!("{id}0")));
        assert_eq!(
            origin_of("https://fcm.googleapis.com/fcm/send/abc?x#y"),
            "https://fcm.googleapis.com"
        );
        assert_eq!(
            origin_of("http://127.0.0.1:9/wpush/x"),
            "http://127.0.0.1:9"
        );
        assert_eq!(origin_of("https://h.test"), "https://h.test");
        let s = sub("u-1", "https://push.example/secret-path", 1);
        assert!(!format!("{s:?}").contains("secret-path"));
        assert!(check_keys(&s.p256dh, &s.auth).is_ok());
        assert_eq!(check_keys(&[4; 64], &s.auth).unwrap_err().0, "p256dh");
        assert_eq!(check_keys(&[3; 65], &s.auth).unwrap_err().0, "p256dh");
        assert_eq!(check_keys(&s.p256dh, &[0; 15]).unwrap_err().0, "auth");
    }

    #[test]
    fn a_principal_s_subscriptions_are_kept_moved_and_capped() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        assert!(
            store
                .put_push_subscription(&sub("u-1", "https://p/1", 1))
                .unwrap()
        );
        // The same browser again: not new.
        assert!(
            !store
                .put_push_subscription(&sub("u-1", "https://p/1", 2))
                .unwrap()
        );
        assert!(
            store
                .put_push_subscription(&sub("u-1", "https://p/2", 3))
                .unwrap()
        );
        let listed = store.push_subscriptions("u-1").unwrap();
        assert_eq!(
            listed
                .iter()
                .map(|s| s.endpoint.as_str())
                .collect::<Vec<_>>(),
            ["https://p/2", "https://p/1"]
        );
        // Another person signs in on browser 1: it is theirs now.
        assert!(
            store
                .put_push_subscription(&sub("u-2", "https://p/1", 4))
                .unwrap()
        );
        assert_eq!(store.push_subscriptions("u-1").unwrap().len(), 1);
        assert_eq!(store.push_subscriptions("u-2").unwrap().len(), 1);
        // Removal is the principal's own.
        let id = id_of("https://p/1");
        assert!(!store.remove_push_subscription("u-1", &id).unwrap());
        assert!(store.remove_push_subscription("u-2", &id).unwrap());
        // A gone endpoint is forgotten only while it is still that endpoint's row.
        let two = id_of("https://p/2");
        assert!(
            !store
                .forget_push_subscription(&two, "https://p/other")
                .unwrap()
        );
        assert!(store.forget_push_subscription(&two, "https://p/2").unwrap());
        // At most MAX_PER_PRINCIPAL: the oldest go.
        for i in 0..MAX_PER_PRINCIPAL + 2 {
            store
                .put_push_subscription(&sub("u-3", &format!("https://p/c{i}"), 10 + i as i64))
                .unwrap();
        }
        let kept = store.push_subscriptions("u-3").unwrap();
        assert_eq!(kept.len(), MAX_PER_PRINCIPAL);
        assert_eq!(kept.last().unwrap().endpoint, "https://p/c2");
    }
}
