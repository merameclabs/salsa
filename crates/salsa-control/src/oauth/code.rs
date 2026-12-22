//! Authorization codes and PKCE (RFC 7636, `S256` only).
//!
//! A code is 32 random bytes as base64url, held for [`CODE_TTL_S`] by its SHA-256 in the instance's
//! [`crate::shared::Shared`] (the store, sealed: any node redeems it), and bound
//! to the user, the client, the request's exact `redirect_uri`, the challenge, the resource, the
//! grant and the assurance. Redeeming takes it first, whatever follows. A spent code is remembered
//! until it would have expired: presenting it again is a replay, which revokes its grant (the
//! caller's).

use std::sync::Arc;

use zeroize::Zeroizing;

use super::cimd::same_resource;
use super::client_token::Subject;
use crate::oidc::{Clock, pkce_challenge};
use crate::pending::{Pending, TooMany};

/// How long a code lives.
pub const CODE_TTL_S: i64 = 60;
/// The most codes held at once.
pub const MAX_CODES: usize = 10_000;
/// A code verifier's and a challenge's length range (RFC 7636 §4.1).
pub const PKCE_LEN: std::ops::RangeInclusive<usize> = 43..=128;

/// `[A-Za-z0-9._~-]{43,128}`: a code verifier's or a challenge's shape.
pub fn valid_pkce(text: &str) -> bool {
    PKCE_LEN.contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._~-".contains(&b))
}

/// What a code is bound to. No `Debug`: it holds the request's `redirect_uri`, which the client
/// chose, and the challenge, neither secret, but nothing here needs to be printed.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Binding {
    /// Whom the code's client token acts for: the user, the client, the grant and the assurance.
    pub subject: Subject,
    /// The request's exact `redirect_uri`.
    pub redirect_uri: String,
    pub challenge: String,
    /// The resource, the cell's MCP server.
    pub resource: String,
    /// Whether the client gets refresh tokens.
    pub refresh: bool,
}

/// Why a code was refused, in the token endpoint's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    Unknown,
    /// Spent before: the grant it was bound to, which the caller revokes.
    Replayed {
        grant: String,
    },
    Client,
    RedirectUri,
    Pkce,
    Resource,
}

impl Refused {
    /// The `token refused` reason.
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Replayed { .. } => "replayed",
            Self::Client => "client",
            Self::RedirectUri => "redirect_uri",
            Self::Pkce => "pkce",
            Self::Resource => "resource",
        }
    }
}

/// What the token request sent with a code.
pub struct Redemption<'a> {
    pub client_id: &'a str,
    pub redirect_uri: &'a str,
    pub verifier: &'a str,
    pub resource: Option<&'a str>,
}

/// Live codes, and the spent ones until they would have expired, held where every node of the
/// cluster finds them. No `Debug`.
pub struct Codes {
    live: Pending<(Binding, i64)>,
    /// A spent code: its grant, until it would have expired.
    spent: Pending<String>,
    clock: Arc<dyn Clock>,
}

impl Codes {
    /// In this process alone: for tests.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self::on(Arc::new(crate::shared::Memory::default()), clock)
    }

    /// Held in `shared`.
    pub fn on(shared: Arc<dyn crate::shared::Shared>, clock: Arc<dyn Clock>) -> Self {
        Self {
            live: Pending::on(shared.clone(), "code", clock.clone(), CODE_TTL_S, MAX_CODES),
            spent: Pending::on(shared, "code-spent", clock.clone(), CODE_TTL_S, usize::MAX),
            clock,
        }
    }

    /// A new code bound to `binding`.
    pub fn issue(&self, binding: Binding) -> Result<Zeroizing<String>, TooMany> {
        self.live.insert((binding, self.clock.now()))
    }

    /// Redeems `code`: it is taken now, whatever follows. A spent one is a replay; then the
    /// client, the redirect URI, the verifier and the resource must be the code's, in that order.
    pub fn redeem(&self, code: &str, sent: &Redemption<'_>) -> Result<Binding, Refused> {
        let now = self.clock.now();
        let Some((binding, issued)) = self.live.take(code) else {
            return match self.spent.get(code) {
                Some(grant) => Err(Refused::Replayed { grant }),
                None => Err(Refused::Unknown),
            };
        };
        if now < issued + CODE_TTL_S {
            self.spent
                .put(code, &binding.subject.grant, issued + CODE_TTL_S);
        }
        if sent.client_id != binding.subject.client_id {
            return Err(Refused::Client);
        }
        if sent.redirect_uri != binding.redirect_uri {
            return Err(Refused::RedirectUri);
        }
        if !valid_pkce(sent.verifier) || pkce_challenge(sent.verifier) != binding.challenge {
            return Err(Refused::Pkce);
        }
        if sent
            .resource
            .is_some_and(|r| !same_resource(r, &binding.resource))
        {
            return Err(Refused::Resource);
        }
        Ok(binding)
    }

    /// Forgets the spent codes that would have expired.
    pub fn tidy(&self) {
        self.spent.tidy();
    }
}
