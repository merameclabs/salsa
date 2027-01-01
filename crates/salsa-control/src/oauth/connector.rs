//! Connector tokens: narrow Bearer tokens a signed-in user mints in
//! the page for an API-side MCP connector, which sends a static token.
//!
//! - **The token** is `salsa_ct_` and 32 random bytes as unpadded base64url. It is stored only as
//!   its SHA-256, so every check reads the store: a restart keeps it, and a revoked one fails at
//!   its next request.
//! - **Its row** has an id `ct-` + 24 hex, its user, a name, its audience (the cell's MCP server
//!   when minted), its tools and targets, and its times. It lives 300 s to 24 h.
//! - **The checks** ([`ConnectorTokens::check`]), in order: its form, its row, its expiry, its
//!   audience, its user not turned off. The first failure is the reason.
//! - **Its principal** is `ct-…/for:u-…` ([`crate::ConnectorPrincipal`]): the user is the subject,
//!   the token the actor.

use std::sync::Arc;

use crate::db::{OptionalExtension, params};
use anyhow::Result;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::clients::composite;
use crate::Principal;
use crate::audit::{self, Event};
use crate::oidc::Clock;
use crate::store::{Store, rfc3339};

/// Every token's prefix.
pub const PREFIX: &str = "salsa_ct_";
/// The longest a token lives, in seconds.
pub const CONNECTOR_TOKEN_MAX_TTL_S: i64 = 86_400;
/// The shortest a token lives, in seconds.
pub const CONNECTOR_TOKEN_MIN_TTL_S: i64 = 300;
/// The most unexpired tokens a user has.
pub const MAX_CONNECTOR_TOKENS: usize = 50;
/// The most targets a token names.
pub const MAX_TARGETS: usize = 32;
/// A name's length range, in characters.
pub const NAME_CHARS: std::ops::RangeInclusive<usize> = 1..=64;
/// The tools a token may be scoped to, in `api/mcp-tools.json`'s order. `session_open` and
/// `session_close` are always allowed, and aren't listed.
pub const TOOLS: [&str; 5] = [
    "shell_run",
    "shell_write",
    "fs_read",
    "fs_write",
    "wait_event",
];
/// The tools every token may call.
pub const ALWAYS: [&str; 2] = ["session_open", "session_close"];
/// How old `last_used_at` must be before a request sets it again, so a busy token writes at most
/// once a minute.
pub const TOUCH_AFTER_S: i64 = 60;

/// Why `/mcp` refused a connector token, in the order the checks run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Malformed,
    /// No row has its hash: it never existed, or was revoked.
    Unknown,
    Expired,
    Audience,
    /// An admin turned the token's user off.
    Disabled,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Malformed => "malformed",
            Self::Unknown => "unknown",
            Self::Expired => "expired",
            Self::Audience => "audience",
            Self::Disabled => "disabled",
        }
    }
}

/// A refusal: the reason, and the token's id once its row is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub reason: Reason,
    pub id: Option<String>,
}

/// A token's row. It never holds the token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectorToken {
    /// `ct-` + 24 lowercase hex.
    pub id: String,
    /// The user's `u-…` id.
    pub user_id: String,
    pub name: String,
    /// The cell's MCP server when it was minted.
    pub audience: String,
    /// In [`TOOLS`]' order.
    pub tools: Vec<String>,
    /// Sorted.
    pub targets: Vec<String>,
    pub created_at: i64,
    pub expires_at: i64,
    pub last_used_at: Option<i64>,
}

impl ConnectorToken {
    /// Its principal's id: `ct-…/for:u-…`.
    pub fn principal(&self) -> String {
        composite(&self.id, &self.user_id)
    }
}

/// A token just minted: its row, and the token, which nothing else ever holds. No `Debug`.
pub struct Minted {
    pub row: ConnectorToken,
    pub token: Zeroizing<String>,
}

/// What a mint asks for, its shapes already checked: a name of [`NAME_CHARS`] with no control
/// character, 1–5 distinct tools of [`TOOLS`], 1–[`MAX_TARGETS`] distinct target names, and a
/// life of [`CONNECTOR_TOKEN_MIN_TTL_S`]–[`CONNECTOR_TOKEN_MAX_TTL_S`] seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mint {
    pub name: String,
    pub tools: Vec<String>,
    pub targets: Vec<String>,
    pub ttl_s: i64,
}

/// Why a mint was refused after its shapes passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MintRefused {
    /// A target the user may not use now, or that doesn't exist.
    Target(String),
    /// The user has [`MAX_CONNECTOR_TOKENS`] unexpired tokens.
    Cap,
}

impl MintRefused {
    pub fn message(&self) -> String {
        match self {
            Self::Target(name) => format!("you may not use target {name}"),
            Self::Cap => format!(
                "you have {MAX_CONNECTOR_TOKENS} unexpired connector tokens: revoke one first"
            ),
        }
    }
}

/// Whether `token` has a token's form: [`PREFIX`] and exactly 43 base64url characters.
pub fn well_formed(token: &str) -> bool {
    token
        .strip_prefix(PREFIX)
        .is_some_and(|rest| super::access::is_b64url(rest, 43))
}

/// The SHA-256 of a token's text: what its row holds.
pub fn hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

/// A new token: [`PREFIX`] and 32 random bytes as base64url, 52 characters.
fn new_token() -> Zeroizing<String> {
    Zeroizing::new(format!("{PREFIX}{}", crate::oidc::random_b64().as_str()))
}

fn new_id() -> String {
    salsa_ipc::random_id::<12>("ct-")
}

/// `tools` in [`TOOLS`]' order.
pub fn tool_order(tools: &[String]) -> Vec<String> {
    TOOLS
        .iter()
        .filter(|t| tools.iter().any(|x| x == *t))
        .map(|t| (*t).to_owned())
        .collect()
}

const COLUMNS: &str = "id, user_id, name, audience, tools, targets, created_at, expires_at, \
    last_used_at";

fn row_of(row: &crate::db::Row<'_>) -> crate::db::Result<ConnectorToken> {
    let list = |i: usize| -> crate::db::Result<Vec<String>> {
        serde_json::from_str(&row.get::<_, String>(i)?).map_err(|e| {
            crate::db::Error::FromSqlConversionFailure(i, crate::db::types::Type::Text, e.into())
        })
    };
    Ok(ConnectorToken {
        id: row.get(0)?,
        user_id: row.get(1)?,
        name: row.get(2)?,
        audience: row.get(3)?,
        tools: list(4)?,
        targets: list(5)?,
        created_at: row.get(6)?,
        expires_at: row.get(7)?,
        last_used_at: row.get(8)?,
    })
}

/// The cell's connector tokens: the audience they are minted for, and the clock that checks
/// them.
pub struct ConnectorTokens {
    /// The cell's MCP server (`PUBLIC/mcp`).
    resource: String,
    clock: Arc<dyn Clock>,
}

impl ConnectorTokens {
    pub fn new(clock: Arc<dyn Clock>, resource: &str) -> Self {
        Self {
            resource: resource.to_owned(),
            clock,
        }
    }

    /// Mints a token for `user`, in one transaction: each target one the user may use now, fewer
    /// than [`MAX_CONNECTOR_TOKENS`] unexpired tokens, then the row and the audit entry
    /// `connector_token.created`. Nothing is stored when it is refused.
    pub fn mint(
        &self,
        store: &mut Store,
        user: &str,
        mint: &Mint,
    ) -> Result<Result<Minted, MintRefused>> {
        let now = self.clock.now();
        let usable: Vec<String> = store
            .usable_targets(&Principal::User(user.to_owned()))?
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        if let Some(bad) = mint.targets.iter().find(|t| !usable.contains(t)) {
            return Ok(Err(MintRefused::Target(bad.clone())));
        }
        let tx = store
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let unexpired: i64 = tx.query_row(
            "SELECT count(*) FROM connector_tokens WHERE user_id = ?1 AND expires_at > ?2",
            params![user, now],
            |r| r.get(0),
        )?;
        if unexpired as usize >= MAX_CONNECTOR_TOKENS {
            return Ok(Err(MintRefused::Cap));
        }
        let mut targets = mint.targets.clone();
        targets.sort();
        let row = ConnectorToken {
            id: new_id(),
            user_id: user.to_owned(),
            name: mint.name.clone(),
            audience: self.resource.clone(),
            tools: tool_order(&mint.tools),
            targets,
            created_at: now,
            expires_at: now + mint.ttl_s,
            last_used_at: None,
        };
        let token = new_token();
        tx.execute(
            &format!(
                "INSERT INTO connector_tokens ({COLUMNS}, token_sha256) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, ?9)"
            ),
            params![
                row.id,
                row.user_id,
                row.name,
                row.audience,
                serde_json::to_string(&row.tools)?,
                serde_json::to_string(&row.targets)?,
                row.created_at,
                row.expires_at,
                hash(&token).to_vec(),
            ],
        )?;
        let event = Event::ConnectorTokenCreated {
            name: row.name.clone(),
            tools: row.tools.clone(),
            targets: row.targets.clone(),
            expires_at: rfc3339(row.expires_at),
        };
        audit::append(&tx, user, &row.id, &event, now)?;
        tx.commit()?;
        Ok(Ok(Minted { row, token }))
    }

    /// The checks on `token`, in order: its form, a row with its hash, now before its
    /// expiry, its audience this cell's MCP server, byte for byte, and its user not turned off. A token that passes has
    /// its `last_used_at` set when it is null or more than [`TOUCH_AFTER_S`] old.
    pub fn check(&self, store: &mut Store, token: &str) -> Result<Result<ConnectorToken, Refused>> {
        let refused = |reason, id: Option<&str>| {
            Ok(Err(Refused {
                reason,
                id: id.map(str::to_owned),
            }))
        };
        // 1. Its form.
        if !well_formed(token) {
            return refused(Reason::Malformed, None);
        }
        // 2. Its row.
        let Some(mut row) = store
            .conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM connector_tokens WHERE token_sha256 = ?1"
            ))?
            .query_row(params![hash(token).to_vec()], row_of)
            .optional()?
        else {
            return refused(Reason::Unknown, None);
        };
        // 3. Not expired.
        let now = self.clock.now();
        if now >= row.expires_at {
            return refused(Reason::Expired, Some(&row.id));
        }
        // 4. For this cell.
        if row.audience != self.resource {
            return refused(Reason::Audience, Some(&row.id));
        }
        // 5. Its user isn't turned off.
        if store.is_disabled(&row.user_id)? {
            return refused(Reason::Disabled, Some(&row.id));
        }
        if row.last_used_at.is_none_or(|t| now - t > TOUCH_AFTER_S) {
            store
                .conn
                .prepare_cached("UPDATE connector_tokens SET last_used_at = ?2 WHERE id = ?1")?
                .execute(params![row.id, now])?;
            row.last_used_at = Some(now);
        }
        Ok(Ok(row))
    }
}

impl Store {
    /// User `user`'s unexpired tokens at `now`, newest first.
    pub fn connector_tokens(&self, user: &str, now: i64) -> Result<Vec<ConnectorToken>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM connector_tokens WHERE user_id = ?1 AND expires_at > ?2 \
                 ORDER BY created_at DESC, rowid DESC"
            ))?
            .query_map(params![user, now], row_of)?
            .collect::<crate::db::Result<_>>()?)
    }

    /// Every user's unexpired tokens at `now`, newest first (an admin's list).
    pub fn all_connector_tokens(&self, now: i64) -> Result<Vec<ConnectorToken>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM connector_tokens WHERE expires_at > ?1 \
                 ORDER BY created_at DESC, rowid DESC"
            ))?
            .query_map(params![now], row_of)?
            .collect::<crate::db::Result<_>>()?)
    }

    /// The token whose id is `id`, if it exists.
    pub fn connector_token(&self, id: &str) -> Result<Option<ConnectorToken>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM connector_tokens WHERE id = ?1"
            ))?
            .query_row(params![id], row_of)
            .optional()?)
    }

    /// Revokes the token `id` if it is user `user`'s, or anyone's for `None` (an admin's revoke):
    /// its row is deleted. The row, or `None`. The caller closes its sessions, then audits it
    /// ([`Store::audit_connector_token_revoked`]).
    pub fn revoke_connector_token(
        &mut self,
        id: &str,
        user: Option<&str>,
    ) -> Result<Option<ConnectorToken>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "DELETE FROM connector_tokens WHERE id = ?1 AND (CAST(?2 AS TEXT) IS NULL OR user_id = ?2) \
                 RETURNING {COLUMNS}"
            ))?
            .query_row(params![id, user], row_of)
            .optional()?)
    }

    /// The audit entry `connector_token.revoked` of `token`, revoked by `actor` (its user, or an
    /// admin), which closed `sessions` open sessions.
    pub fn audit_connector_token_revoked(
        &mut self,
        token: &ConnectorToken,
        actor: &str,
        sessions: u64,
        now: i64,
    ) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let event = Event::ConnectorTokenRevoked {
            name: token.name.clone(),
            sessions,
        };
        audit::append(&tx, actor, &token.id, &event, now)?;
        tx.commit()?;
        Ok(())
    }

    /// Deletes the tokens that have expired, at the edge's start.
    pub fn purge_connector_tokens(&mut self, now: i64) -> Result<usize> {
        Ok(self
            .conn
            .prepare_cached("DELETE FROM connector_tokens WHERE expires_at <= ?1")?
            .execute(params![now])?)
    }
}
