//! Access tokens: PASETO v4.public on keys that live only in this process, bound to
//! a DPoP key by its thumbprint (`cnf.jkt`), valid for 10 minutes. Nothing in a token is read
//! before its signature verifies.
//!
//! Their keys are their own ring ([`crate::keyring`]): rotated hourly, a replaced key verifying
//! for a token's life. The implicit assertion differs from tickets', so a ticket is never an
//! access token.

use std::sync::Arc;

use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::{new_jti, scheme_token};
use crate::keyring::{KeyRing, Unverified};
use crate::oidc::Clock;
use crate::shared::Shared;
use crate::store::{parse_rfc3339, rfc3339};

/// How long an access token lives.
pub const ACCESS_TOKEN_TTL_S: i64 = 600;
/// How often the access key is replaced.
pub const ACCESS_KEY_ROTATION_S: i64 = 3600;
/// The longest access token, in bytes.
pub const MAX_ACCESS_TOKEN_LEN: usize = 4096;
/// The implicit assertion every access token is signed with.
pub const IMPLICIT: &[u8] = b"salsa-access-v1";
/// How far in the future `iat` may be.
pub const IAT_SKEW_S: i64 = 5;
/// The scheme of `Authorization`.
pub const SCHEME: &str = "DPoP";

/// Why a request's token was refused, in the order the checks run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Missing,
    Scheme,
    Malformed,
    Signature,
    Claims,
    Expired,
    Audience,
    Principal,
    /// Another node's key may have signed it, and the store, away, couldn't say: not a refusal
    /// of the token, which may pass once the store is back.
    StoreAway,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Scheme => "scheme",
            Self::Malformed => "malformed",
            Self::Signature => "signature",
            Self::Claims => "claims",
            Self::Expired => "expired",
            Self::Audience => "audience",
            Self::Principal => "principal",
            Self::StoreAway => "store_away",
        }
    }

    /// Whether the request carried no DPoP token at all (checks 1 and 2), rather than a bad one.
    pub fn no_token(self) -> bool {
        matches!(self, Self::Missing | Self::Scheme)
    }
}

/// A refusal: its reason, and the token's `sub` once its claims have passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub reason: Reason,
    pub sub: Option<String>,
}

impl From<Reason> for Refused {
    fn from(reason: Reason) -> Self {
        Self { reason, sub: None }
    }
}

/// A token that passed checks 1–7. Its holder must still prove its key, and in login mode the
/// principal must still exist (check 8). No `Debug`: it holds the token.
pub struct Checked<'a> {
    /// The token, exactly as sent: what a proof's `ath` covers.
    pub token: &'a str,
    pub sub: String,
    pub jti: String,
    /// The thumbprint of the key it is bound to.
    pub jkt: String,
    pub expires_at: i64,
}

/// A token just minted. No `Debug`: it holds the token.
pub struct Minted {
    pub token: Zeroizing<String>,
    pub jti: String,
    pub expires_at: i64,
}

/// This edge's access tokens. No `Debug`: it holds the access keys, which are never written,
/// logged or sent.
pub struct AccessTokens {
    edge: String,
    /// `--dev`: tokens are the dev principal's.
    dev: bool,
    clock: Arc<dyn Clock>,
    /// Shared with the client tokens, whose implicit assertion differs.
    keys: Arc<KeyRing>,
}

/// `len` base64url characters: a SHA-256 thumbprint (43) or a `jti` (22).
pub(super) fn is_b64url(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl AccessTokens {
    /// New keys, published to `shared`; `edge` is the tokens' `aud`, and `dev`
    /// which kind of `sub` they carry.
    pub fn new(shared: Arc<dyn Shared>, clock: Arc<dyn Clock>, edge: &str, dev: bool) -> Self {
        Self {
            edge: edge.to_owned(),
            dev,
            keys: Arc::new(KeyRing::new(
                shared,
                edge,
                clock.clone(),
                "access",
                ACCESS_KEY_ROTATION_S,
                ACCESS_TOKEN_TTL_S,
            )),
            clock,
        }
    }

    /// Rotates the key when it is due.
    pub fn tidy(&self) {
        self.keys.tidy();
    }

    /// The access key ring, which client tokens are signed on too.
    pub fn ring(&self) -> Arc<KeyRing> {
        Arc::clone(&self.keys)
    }

    /// A token for `sub` (`dev`, or a principal's id), bound to the key with thumbprint `jkt`.
    pub fn mint(&self, sub: &str, jkt: &str) -> Minted {
        let iat = self.clock.now();
        let exp = iat + ACCESS_TOKEN_TTL_S;
        let jti = new_jti();
        let claims = json!({
            "aud": self.edge,
            "sub": sub,
            "jti": jti,
            "iat": rfc3339(iat),
            "exp": rfc3339(exp),
            "cnf": {"jkt": jkt},
        });
        Minted {
            token: Zeroizing::new(self.sign(&claims)),
            jti,
            expires_at: exp,
        }
    }

    /// Signs `claims` as a token, whatever they are: for tests of the checks.
    #[cfg(any(test, feature = "test-support"))]
    pub fn sign_claims(&self, claims: &Value) -> String {
        self.sign(claims)
    }

    fn sign(&self, claims: &Value) -> String {
        self.keys.sign(claims.to_string().as_bytes(), IMPLICIT)
    }

    /// Checks a request's `Authorization` values, checks 1–7. Check 8, that the
    /// principal exists, is the caller's, after the proof.
    pub fn check<'a>(&self, values: &[&'a [u8]]) -> Result<Checked<'a>, Refused> {
        // 1. Exactly one Authorization header.
        let [value] = values else {
            return Err(Reason::Missing.into());
        };
        // 2. `DPoP`, one space, the token.
        let token = scheme_token(value, SCHEME).ok_or(Reason::Scheme)?;
        // 3, 4. Its form, and its signature.
        let (message, signer) = self
            .keys
            .verify(token, MAX_ACCESS_TOKEN_LEN, IMPLICIT)
            .map_err(|e| match e {
                Unverified::Malformed => Reason::Malformed,
                Unverified::Signature => Reason::Signature,
                Unverified::StoreAway => Reason::StoreAway,
            })?;
        // 5. The claims.
        let claims = self.claims(&message).ok_or(Reason::Claims)?;
        let refused = |reason| Refused {
            reason,
            sub: Some(claims.sub.clone()),
        };
        // 6. Not expired.
        if self.clock.now() >= claims.exp {
            return Err(refused(Reason::Expired));
        }
        // 7. For the edge whose key signed it: any node of the cluster takes it.
        if claims.aud != signer {
            return Err(refused(Reason::Audience));
        }
        Ok(Checked {
            token,
            sub: claims.sub,
            jti: claims.jti,
            jkt: claims.jkt,
            expires_at: claims.exp,
        })
    }

    /// Check 5: exactly the claims, with `sub` of this mode's kind, `exp` − `iat` of at most
    /// 600 s, and `iat` at most 5 s ahead.
    fn claims(&self, message: &[u8]) -> Option<Claims> {
        let Value::Object(claims) = serde_json::from_slice(message).ok()? else {
            return None;
        };
        const MEMBERS: [&str; 6] = ["aud", "sub", "jti", "iat", "exp", "cnf"];
        if claims.len() != MEMBERS.len() || !MEMBERS.iter().all(|m| claims.contains_key(*m)) {
            return None;
        }
        let text = |name: &str| claims.get(name)?.as_str();
        let sub = text("sub")?;
        if !(if self.dev {
            sub == "dev"
        } else {
            crate::is_id(sub, "sp-")
        }) {
            return None;
        }
        let jti = text("jti")?;
        if !is_b64url(jti, 22) {
            return None;
        }
        let iat = parse_rfc3339(text("iat")?)?;
        let exp = parse_rfc3339(text("exp")?)?;
        if !(1..=ACCESS_TOKEN_TTL_S).contains(&(exp - iat)) || iat > self.clock.now() + IAT_SKEW_S {
            return None;
        }
        let cnf = claims.get("cnf")?.as_object()?;
        let jkt = cnf.get("jkt")?.as_str().filter(|j| is_b64url(j, 43))?;
        if cnf.len() != 1 {
            return None;
        }
        Some(Claims {
            aud: text("aud")?.to_owned(),
            sub: sub.to_owned(),
            jti: jti.to_owned(),
            jkt: jkt.to_owned(),
            exp,
        })
    }
}

/// The checked claims, before expiry and audience.
struct Claims {
    aud: String,
    sub: String,
    jti: String,
    jkt: String,
    exp: i64,
}

/// An access token's claims, its message without the signature, unchecked: for tests.
#[cfg(any(test, feature = "test-support"))]
pub fn claims_unverified(token: &str) -> Value {
    crate::ticket::claims_unverified(token)
}
