//! A ring of Ed25519 signing keys for PASETO v4.public tokens that live only in this process:
//! tickets' and access tokens'. A new key replaces the current
//! one every rotation period; the key it replaced keeps verifying for an overlap (the life of the
//! tokens it signed), then is dropped. The private keys are never written, logged or sent.
//!
//! Their public halves are published ([`Shared::publish_key`]) with this edge's
//! id, before the key signs anything and until its last token ends, so that every node of a
//! cluster verifies what any node signed: a token that no key of this node verifies is tried
//! against the other nodes' keys, read again from the store when none of those kept verifies it.
//! [`KeyRing::verify`] says whose key it was, which a token's audience must name.

use std::sync::{Arc, Mutex, MutexGuard};

use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};

use crate::oidc::Clock;
use crate::shared::Shared;
use crate::ticket::paseto;

/// Why a token didn't verify.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unverified {
    /// Not `v4.public.` with a message and a 64-byte signature and no footer, or too long.
    Malformed,
    /// No key of this node's or another's signed it.
    Signature,
    /// No key this node holds signed it, and the store, away or busy
    /// ([`crate::store::is_passing`]), couldn't say whether another node's did: the same token
    /// may verify a moment later.
    StoreAway,
}

pub(crate) struct Keys {
    pub(crate) current: Arc<Ed25519KeyPair>,
    pub(crate) born: i64,
    /// The key before the last rotation, its public half only, and when it was replaced.
    pub(crate) previous: Option<([u8; 32], i64)>,
}

fn new_key() -> Arc<Ed25519KeyPair> {
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
        .expect("the OS random number generator works");
    Arc::new(Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("a key ring just made parses"))
}

pub(crate) fn public(key: &Ed25519KeyPair) -> [u8; 32] {
    key.public_key()
        .as_ref()
        .try_into()
        .expect("an Ed25519 public key is 32 bytes")
}

/// The keys. No `Debug`: it holds the signing key.
pub struct KeyRing {
    /// What the keys sign, for the log and the store: `ticket`, `access`.
    what: &'static str,
    /// This edge's id: whose keys these are.
    owner: String,
    rotation_s: i64,
    overlap_s: i64,
    clock: Arc<dyn Clock>,
    keys: Mutex<Keys>,
    shared: Arc<dyn Shared>,
    /// The other nodes' keys, as last read: each with its owner.
    others: Mutex<Vec<([u8; 32], String)>>,
}

impl KeyRing {
    /// A new key of `owner`'s (an edge id), published to `shared`, replaced every `rotation_s`;
    /// a replaced key verifies for `overlap_s` more.
    pub fn new(
        shared: Arc<dyn Shared>,
        owner: &str,
        clock: Arc<dyn Clock>,
        what: &'static str,
        rotation_s: i64,
        overlap_s: i64,
    ) -> Self {
        let born = clock.now();
        let ring = Self {
            what,
            owner: owner.to_owned(),
            rotation_s,
            overlap_s,
            clock,
            keys: Mutex::new(Keys {
                current: new_key(),
                born,
                previous: None,
            }),
            shared,
            others: Mutex::default(),
        };
        let current = public(&ring.keys.lock().expect("a new lock").current);
        ring.publish(&current, born);
        ring
    }

    /// Publishes the key born at `born`: it verifies for a period and the overlap after it.
    fn publish(&self, key: &[u8; 32], born: i64) {
        let ends_at = born + self.rotation_s + self.overlap_s;
        if let Err(e) = self
            .shared
            .publish_key(self.what, key, &self.owner, ends_at)
        {
            tracing::error!(what = self.what, error = %format!("{e:#}"), "a signing key wasn't published: other nodes refuse its tokens");
        }
    }

    /// The keys, rotated first when a period has passed. The previous key is kept for the
    /// overlap after its rotation, then dropped.
    pub(crate) fn keys(&self) -> MutexGuard<'_, Keys> {
        let now = self.clock.now();
        let mut keys = self.keys.lock().unwrap_or_else(|e| e.into_inner());
        if now >= keys.born + self.rotation_s {
            let replaced = keys.born + self.rotation_s;
            let periods = (now - keys.born) / self.rotation_s;
            let old = public(&keys.current);
            keys.previous = Some((old, replaced));
            keys.current = new_key();
            keys.born += periods * self.rotation_s;
            self.publish(&public(&keys.current), keys.born);
            tracing::info!("{} key rotated", self.what);
        }
        if keys
            .previous
            .is_some_and(|(_, replaced)| now >= replaced + self.overlap_s)
        {
            keys.previous = None;
        }
        keys
    }

    /// Rotates the key when it is due, and drops the previous one when its overlap is over.
    pub fn tidy(&self) {
        drop(self.keys());
    }

    /// Signs `message` with the current key, with no footer. The key is cloned out, so the lock
    /// isn't held while it signs.
    pub fn sign(&self, message: &[u8], implicit: &[u8]) -> String {
        let key = Arc::clone(&self.keys().current);
        paseto::sign(&key, message, b"", implicit)
    }

    /// The message of `token`, if it is at most `max_len` bytes, has no footer, and a key of
    /// this ring's or another node's signed it with `implicit`: with whose key it was.
    pub fn verify(
        &self,
        token: &str,
        max_len: usize,
        implicit: &[u8],
    ) -> Result<(Vec<u8>, String), Unverified> {
        let parsed = (token.len() <= max_len)
            .then(|| paseto::parse(token))
            .flatten()
            .filter(|parsed| parsed.footer().is_empty())
            .ok_or(Unverified::Malformed)?;
        // The public keys are copied out, so the lock isn't held while they verify.
        let (current, previous) = {
            let keys = self.keys();
            (public(&keys.current), keys.previous.map(|(key, _)| key))
        };
        let signed = |keys: &[([u8; 32], String)]| {
            keys.iter().find_map(|(key, owner)| {
                parsed
                    .verify(key, implicit)
                    .map(|message| (message.to_vec(), owner.clone()))
            })
        };
        let mine: Vec<_> = std::iter::once(current)
            .chain(previous)
            .map(|key| (key, self.owner.clone()))
            .collect();
        if let Some(found) = signed(&mine) {
            return Ok(found);
        }
        let kept = self
            .others
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(found) = signed(&kept) {
            return Ok(found);
        }
        // Another node's new key, or one this node never read: the store's keys now.
        let now = self.clock.now();
        let others: Vec<_> = match self.shared.keys(self.what, now) {
            Ok(keys) => keys
                .into_iter()
                .filter(|(key, _)| !mine.iter().any(|(m, _)| m == key))
                .collect(),
            Err(e) => {
                tracing::warn!(what = self.what, error = %format!("{e:#}"), "the other nodes' keys weren't read");
                return Err(if crate::store::is_passing(&e) {
                    Unverified::StoreAway
                } else {
                    Unverified::Signature
                });
            }
        };
        let found = signed(&others);
        *self.others.lock().unwrap_or_else(|e| e.into_inner()) = others;
        found.ok_or(Unverified::Signature)
    }

    /// This ring's owner: the edge id its tokens name as their audience.
    pub fn owner(&self) -> &str {
        &self.owner
    }
}
