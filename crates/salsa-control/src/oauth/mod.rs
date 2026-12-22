//! OAuth for service principals: the token endpoint's client assertions
//! (`private_key_jwt`, RFC 7523), DPoP proofs (RFC 9449), and the access tokens the edge mints,
//! bound to a proof's key. Every check runs in a fixed order, the first failure is the
//! reason, and nothing in an assertion or a token is trusted before its signature verifies.
//!
//! - [`jws`]: compact JWS with ES256.
//! - [`dpop`]: proofs, and their replay set.
//! - [`assertion`]: client assertions, and their replay set.
//! - [`access`]: access tokens, on a key ring of their own ([`crate::keyring`]).
//! - [`client`]: the agent CLIs' side: an assertion and a proof from a key.
//!
//! And control as the MCP authorization server for hosted clients:
//! - [`clients`]: clients, grants (consent) and their store calls;
//! - [`cimd`]: CIMD client IDs and documents, redirect URIs and their matching;
//! - [`code`]: authorization codes and PKCE;
//! - [`client_token`]: client tokens, on the access key ring;
//! - [`refresh`]: refresh tokens, rotated, a replay revoking the grant.
//!
//! And connector tokens for API-side MCP connectors: [`connector`], stored only as
//! their hash and read from the store on every request.
//!
//! [`Oauth`] holds the edge's state: the access keys and both replay sets, on the instance's
//! [`crate::shared::Shared`]: the keys' public halves and every spent proof and
//! assertion are the store's, so a token any node made is taken by every node, and after a
//! restart of the node that made it, until it expires. Removing its principal, or revoking its
//! grant, ends it sooner.

pub mod access;
pub mod assertion;
pub mod cimd;
pub mod client;
pub mod client_token;
pub mod clients;
pub mod code;
pub mod connector;
#[cfg(test)]
mod connector_tests;
pub mod dpop;
pub mod jws;
pub mod refresh;
#[cfg(test)]
mod server_tests;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

use crate::oidc::Clock;

pub use access::{ACCESS_KEY_ROTATION_S, ACCESS_TOKEN_TTL_S, AccessTokens};
pub use assertion::{ASSERTION_MAX_LIFETIME_S, Assertions};
pub use clients::{Assurance, ClientKind};
pub use dpop::{DPOP_IAT_WINDOW_S, Proofs};

/// How far an assertion's `iat` and `nbf` may be ahead, and how long after its `exp` it is still
/// accepted: OIDC's skew.
pub const CLOCK_SKEW_S: i64 = crate::oidc::jwt::CLOCK_SKEW_S;

/// The client assertion type of `private_key_jwt` (RFC 7523 §2.2).
pub const ASSERTION_TYPE: &str = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer";

/// The longest `jti` of an assertion or a proof, in bytes.
pub const MAX_JTI: usize = 128;

/// The edge's OAuth state: its access keys, and the assertions and proofs seen. No `Debug`: it
/// holds the access keys, which never leave memory.
pub struct Oauth {
    pub tokens: AccessTokens,
    pub assertions: Assertions,
    pub proofs: Proofs,
}

impl Oauth {
    /// New access keys for the edge `edge` (its tokens' `aud`), in this process alone: for
    /// tests. `dev` says which kind of `sub` they carry.
    pub fn new(clock: Arc<dyn Clock>, edge: &str, dev: bool) -> Self {
        Self::on(Arc::new(crate::shared::Memory::default()), clock, edge, dev)
    }

    /// [`Self::new`], the keys published to `shared` and the assertions and proofs seen there:
    /// every node of the cluster takes the tokens of any, and refuses a replay at any.
    pub fn on(
        shared: Arc<dyn crate::shared::Shared>,
        clock: Arc<dyn Clock>,
        edge: &str,
        dev: bool,
    ) -> Self {
        Self {
            tokens: AccessTokens::new(shared.clone(), clock.clone(), edge, dev),
            assertions: Assertions::on(shared.clone(), clock.clone()),
            proofs: Proofs::on(shared, clock),
        }
    }

    /// Rotates the access key when it is due, and forgets the assertions and proofs whose replay
    /// windows have passed: the edge's tidy tick.
    pub fn tidy(&self) {
        self.tokens.tidy();
        self.assertions.tidy();
        self.proofs.tidy();
    }
}

/// The token of an `Authorization` value `SCHEME TOKEN` (the scheme in any case, one space).
pub fn scheme_token<'a>(value: &'a [u8], scheme: &str) -> Option<&'a str> {
    let value = std::str::from_utf8(value).ok()?;
    let (named, rest) = value.split_at_checked(scheme.len())?;
    named
        .eq_ignore_ascii_case(scheme)
        .then_some(rest)?
        .strip_prefix(' ')
}

/// base64url of SHA-256 of `text`'s bytes: a proof's `ath` of an access token.
pub fn ath(text: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(text.as_bytes()))
}

/// Whether two URLs name the same resource (`htu`): both parse, and with the query
/// and the fragment removed their serializations are equal. Parsing lowercases the scheme and the
/// host, and drops a default port.
pub fn same_url(a: &str, b: &str) -> bool {
    let normal = |s: &str| {
        let mut url = url::Url::parse(s).ok()?;
        url.set_query(None);
        url.set_fragment(None);
        Some(url.to_string())
    };
    match (normal(a), normal(b)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// A 22-character `jti`: 16 random bytes, base64url.
pub fn new_jti() -> String {
    let mut jti = [0u8; 16];
    getrandom::fill(&mut jti).expect("the OS random number generator works");
    URL_SAFE_NO_PAD.encode(jti)
}

/// A string member of 1–[`MAX_JTI`] bytes: a `jti`.
fn jti_in(fields: &serde_json::Map<String, serde_json::Value>) -> Option<&str> {
    fields
        .get("jti")?
        .as_str()
        .filter(|j| (1..=MAX_JTI).contains(&j.len()))
}

/// An integer member, if it is present: `Some(None)` when absent, `None` when it isn't a JSON
/// integer (a fraction or a string).
fn optional_int(
    fields: &serde_json::Map<String, serde_json::Value>,
    name: &str,
) -> Option<Option<i64>> {
    match fields.get(name) {
        None => Some(None),
        Some(v) => v.as_i64().map(Some),
    }
}
