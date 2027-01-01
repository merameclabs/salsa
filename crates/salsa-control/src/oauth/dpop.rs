//! DPoP proofs (RFC 9449 §4): a JWS signed by the client's key, with the key in its
//! header, over the request's method and URL, and at a resource over the access token too.
//!
//! The checks run in the table's order and the first failure is the reason. The replay set,
//! keyed by (thumbprint, `jti`), is checked and marked together, and only after every other check
//! passed; an entry is kept until its `iat` + 61 s, the first second its `iat` fails.

use std::sync::Arc;

use serde_json::Value;

use super::{ath, jti_in, jws, same_url};
use crate::oidc::Clock;
use crate::replay::{ReplaySet, Unrecorded};
use crate::ticket::Jwk;

/// How far a proof's `iat` may be from now, either way.
pub const DPOP_IAT_WINDOW_S: i64 = 60;

/// The `typ` of a proof's header.
pub const DPOP_TYP: &str = "dpop+jwt";

/// Why a proof was refused, in the order the checks run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Missing,
    Malformed,
    Header,
    Signature,
    Claims,
    Htm,
    Htu,
    Iat,
    Ath,
    Key,
    Replayed,
    /// Its use couldn't be recorded: the store is away. The same proof may pass once it is back.
    StoreAway,
    /// Its use couldn't be recorded: the store failed otherwise.
    Unrecorded,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Malformed => "malformed",
            Self::Header => "header",
            Self::Signature => "signature",
            Self::Claims => "claims",
            Self::Htm => "htm",
            Self::Htu => "htu",
            Self::Iat => "iat",
            Self::Ath => "ath",
            Self::Key => "key",
            Self::Replayed => "replayed",
            Self::StoreAway => "store_away",
            Self::Unrecorded => "unrecorded",
        }
    }
}

/// What the request is: its method and URL, and at a resource its access token (exactly as
/// sent) and the thumbprint it is bound to.
#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    pub method: &'a str,
    /// `https://` + the request's `Host` + its path.
    pub url: &'a str,
    pub token: Option<Bound<'a>>,
}

/// An access token at a resource, and its `cnf.jkt`. No `Debug`: it holds the token.
#[derive(Clone, Copy)]
pub struct Bound<'a> {
    pub token: &'a str,
    pub jkt: &'a str,
}

impl std::fmt::Debug for Bound<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bound")
            .field("jkt", &self.jkt)
            .finish_non_exhaustive()
    }
}

/// A proof that passed: its key and the key's thumbprint, and its `jti`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proven {
    pub jwk: Jwk,
    pub jkt: String,
    pub jti: String,
}

/// The proofs seen. No caps: only a holder of a registered key, or of a valid token, adds to it,
/// and entries go on the tidy tick once they expire.
pub struct Proofs {
    clock: Arc<dyn Clock>,
    /// (thumbprint, `jti`), until `iat` + 61: the first second its `iat` fails.
    seen: ReplaySet,
}

impl Proofs {
    /// In this process alone: for tests.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self::on(Arc::new(crate::shared::Memory::default()), clock)
    }

    /// Seen in `shared`: a replay at any node of the cluster is refused.
    pub fn on(shared: Arc<dyn crate::shared::Shared>, clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            seen: ReplaySet::new(shared, "dpop"),
        }
    }

    /// Checks the request's `DPoP` header values: every check in order, then the
    /// replay set.
    pub fn check(&self, values: &[&[u8]], request: &Request<'_>) -> Result<Proven, Reason> {
        // 1. Exactly one DPoP header.
        let [value] = values else {
            return Err(Reason::Missing);
        };
        // 2. A JWS with JSON header and payload.
        let proof = std::str::from_utf8(value)
            .ok()
            .and_then(jws::parse)
            .ok_or(Reason::Malformed)?;
        // 3. The header: typ, alg, a P-256 public JWK, no crit.
        let header = proof.header();
        let jwk = (header.get("typ").and_then(Value::as_str) == Some(DPOP_TYP)
            && proof.es256_without_crit())
        .then(|| header.get("jwk").and_then(Jwk::from_value))
        .flatten()
        .ok_or(Reason::Header)?;
        // 4. The signature, by the header's key.
        let claims = proof.verify(&jwk).ok_or(Reason::Signature)?;
        // 5. The members and their types.
        let text = |name: &str| claims.get(name).and_then(Value::as_str);
        let (Some(jti), Some(htm), Some(htu), Some(iat)) = (
            jti_in(claims),
            text("htm"),
            text("htu"),
            claims.get("iat").and_then(Value::as_i64),
        ) else {
            return Err(Reason::Claims);
        };
        let given_ath = match request.token {
            Some(_) => Some(text("ath").ok_or(Reason::Claims)?),
            None => None,
        };
        // 6, 7. The method and the URL.
        if htm != request.method {
            return Err(Reason::Htm);
        }
        if !same_url(htu, request.url) {
            return Err(Reason::Htu);
        }
        // 8. Fresh.
        let now = self.clock.now();
        if now.abs_diff(iat) > DPOP_IAT_WINDOW_S.unsigned_abs() {
            return Err(Reason::Iat);
        }
        let jkt = jwk.thumbprint();
        if let (Some(bound), Some(given)) = (request.token, given_ath) {
            // 9. Over this token.
            if given != ath(bound.token) {
                return Err(Reason::Ath);
            }
            // 10. By the key the token is bound to.
            if jkt != bound.jkt {
                return Err(Reason::Key);
            }
        }
        // 11. Never seen before: checked and marked together. A store that can't say refuses.
        match self
            .seen
            .first_use(&crate::replay::pair(&jkt, jti), iat + DPOP_IAT_WINDOW_S + 1)
        {
            Ok(true) => {}
            Ok(false) => return Err(Reason::Replayed),
            Err(Unrecorded::Away) => return Err(Reason::StoreAway),
            Err(Unrecorded::Failed) => return Err(Reason::Unrecorded),
        }
        Ok(Proven {
            jwk,
            jkt,
            jti: jti.to_owned(),
        })
    }

    /// Forgets the proofs whose `iat` + 61 s has come: they would fail `iat` now anyway.
    pub fn tidy(&self) {
        self.seen.tidy(self.clock.now());
    }

    /// How many proofs are remembered: for tests.
    #[cfg(test)]
    pub(crate) fn remembered(&self) -> usize {
        self.seen.len()
    }
}
