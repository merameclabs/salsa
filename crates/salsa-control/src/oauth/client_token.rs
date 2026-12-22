//! Client tokens: the Bearer tokens hosted MCP clients get from the
//! authorization code and refresh token grants. PASETO v4.public on the access key ring (its
//! keys, rotation and overlap) with an implicit assertion of their own, so a client token is
//! never an access token and an access token never a client token. Not bound to a key; their
//! audience is the cell's MCP server, and they live 10 minutes. Nothing in a token is read before
//! its signature verifies.

use std::sync::Arc;

use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::access::is_b64url;
use super::clients::Assurance;
use super::{new_jti, scheme_token};
use crate::keyring::{KeyRing, Unverified};
use crate::oidc::Clock;
use crate::store::{parse_rfc3339, rfc3339};

/// How long a client token lives.
pub const CLIENT_TOKEN_TTL_S: i64 = 600;
/// The longest client token, in bytes.
pub const MAX_CLIENT_TOKEN_LEN: usize = 4096;
/// The implicit assertion every client token is signed with.
pub const IMPLICIT: &[u8] = b"salsa-mcp-v1";
/// How far in the future `iat` may be.
pub const IAT_SKEW_S: i64 = 5;
/// The scheme of `Authorization`.
pub const SCHEME: &str = "Bearer";
/// The one scope.
pub const SCOPE: &str = "mcp";
/// The longest `act.sub`: a CIMD client ID's limit.
const MAX_ACTOR: usize = super::cimd::MAX_CLIENT_ID;

/// Why `/mcp` refused a Bearer token, in the order the checks run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Missing,
    Scheme,
    Malformed,
    Signature,
    Claims,
    Expired,
    Audience,
    /// The grant, its user or its client is gone (the caller's check).
    Grant,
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
            Self::Grant => "grant",
            Self::StoreAway => "store_away",
        }
    }

    /// Whether the request carried no Bearer token at all (checks 1 and 2), rather than a bad
    /// one.
    pub fn no_token(self) -> bool {
        matches!(self, Self::Missing | Self::Scheme)
    }
}

/// What a client token says about whom it acts for.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Subject {
    /// The user's `u-…` id (`sub`).
    pub user: String,
    /// The actor's `client_id` (`act.sub`).
    pub client_id: String,
    /// The client's `mc-…` id.
    pub client: String,
    /// The grant's `g-…` id.
    pub grant: String,
    pub assurance: Assurance,
}

/// A token that passed checks 1–7; the grant check (8) is the caller's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub subject: Subject,
    pub jti: String,
    pub expires_at: i64,
}

/// A token just minted. No `Debug`: it holds the token.
pub struct Minted {
    pub token: Zeroizing<String>,
    pub expires_at: i64,
}

/// The cell's client tokens. No `Debug`: it holds the access keys.
pub struct ClientTokens {
    /// The cell's MCP server (`PUBLIC/mcp`): every token's audience.
    resource: String,
    clock: Arc<dyn Clock>,
    keys: Arc<KeyRing>,
}

impl ClientTokens {
    /// Client tokens for `resource`, on the access key ring `keys`.
    pub fn new(clock: Arc<dyn Clock>, keys: Arc<KeyRing>, resource: &str) -> Self {
        Self {
            resource: resource.to_owned(),
            clock,
            keys,
        }
    }

    /// The tokens' audience.
    pub fn resource(&self) -> &str {
        &self.resource
    }

    /// A token for `subject`.
    pub fn mint(&self, subject: &Subject) -> Minted {
        let iat = self.clock.now();
        let exp = iat + CLIENT_TOKEN_TTL_S;
        let claims = json!({
            "aud": self.resource,
            "sub": subject.user,
            "act": {"sub": subject.client_id},
            "client": subject.client,
            "grant": subject.grant,
            "assurance": subject.assurance.as_str(),
            "scope": SCOPE,
            "jti": new_jti(),
            "iat": rfc3339(iat),
            "exp": rfc3339(exp),
        });
        Minted {
            token: Zeroizing::new(self.sign(&claims)),
            expires_at: exp,
        }
    }

    /// Signs `claims` as a client token, whatever they are: for tests of the checks.
    #[cfg(any(test, feature = "test-support"))]
    pub fn sign_claims(&self, claims: &Value) -> String {
        self.sign(claims)
    }

    fn sign(&self, claims: &Value) -> String {
        self.keys.sign(claims.to_string().as_bytes(), IMPLICIT)
    }

    /// Checks a request's `Authorization` values, checks 1–7.
    pub fn check(&self, values: &[&[u8]]) -> Result<Checked, Reason> {
        // 1. Exactly one Authorization header.
        let [value] = values else {
            return Err(Reason::Missing);
        };
        // 2. `Bearer`, one space, the token.
        let token = bearer(value).ok_or(Reason::Scheme)?;
        // 3, 4. Its form, and its signature.
        // Any node's key: its audience is the resource, whichever node signed it.
        let (message, _signer) = self
            .keys
            .verify(token, MAX_CLIENT_TOKEN_LEN, IMPLICIT)
            .map_err(|e| match e {
                Unverified::Malformed => Reason::Malformed,
                Unverified::Signature => Reason::Signature,
                Unverified::StoreAway => Reason::StoreAway,
            })?;
        // 5. The claims.
        let (aud, checked) = self.claims(&message).ok_or(Reason::Claims)?;
        // 6. Not expired.
        if self.clock.now() >= checked.expires_at {
            return Err(Reason::Expired);
        }
        // 7. For this cell, byte for byte.
        if aud != self.resource {
            return Err(Reason::Audience);
        }
        Ok(checked)
    }

    /// Check 5: exactly the claims, with their shapes, `exp` − `iat` of at most 600 s, and `iat`
    /// at most 5 s ahead. The audience, and the rest.
    fn claims(&self, message: &[u8]) -> Option<(String, Checked)> {
        let Value::Object(claims) = serde_json::from_slice(message).ok()? else {
            return None;
        };
        const MEMBERS: [&str; 10] = [
            "aud",
            "sub",
            "act",
            "client",
            "grant",
            "assurance",
            "scope",
            "jti",
            "iat",
            "exp",
        ];
        if claims.len() != MEMBERS.len() || !MEMBERS.iter().all(|m| claims.contains_key(*m)) {
            return None;
        }
        let text = |name: &str| claims.get(name)?.as_str();
        let user = text("sub").filter(|s| crate::is_id(s, "u-"))?;
        let act = claims.get("act")?.as_object()?;
        let client_id = act
            .get("sub")?
            .as_str()
            .filter(|s| (1..=MAX_ACTOR).contains(&s.len()))?;
        if act.len() != 1 {
            return None;
        }
        let client = text("client").filter(|s| crate::is_id(s, "mc-"))?;
        let grant = text("grant").filter(|s| crate::is_id(s, "g-"))?;
        let assurance = Assurance::parse(text("assurance")?)?;
        if text("scope")? != SCOPE {
            return None;
        }
        let jti = text("jti")?;
        if !is_b64url(jti, 22) {
            return None;
        }
        let iat = parse_rfc3339(text("iat")?)?;
        let exp = parse_rfc3339(text("exp")?)?;
        if !(1..=CLIENT_TOKEN_TTL_S).contains(&(exp - iat)) || iat > self.clock.now() + IAT_SKEW_S {
            return None;
        }
        Some((
            text("aud")?.to_owned(),
            Checked {
                subject: Subject {
                    user: user.to_owned(),
                    client_id: client_id.to_owned(),
                    client: client.to_owned(),
                    grant: grant.to_owned(),
                    assurance,
                },
                jti: jti.to_owned(),
                expires_at: exp,
            },
        ))
    }
}

/// The token of an `Authorization` value `Bearer TOKEN` (the scheme in any case, one space).
pub fn bearer(value: &[u8]) -> Option<&str> {
    scheme_token(value, SCHEME)
}
