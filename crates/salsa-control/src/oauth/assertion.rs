//! Client assertions: `private_key_jwt` (RFC 7523 §2.2 and §3), at the token
//! endpoint. A JWS by the principal's key, naming the principal in `iss` and `sub` and the token
//! endpoint in `aud`, valid for at most 5 minutes, and used once.
//!
//! The checks run in the table's order and the first failure is the reason. Nothing but `iss` is
//! read before the signature verifies, and `iss` only to choose the key. The replay set, keyed by
//! (principal, `jti`), keeps an entry until its `exp` + 60 s.

use std::sync::Arc;

use serde_json::Value;

use super::{ASSERTION_TYPE, CLOCK_SKEW_S, jti_in, jws, optional_int, same_url};
use crate::oidc::Clock;
use crate::replay::{ReplaySet, Unrecorded};
use crate::ticket::Jwk;

/// The longest an assertion may live: its `exp` at most this far ahead.
pub const ASSERTION_MAX_LIFETIME_S: i64 = 300;

/// Why an assertion was refused, in the order the checks run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Missing,
    Malformed,
    Client,
    Signature,
    Claims,
    Audience,
    Expired,
    Replayed,
    /// Its use couldn't be recorded: the store is away. The same assertion may pass once it is
    /// back.
    StoreAway,
    /// Its use couldn't be recorded: the store failed otherwise.
    Unrecorded,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Malformed => "malformed",
            Self::Client => "client",
            Self::Signature => "signature",
            Self::Claims => "claims",
            Self::Audience => "audience",
            Self::Expired => "expired",
            Self::Replayed => "replayed",
            Self::StoreAway => "store_away",
            Self::Unrecorded => "unrecorded",
        }
    }
}

/// A refusal: its reason, and the principal's name once the signature has verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub reason: Reason,
    pub principal: Option<String>,
}

impl From<Reason> for Refused {
    fn from(reason: Reason) -> Self {
        Self {
            reason,
            principal: None,
        }
    }
}

/// What the token endpoint received. No `Debug`: it holds the assertion.
#[derive(Clone, Copy)]
pub struct Input<'a> {
    pub assertion_type: Option<&'a str>,
    pub assertion: Option<&'a str>,
    /// `client_id`, when it was sent.
    pub client_id: Option<&'a str>,
    /// The token endpoint's URL: `https://` + the request's `Host` + `/oauth/token`.
    pub endpoint: &'a str,
}

/// The principal an assertion's `iss` names: how the replay set knows it, and its key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client<P> {
    /// The replay set's key for it: its id.
    pub id: String,
    pub jwk: Jwk,
    /// Whatever the caller wants back: the principal.
    pub principal: P,
}

/// An assertion that passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified<P> {
    /// The principal's name (`iss`).
    pub name: String,
    pub principal: P,
    pub jti: String,
    pub exp: i64,
}

/// An assertion that passed checks 1 and 2, and its `iss`. No `Debug`: it holds the assertion.
pub struct Parsed {
    jws: jws::Jws,
    iss: String,
}

impl Parsed {
    /// The principal's name it claims, not yet verified.
    pub fn iss(&self) -> &str {
        &self.iss
    }
}

/// The assertions seen. No caps: only a holder of a registered key adds to it, and entries go
/// on the tidy tick once they expire.
pub struct Assertions {
    clock: Arc<dyn Clock>,
    /// (principal id, `jti`), until `exp` + 60.
    seen: ReplaySet,
}

impl Assertions {
    /// In this process alone: for tests.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self::on(Arc::new(crate::shared::Memory::default()), clock)
    }

    /// Seen in `shared`: a replay at any node of the cluster is refused.
    pub fn on(shared: Arc<dyn crate::shared::Shared>, clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            seen: ReplaySet::new(shared, "assertion"),
        }
    }

    /// Checks an assertion: every check in order, then the replay set. `lookup`
    /// finds the principal that `iss` names, if any: check 3.
    pub fn check<P>(
        &self,
        input: &Input<'_>,
        lookup: impl FnOnce(&str) -> Option<Client<P>>,
    ) -> Result<Verified<P>, Refused> {
        let parsed = self.parse(input)?;
        let client = lookup(parsed.iss());
        self.verify(parsed, input, client)
    }

    /// Checks 1 and 2, and that `iss` is a string: what to look up, before [`Self::verify`].
    pub fn parse(&self, input: &Input<'_>) -> Result<Parsed, Refused> {
        // 1. Both parameters, with the type.
        let (Some(ASSERTION_TYPE), Some(assertion)) = (input.assertion_type, input.assertion)
        else {
            return Err(Reason::Missing.into());
        };
        // 2. A JWS with ES256 and no crit.
        let jws = jws::parse(assertion)
            .filter(jws::Jws::es256_without_crit)
            .ok_or(Reason::Malformed)?;
        // 3. iss names a principal: the only member read before the signature.
        let iss = jws.unverified_iss().ok_or(Reason::Client)?.to_owned();
        Ok(Parsed { jws, iss })
    }

    /// The rest of the checks, from 3, of what [`Self::parse`] passed: `client` is the principal
    /// its `iss` names, if any.
    pub fn verify<P>(
        &self,
        parsed: Parsed,
        input: &Input<'_>,
        client: Option<Client<P>>,
    ) -> Result<Verified<P>, Refused> {
        let Parsed { jws, iss: name } = parsed;
        let client = client.ok_or(Reason::Client)?;
        // 4. Its key made the signature.
        let claims = jws.verify(&client.jwk).ok_or(Reason::Signature)?;
        let iss = name.as_str();
        let refused = |reason| Refused {
            reason,
            principal: Some(name.clone()),
        };
        // 5. The claims.
        let now = self.clock.now();
        let text = |member: &str| claims.get(member).and_then(Value::as_str);
        let aud: Option<Vec<&str>> = match claims.get("aud") {
            Some(Value::String(aud)) => Some(vec![aud.as_str()]),
            Some(Value::Array(auds)) => auds.iter().map(Value::as_str).collect(),
            _ => None,
        };
        let (Some(aud), Some(jti), Some(exp), Some(iat), Some(nbf)) = (
            aud,
            jti_in(claims),
            claims.get("exp").and_then(Value::as_i64),
            optional_int(claims, "iat"),
            optional_int(claims, "nbf"),
        ) else {
            return Err(refused(Reason::Claims));
        };
        let ahead = |t: Option<i64>| t.is_some_and(|t| t > now + CLOCK_SKEW_S);
        if text("sub") != Some(iss)
            || ahead(iat)
            || ahead(nbf)
            || exp > now + ASSERTION_MAX_LIFETIME_S
            || input.client_id.is_some_and(|id| id != iss)
        {
            return Err(refused(Reason::Claims));
        }
        // 6. For this token endpoint.
        if !aud.iter().any(|a| same_url(a, input.endpoint)) {
            return Err(refused(Reason::Audience));
        }
        // 7. Not expired.
        if now >= exp + CLOCK_SKEW_S {
            return Err(refused(Reason::Expired));
        }
        // 8. Never seen before. A store that can't say refuses.
        match self
            .seen
            .first_use(&crate::replay::pair(&client.id, jti), exp + CLOCK_SKEW_S)
        {
            Ok(true) => {}
            Ok(false) => return Err(refused(Reason::Replayed)),
            Err(Unrecorded::Away) => return Err(refused(Reason::StoreAway)),
            Err(Unrecorded::Failed) => return Err(refused(Reason::Unrecorded)),
        }
        Ok(Verified {
            name,
            principal: client.principal,
            jti: jti.to_owned(),
            exp,
        })
    }

    /// Forgets the assertions whose `exp` + 60 s has passed: they would fail `expired` now.
    pub fn tidy(&self) {
        self.seen.tidy(self.clock.now());
    }

    /// How many assertions are remembered: for tests.
    #[cfg(test)]
    pub(crate) fn remembered(&self) -> usize {
        self.seen.len()
    }
}
