//! Refresh tokens: 32 random bytes as base64url, stored only as their
//! SHA-256, each valid for 30 days from its own issue, and rotated at every use. A used one stays
//! until it expires, so presenting it again is known as a replay, which revokes its grant (OAuth
//! 2.1 §4.3.1).

use crate::db::{OptionalExtension, params};
use anyhow::Result;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::clients::{self, Assurance, Grant, Revocation};
use crate::store::Store;

/// How long a refresh token lives, from its own issue.
pub const REFRESH_TOKEN_TTL_S: i64 = 2_592_000;

/// Why a refresh token was refused, in the token endpoint's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    Unknown,
    /// Used before: its grant is revoked now.
    Replayed(Grant),
    Expired,
    /// Not its grant's client's.
    Client,
    /// `resource` was sent and isn't the cell's.
    Resource,
}

impl Refused {
    /// The `token refused` reason.
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Replayed(_) => "replayed",
            Self::Expired => "expired",
            Self::Client => "client",
            Self::Resource => "resource",
        }
    }
}

/// A refresh token that was rotated: its grant, and the authorization's assurance. No `Debug`:
/// it holds the new token.
pub struct Rotated {
    pub grant: Grant,
    pub assurance: Assurance,
    pub token: Zeroizing<String>,
}

fn hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// A new refresh token: 32 random bytes, base64url (43 characters).
fn new_token() -> Zeroizing<String> {
    crate::oidc::random_b64()
}

fn insert(
    conn: &crate::db::Connection,
    token: &str,
    grant: &str,
    assurance: Assurance,
    now: i64,
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO oauth_refresh_tokens (token_sha256, grant_id, assurance, created_at, \
           expires_at) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?
    .execute(params![
        hash(token),
        grant,
        assurance.as_str(),
        now,
        now + REFRESH_TOKEN_TTL_S
    ])?;
    Ok(())
}

impl Store {
    /// A new refresh token on grant `grant`, carrying its authorization's assurance.
    pub fn issue_refresh_token(
        &mut self,
        grant: &str,
        assurance: Assurance,
        now: i64,
    ) -> Result<Zeroizing<String>> {
        let token = new_token();
        insert(&self.conn, &token, grant, assurance, now)?;
        Ok(token)
    }

    /// The `refresh_token` grant's checks on `token`, in order: unknown, used before (its grant
    /// is revoked, in the same transaction), expired, another client than `client_id`, then
    /// `resource_ok`. Then it is marked used, a new token is issued on its grant, and the grant's
    /// `last_used_at` and assurance set, all in one transaction.
    pub fn rotate_refresh_token(
        &mut self,
        token: &str,
        client_id: &str,
        resource_ok: bool,
        now: i64,
    ) -> Result<Result<Rotated, Refused>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let key = hash(token);
        let row: Option<(String, String, i64, Option<i64>)> = tx
            .query_row(
                "SELECT grant_id, assurance, expires_at, used_at FROM oauth_refresh_tokens \
                 WHERE token_sha256 = ?1",
                params![key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((grant_id, assurance, expires_at, used_at)) = row else {
            return Ok(Err(Refused::Unknown));
        };
        let Some(grant) = clients::grant_by_id(&tx, &grant_id)? else {
            return Ok(Err(Refused::Unknown));
        };
        if used_at.is_some() {
            clients::delete_grant(&tx, &grant, Revocation::Replay, now)?;
            tx.commit()?;
            return Ok(Err(Refused::Replayed(grant)));
        }
        if now >= expires_at {
            return Ok(Err(Refused::Expired));
        }
        if grant.client_id != client_id {
            return Ok(Err(Refused::Client));
        }
        if !resource_ok {
            return Ok(Err(Refused::Resource));
        }
        let assurance = Assurance::parse(&assurance)
            .ok_or_else(|| anyhow::anyhow!("a refresh token with an unknown assurance"))?;
        tx.execute(
            "UPDATE oauth_refresh_tokens SET used_at = ?2 WHERE token_sha256 = ?1",
            params![key, now],
        )?;
        let next = new_token();
        insert(&tx, &next, &grant.id, assurance, now)?;
        clients::touch_grant(&tx, &grant.id, assurance, now)?;
        tx.commit()?;
        Ok(Ok(Rotated {
            grant,
            assurance,
            token: next,
        }))
    }

    /// Deletes the refresh tokens that have expired, at the edge's start.
    pub fn purge_refresh_tokens(&mut self, now: i64) -> Result<usize> {
        Ok(self
            .conn
            .prepare_cached("DELETE FROM oauth_refresh_tokens WHERE expires_at <= ?1")?
            .execute(params![now])?)
    }
}
