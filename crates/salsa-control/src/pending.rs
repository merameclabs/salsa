//! Sign-ins in progress (OIDC flows, passkey ceremonies), launch codes, and the authorization
//! server's requests and codes: held for a TTL, keyed by the SHA-256 of a 43-character
//! random id, up to a cap. When the cap is reached, expired entries are swept before a new one is
//! refused. An entry is taken out once, live or expired.
//!
//! They are held where every node of a cluster finds them ([`Shared`]): a flow
//! one node began, another finishes. The store sees the id's SHA-256 alone, and the entry as
//! JSON. Of two nodes that take one entry at once, one has it.

use std::sync::Arc;

use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::oidc::{Clock, random_b64};
use crate::shared::{Memory, Shared};

/// The cap is reached, with every entry live (or the store can't hold another).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooMany;

/// Live entries of `T`, by the SHA-256 of their id.
pub struct Pending<T> {
    shared: Arc<dyn Shared>,
    /// What it holds, in the store: `launch`, `oidc`, `passkey`…
    kind: &'static str,
    clock: Arc<dyn Clock>,
    ttl_s: i64,
    max: usize,
    _of: std::marker::PhantomData<fn() -> T>,
}

/// The SHA-256 of an id: how a held secret is looked up without keeping it.
pub(crate) fn key(id: &str) -> [u8; 32] {
    Sha256::digest(id.as_bytes()).into()
}

/// An entry as it was read, to change it only if no one changed it since
/// ([`Pending::replace`]).
pub struct Read<T> {
    pub value: T,
    raw: Vec<u8>,
}

impl<T: Serialize + DeserializeOwned> Pending<T> {
    /// Entries that live `ttl_s` seconds, at most `max` at once, in this process alone: for tests.
    pub fn new(clock: Arc<dyn Clock>, ttl_s: i64, max: usize) -> Self {
        Self::on(Arc::new(Memory::default()), "pending", clock, ttl_s, max)
    }

    /// Entries of `kind` in `shared`, that live `ttl_s` seconds, at most `max` at once.
    pub fn on(
        shared: Arc<dyn Shared>,
        kind: &'static str,
        clock: Arc<dyn Clock>,
        ttl_s: i64,
        max: usize,
    ) -> Self {
        Self {
            shared,
            kind,
            clock,
            ttl_s,
            max,
            _of: std::marker::PhantomData,
        }
    }

    fn failed(&self, what: &str, e: &anyhow::Error) {
        tracing::error!(kind = self.kind, error = %format!("{e:#}"), "a held sign-in couldn't be {what}");
    }

    /// Holds `value`: its id.
    pub fn insert(&self, value: T) -> Result<Zeroizing<String>, TooMany> {
        let now = self.clock.now();
        let id = random_b64();
        let body = serde_json::to_vec(&value).expect("a held entry serializes");
        match self
            .shared
            .hold(self.kind, &key(&id), &body, now, now + self.ttl_s, self.max)
        {
            Ok(true) => Ok(id),
            Ok(false) => Err(TooMany),
            Err(e) => {
                self.failed("held", &e);
                Err(TooMany)
            }
        }
    }

    /// Holds `value` as `id` (one the caller made) until `ends_at`, whatever the cap.
    pub fn put(&self, id: &str, value: &T, ends_at: i64) {
        let body = serde_json::to_vec(value).expect("a held entry serializes");
        let now = self.clock.now();
        if let Err(e) = self
            .shared
            .hold(self.kind, &key(id), &body, now, ends_at, usize::MAX)
        {
            self.failed("held", &e);
        }
    }

    /// Forgets what has ended, of every kind.
    pub fn tidy(&self) {
        if let Err(e) = self.shared.tidy(self.clock.now()) {
            self.failed("tidied", &e);
        }
    }

    /// The entry `key` names as the store has it: its value, its bytes and whether it is live.
    /// One that no longer reads is removed.
    fn peek(&self, key: &[u8; 32]) -> Option<(T, Vec<u8>, bool)> {
        let (raw, ends_at) = match self.shared.peek(self.kind, key) {
            Ok(found) => found?,
            Err(e) => {
                self.failed("read", &e);
                return None;
            }
        };
        let Ok(value) = serde_json::from_slice(&raw) else {
            let _ = self.shared.remove(self.kind, key);
            return None;
        };
        Some((value, raw, self.clock.now() < ends_at))
    }

    /// Takes the entry `id` names when `matches` says it is the caller's: it is removed then,
    /// live or expired, and returned if live. One that isn't the caller's stays.
    pub fn take_if(&self, id: &str, matches: impl FnOnce(&T) -> bool) -> Option<T> {
        let key = key(id);
        let (value, raw, live) = self.peek(&key)?;
        if !matches(&value) {
            return None;
        }
        match self.shared.swap(self.kind, &key, &raw, None) {
            Ok(true) => live.then_some(value),
            Ok(false) => None,
            Err(e) => {
                self.failed("taken", &e);
                None
            }
        }
    }

    /// Takes the entry `id` names, if it is live: it is removed either way.
    pub fn take(&self, id: &str) -> Option<T> {
        self.take_if(id, |_| true)
    }

    /// A copy of the entry `id` names, if it is live, left in place: an expired one is removed.
    pub fn get(&self, id: &str) -> Option<T> {
        self.read(id).map(|read| read.value)
    }

    /// [`Self::get`], kept to change it with [`Self::replace`].
    pub fn read(&self, id: &str) -> Option<Read<T>> {
        let key = key(id);
        let (value, raw, live) = self.peek(&key)?;
        if !live {
            let _ = self.shared.swap(self.kind, &key, &raw, None);
            return None;
        }
        Some(Read { value, raw })
    }

    /// Replaces the entry `id` names with `new` (`None`: removes it) if it is still as `read`
    /// found it: false when another request changed or took it first.
    pub fn replace(&self, id: &str, read: &Read<T>, new: Option<&T>) -> bool {
        let body = new.map(|new| serde_json::to_vec(new).expect("a held entry serializes"));
        match self
            .shared
            .swap(self.kind, &key(id), &read.raw, body.as_deref())
        {
            Ok(done) => done,
            Err(e) => {
                self.failed("changed", &e);
                false
            }
        }
    }

    /// Removes the entry `id` names, if there is one.
    pub fn remove(&self, id: &str) {
        if let Err(e) = self.shared.remove(self.kind, &key(id)) {
            self.failed("removed", &e);
        }
    }

    /// How many entries are live.
    pub fn len(&self) -> usize {
        self.shared
            .count(self.kind, self.clock.now())
            .unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
