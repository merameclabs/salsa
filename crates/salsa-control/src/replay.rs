//! A replay set: what was used once, each entry kept until the first second it would be refused
//! by its own time check anyway. Tickets' `jti`s, and client assertions and DPoP proofs.
//! No caps: only a holder of a key or a token adds to one, and the edge's tidy tick
//! forgets what has passed.
//!
//! The set is the cluster's ([`Shared`]): what one node saw used, every node
//! refuses. A store that can't say is a refusal, with that reason ([`Unrecorded`]), never a
//! replay's: an agent told its proof was used before may start over when it should only wait.

use std::sync::Arc;

use crate::shared::Shared;

/// Two names as one key: `a`, a NUL byte, `b`. `a` (a thumbprint, a client's id) holds no NUL,
/// so the first NUL is the seam whatever `b` holds.
pub(crate) fn pair(a: &str, b: &str) -> Vec<u8> {
    [a.as_bytes(), b"\0", b.as_bytes()].concat()
}

/// Why a use couldn't be recorded: the store is away (its Postgres stopped or can't be reached,
/// [`crate::store::is_away`]) or was busy for longer than a call waits
/// ([`crate::store::is_busy`]), when the same use may pass a moment later; or it failed
/// otherwise. Either way the use isn't let through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unrecorded {
    Away,
    Failed,
}

pub(crate) struct ReplaySet {
    shared: Arc<dyn Shared>,
    /// What it holds, in the store: `jti`, `dpop`, `assertion`.
    kind: &'static str,
}

impl ReplaySet {
    pub(crate) fn new(shared: Arc<dyn Shared>, kind: &'static str) -> Self {
        Self { shared, kind }
    }

    /// Marks `key` used, kept while the clock is before `until`: false when it already was, and
    /// [`Unrecorded`] when the store can't say.
    pub(crate) fn first_use(&self, key: &[u8], until: i64) -> Result<bool, Unrecorded> {
        self.shared
            .first_use(self.kind, key, until)
            .map_err(|e| {
                if crate::store::is_passing(&e) {
                    tracing::warn!(kind = self.kind, error = %format!("{e:#}"), "a use couldn't be recorded, the store is busy or away: refused");
                    Unrecorded::Away
                } else {
                    tracing::error!(kind = self.kind, error = %format!("{e:#}"), "a use couldn't be recorded: refused");
                    Unrecorded::Failed
                }
            })
    }

    /// Forgets the entries whose `until` has come.
    pub(crate) fn tidy(&self, now: i64) {
        if let Err(e) = self.shared.tidy(now) {
            tracing::warn!(error = %format!("{e:#}"), "the shared sign-in state wasn't tidied");
        }
    }

    /// How many entries are kept: for tests.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.shared.spent(self.kind).unwrap()
    }
}
