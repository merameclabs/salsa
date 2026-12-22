//! A JSON sign-in in the store: any node answers for it, its targets and
//! its token.
//!
//! - **Made** ([`Store::guacamole_json_sign_in`]) when an application posts a blob: its row, its
//!   targets (rows of `targets` owned by its id, ending with it) and its token, in one
//!   transaction, audited as `login.signed_in` with method `guacamole_json`, its username, its
//!   key, the targets of its connections and the connections refused, with why.
//! - **The token** is spent at its first use ([`Store::guacamole_json_redeem`]), within
//!   [`TOKEN_TTL_S`]: the browser's session cookie takes its place, and lasts as long as the
//!   sign-in. Its hash stays, so that a second use is told from a token never made.
//! - **Its joins** ([`Store::guacamole_json_join`]): a connection with `join` watches the
//!   session open on the target of a live sign-in of the same key whose connection has that
//!   `id`, the newest when several have; `audit::track_session` keeps each target's session.
//! - **Spent blobs** ([`Store::guacamole_json_open`]): a `singleUse` blob is spent when it signs
//!   in, and a blob when a `singleUse` connection of it first opens; a spent blob is refused
//!   until its `expires`, on every node.
//! - **Ended** at its `expires_at` ([`Store::guacamole_json_purge`]), at a sign-out
//!   ([`Store::guacamole_json_sign_out`]), or when its token was never spent: its targets go,
//!   audited as `login.ended`, and its row is kept, ended, for [`KEPT_S`]. The caller removes the
//!   targets' vault secrets.

use std::collections::BTreeMap;

use anyhow::Result;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::audit::{self, Event};
use crate::db::{OptionalExtension, TransactionBehavior, params};
use crate::inventory::{Source, Target};
use crate::sessions::LoginSession;
use crate::store::Store;

/// How long a token waits for its first use, in seconds: it is a bearer in an address.
pub const TOKEN_TTL_S: i64 = 600;

/// How long an ended sign-in's row is kept, in seconds (90 days): the audit log, Live's history
/// and the recordings name it by its username and key meanwhile, and by its id after.
pub const KEPT_S: i64 = 90 * 86_400;

/// The method a JSON sign-in is in `login.signed_in` and `login.ended`, and its sessions'.
pub const METHOD: &str = "guacamole_json";

/// A JSON sign-in: its principal, its person and key, where it was posted from, and its span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignIn {
    /// `gj-` and 24 hex digits ([`super::new_sign_in_id`]): its targets' owner.
    pub id: String,
    pub username: String,
    /// The key's id ([`super::Key::id`]).
    pub key_id: String,
    pub address: String,
    pub created_at: i64,
    pub expires_at: i64,
}

impl SignIn {
    /// How Live and the audit log name it: its username and its key.
    pub fn display(&self) -> String {
        display(&self.username, &self.key_id)
    }
}

/// `alice@example.test (Guacamole JSON, gk-1a2b3c4d)`.
pub fn display(username: &str, key_id: &str) -> String {
    format!("{username} (Guacamole JSON, {key_id})")
}

/// A blob, as what spends it: its mark ([`super::Opened::spent_mark`]), its `expires` in Unix
/// seconds, and whether it is `singleUse` (spent as it signs in).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blob {
    pub mark: [u8; 32],
    pub expires_at: Option<i64>,
    pub single_use: bool,
}

/// One of a sign-in's targets, as its JSON gave it: its connection's name, its `id` and
/// whether it opens once.
#[derive(Debug, Clone)]
pub struct Connected {
    pub connection: String,
    pub target: Target,
    pub id: Option<String>,
    pub single_use: bool,
}

/// Why a join opens nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoJoin {
    /// No live sign-in of the joiner's key has a connection with the `id` that has a session
    /// open: none has the id, it is another key's, or its session ended.
    NotOpen(String),
}

impl NoJoin {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::NotOpen(_) => "join_not_open",
        }
    }
}

impl std::fmt::Display for NoJoin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotOpen(id) => write!(
                f,
                "no connection signed in under this key with id {id:?} has a session open: a \
                 join watches a session its connection has open, under the same key"
            ),
        }
    }
}

/// Why a sign-in's connection doesn't open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotOpened {
    /// It is `singleUse`, and opened before.
    Spent,
}

impl std::fmt::Display for NotOpened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Spent => f.write_str(
                "the connection is singleUse and was opened before: it opens once, and its \
                 data is refused until it expires",
            ),
        }
    }
}

/// Why a token opened nothing: the reason of its `login.failed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotRedeemed {
    /// No sign-in has it.
    Unknown,
    /// It was used before.
    Spent,
    /// It waited past [`TOKEN_TTL_S`], or its sign-in ended.
    Expired,
}

impl NotRedeemed {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown_token",
            Self::Spent => "token_spent",
            Self::Expired => "token_expired",
        }
    }
}

impl std::fmt::Display for NotRedeemed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unknown => "no sign-in has the token",
            Self::Spent => "the token was used before: it is good once",
            Self::Expired => "the token waited too long for its first use, or its sign-in ended",
        })
    }
}

/// A token or a cookie: 32 random bytes, base64url. No `Debug`.
pub struct Token(Zeroizing<String>);

impl Token {
    fn generate() -> Self {
        Self(crate::oidc::random_b64())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

fn hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

/// A sign-in's row as an end audits it.
fn ended(
    conn: &crate::db::Connection,
    ids: &[(String, String)],
    reason: &'static str,
    now: i64,
) -> Result<Vec<String>> {
    let mut targets = Vec::new();
    for (id, address) in ids {
        let mut mine: Vec<String> = conn
            .prepare("SELECT name FROM targets WHERE owner = ?1 ORDER BY name")?
            .query_map(params![id], |r| r.get(0))?
            .collect::<crate::db::Result<_>>()?;
        conn.execute("DELETE FROM targets WHERE owner = ?1", params![id])?;
        conn.execute(
            "DELETE FROM guacamole_json_targets WHERE sign_in = ?1",
            params![id],
        )?;
        for table in [
            "guacamole_json_target_uses",
            "guacamole_json_joins",
            "guacamole_json_blobs",
        ] {
            conn.execute(
                &format!("DELETE FROM {table} WHERE sign_in = ?1"),
                params![id],
            )?;
        }
        // Kept, ended, so that what it did is named by its username and key ([`KEPT_S`]).
        conn.execute(
            "UPDATE guacamole_json_sign_ins SET session_sha256 = NULL, ended_at = ?2 WHERE id = ?1",
            params![id, now],
        )?;
        let event = Event::LoginEnded {
            reason,
            method: METHOD.to_owned(),
            address: Some(address.clone()),
            owner: None,
        };
        audit::append(conn, id, id, &event, now)?;
        targets.append(&mut mine);
    }
    Ok(targets)
}

impl Store {
    /// Records `sign_in` with its targets (each with its connection's name, `id` and
    /// `singleUse`, owned by the sign-in, ending with it), its joins and the connections refused:
    /// its token, or [`Spent`](super::Refused::Spent) when the blob is spent, and a `singleUse`
    /// blob spent with it. One transaction, audited.
    #[allow(clippy::too_many_arguments)]
    pub fn guacamole_json_sign_in(
        &mut self,
        sign_in: &SignIn,
        blob: &Blob,
        targets: &[Connected],
        joins: &[(String, super::Join)],
        refused: &BTreeMap<String, String>,
        now: i64,
    ) -> Result<std::result::Result<Token, super::Refused>> {
        let token = Token::generate();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if spent(&tx, &blob.mark, now)? {
            return Ok(Err(super::Refused::Spent));
        }
        if blob.single_use {
            let until = blob
                .expires_at
                .ok_or_else(|| anyhow::anyhow!("a singleUse blob without its expires"))?;
            // Once, of two posts at once to two nodes: the second's insert waits for the first's,
            // and finds its row.
            tx.execute(
                "DELETE FROM guacamole_json_spent WHERE blob_sha256 = ?1 AND expires_at <= ?2",
                params![blob.mark.to_vec(), now],
            )?;
            let first = tx.execute(
                "INSERT INTO guacamole_json_spent (blob_sha256, expires_at) VALUES (?1, ?2) \
                 ON CONFLICT (blob_sha256) DO NOTHING",
                params![blob.mark.to_vec(), until],
            )?;
            if first == 0 {
                return Ok(Err(super::Refused::Spent));
            }
        }
        tx.execute(
            "INSERT INTO guacamole_json_sign_ins (id, username, key_id, address, token_sha256, \
               created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                sign_in.id,
                sign_in.username,
                sign_in.key_id,
                sign_in.address,
                hash(token.expose()),
                sign_in.created_at,
                sign_in.expires_at
            ],
        )?;
        tx.execute(
            "INSERT INTO guacamole_json_blobs (sign_in, blob_sha256, expires_at) \
             VALUES (?1, ?2, ?3)",
            params![sign_in.id, blob.mark.to_vec(), blob.expires_at],
        )?;
        let mut connections = BTreeMap::new();
        for Connected {
            connection,
            target,
            id,
            single_use,
        } in targets
        {
            anyhow::ensure!(
                target
                    .sandbox
                    .as_ref()
                    .is_some_and(|s| s.owner == sign_in.id),
                "{} isn't the sign-in's target",
                target.name
            );
            anyhow::ensure!(
                !single_use || blob.expires_at.is_some(),
                "a singleUse connection of a blob without its expires"
            );
            crate::inventory::upsert(&tx, target, &[], None, Source::GuacamoleJson, now)?;
            tx.execute(
                "INSERT INTO guacamole_json_targets (target, sign_in, connection) \
                 VALUES (?1, ?2, ?3)",
                params![target.name, sign_in.id, connection],
            )?;
            tx.execute(
                "INSERT INTO guacamole_json_target_uses (target, sign_in, join_id, single_use) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![target.name, sign_in.id, id, i64::from(*single_use)],
            )?;
            connections.insert(connection.clone(), target.name.clone());
        }
        let mut joined = BTreeMap::new();
        for (connection, join) in joins {
            tx.execute(
                "INSERT INTO guacamole_json_joins (sign_in, connection, join_id, read_only) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![sign_in.id, connection, join.id, i64::from(join.read_only)],
            )?;
            joined.insert(connection.clone(), join.note());
        }
        let event = Event::GuacamoleJsonSignedIn {
            address: sign_in.address.clone(),
            username: sign_in.username.clone(),
            key: sign_in.key_id.clone(),
            connections,
            joins: joined,
            refused: refused.clone(),
        };
        audit::append(&tx, &sign_in.id, &sign_in.id, &event, now)?;
        tx.commit()?;
        Ok(Ok(token))
    }

    /// Whether the blob of `mark` is spent at `now`: it is refused until its `expires`.
    pub fn guacamole_json_spent(&self, mark: &[u8; 32], now: i64) -> Result<bool> {
        spent(&self.conn, mark, now)
    }

    /// Opens sign-in `owner`'s target `target`, if it may open: a `singleUse` connection once,
    /// its blob spent as it does. A target that isn't a JSON sign-in's opens as any target.
    pub fn guacamole_json_open(
        &mut self,
        target: &str,
        now: i64,
    ) -> Result<std::result::Result<(), NotOpened>> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // A single-use connection's: whether it opened, and its blob's mark and expires.
        let found: Option<(bool, Option<Vec<u8>>, Option<i64>)> = tx
            .query_row(
                "SELECT t.spent_at IS NOT NULL, b.blob_sha256, b.expires_at \
                 FROM guacamole_json_target_uses t \
                 LEFT JOIN guacamole_json_blobs b ON b.sign_in = t.sign_in \
                 WHERE t.target = ?1 AND t.single_use <> 0",
                params![target],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((opened, mark, until)) = found else {
            return Ok(Ok(()));
        };
        // Once, of two opens at once through two nodes: the second's update waits for the
        // first's, and finds it spent.
        let first = !opened
            && tx.execute(
                "UPDATE guacamole_json_target_uses SET spent_at = ?2 \
                 WHERE target = ?1 AND spent_at IS NULL",
                params![target, now],
            )? == 1;
        if !first {
            return Ok(Err(NotOpened::Spent));
        }
        if let (Some(mark), Some(until)) = (mark, until) {
            let mark: [u8; 32] = mark
                .try_into()
                .map_err(|_| anyhow::anyhow!("a blob's mark isn't 32 bytes"))?;
            spend(&tx, &mark, until)?;
        }
        tx.commit()?;
        Ok(Ok(()))
    }

    /// The session that sign-in `joiner`'s connection `connection` joins at `now`, and its kind
    /// (`terminal`, `desktop`): the newest open on a target of a live sign-in of the joiner's key
    /// whose connection has the `id` it joins. `None` when `connection` isn't one of its joins.
    pub fn guacamole_json_join(
        &self,
        joiner: &str,
        connection: &str,
        now: i64,
    ) -> Result<Option<std::result::Result<(String, String), NoJoin>>> {
        let Some(id): Option<String> = self
            .conn
            .prepare_cached(
                "SELECT join_id FROM guacamole_json_joins WHERE sign_in = ?1 AND connection = ?2",
            )?
            .query_row(params![joiner, connection], |r| r.get(0))
            .optional()?
        else {
            return Ok(None);
        };
        let session = self
            .conn
            .prepare_cached(&format!(
                "SELECT t.session, o.kind {JOINED} JOIN open_sessions o ON o.session = t.session \
                 WHERE {LIVE} AND j.connection = ?3 ORDER BY o.opened_seq DESC LIMIT 1"
            ))?
            .query_row(params![joiner, now, connection], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        Ok(Some(session.ok_or(NoJoin::NotOpen(id))))
    }

    /// Whether sign-in `joiner` joins a session on `target` that sign-in `owner` opened: one of
    /// its joins names the `id` of that target's connection, and both are live sign-ins of the
    /// same key.
    pub fn guacamole_json_joins(
        &self,
        joiner: &str,
        target: &str,
        owner: &str,
        now: i64,
    ) -> Result<bool> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT 1 {JOINED} WHERE {LIVE} AND t.target = ?3 AND a.id = ?4 LIMIT 1"
            ))?
            .query_row(params![joiner, now, target, owner], |r| r.get::<_, i64>(0))
            .optional()?
            .is_some())
    }

    /// Sign-in `id`'s joins: each connection's name and its join.
    pub fn guacamole_json_joins_of(&self, id: &str) -> Result<Vec<(String, super::Join)>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT connection, join_id, read_only FROM guacamole_json_joins \
                 WHERE sign_in = ?1 ORDER BY connection",
            )?
            .query_map(params![id], |r| {
                Ok((
                    r.get(0)?,
                    super::Join {
                        id: r.get(1)?,
                        read_only: r.get::<_, i64>(2)? != 0,
                    },
                ))
            })?
            .collect::<crate::db::Result<_>>()?)
    }

    /// Spends `token`, if it names a sign-in whose token is unspent, younger than
    /// [`TOKEN_TTL_S`] and unexpired at `now`: the browser session's cookie that takes its place,
    /// and the sign-in. Else why it opens nothing; a token is spent at its first use either way.
    pub fn guacamole_json_redeem(
        &mut self,
        token: &str,
        now: i64,
    ) -> Result<std::result::Result<(Token, SignIn), NotRedeemed>> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let found = tx
            .query_row(
                "SELECT id, username, key_id, address, created_at, expires_at, \
                   token_spent_at IS NOT NULL, ended_at IS NOT NULL \
                 FROM guacamole_json_sign_ins WHERE token_sha256 = ?1",
                params![hash(token)],
                |r| Ok((sign_in(r)?, r.get::<_, bool>(6)?, r.get::<_, bool>(7)?)),
            )
            .optional()?;
        let Some((found, spent, ended)) = found else {
            return Ok(Err(NotRedeemed::Unknown));
        };
        if spent {
            return Ok(Err(NotRedeemed::Spent));
        }
        let cookie = Token::generate();
        let live = !ended && found.expires_at > now && now < found.created_at + TOKEN_TTL_S;
        tx.execute(
            "UPDATE guacamole_json_sign_ins SET token_spent_at = ?2, session_sha256 = ?3 \
             WHERE id = ?1",
            params![found.id, now, live.then(|| hash(cookie.expose()).to_vec())],
        )?;
        tx.commit()?;
        Ok(if live {
            Ok((cookie, found))
        } else {
            Err(NotRedeemed::Expired)
        })
    }

    /// The JSON sign-in whose browser session's cookie is `cookie`, if it is valid at `now`, as
    /// a login session: its id is the sign-in's, its user the sign-in's principal.
    pub fn guacamole_json_session(&self, cookie: &str, now: i64) -> Result<Option<LoginSession>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "{SIGN_IN} WHERE session_sha256 = ?1 AND expires_at > ?2"
            ))?
            .query_row(params![hash(cookie), now], sign_in)
            .optional()?
            .map(|s| LoginSession {
                id: s.id.clone(),
                user_id: s.id,
                method: METHOD.to_owned(),
                created_at: s.created_at,
                expires_at: s.expires_at,
            }))
    }

    /// The sign-in `id`, whatever its state.
    pub fn guacamole_json_find(&self, id: &str) -> Result<Option<SignIn>> {
        Ok(self
            .conn
            .prepare_cached(&format!("{SIGN_IN} WHERE id = ?1"))?
            .query_row(params![id], sign_in)
            .optional()?)
    }

    /// The connections' names of sign-in `id`'s targets, by target.
    pub fn guacamole_json_connections(&self, id: &str) -> Result<BTreeMap<String, String>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT target, connection FROM guacamole_json_targets WHERE sign_in = ?1",
            )?
            .query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<crate::db::Result<_>>()?)
    }

    /// Which of `ids` (JSON sign-ins') are live at `now`: signed in by their token, unexpired.
    pub fn guacamole_json_live(
        &self,
        ids: &std::collections::HashSet<String>,
        now: i64,
    ) -> Result<std::collections::HashSet<String>> {
        let mut live = std::collections::HashSet::new();
        for id in ids.iter().filter(|id| super::is_sign_in(id)) {
            let found: Option<i64> = self
                .conn
                .prepare_cached(
                    "SELECT 1 FROM guacamole_json_sign_ins \
                     WHERE id = ?1 AND expires_at > ?2 AND session_sha256 IS NOT NULL",
                )?
                .query_row(params![id, now], |r| r.get(0))
                .optional()?;
            if found.is_some() {
                live.insert(id.clone());
            }
        }
        Ok(live)
    }

    /// Ends the sign-in whose browser session's cookie is `cookie` (`signed_out`): its
    /// targets' names, which go with it; `None` when no sign-in has that cookie.
    pub fn guacamole_json_sign_out(
        &mut self,
        cookie: &str,
        now: i64,
    ) -> Result<Option<Vec<String>>> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let found: Option<(String, String)> = tx
            .query_row(
                "SELECT id, address FROM guacamole_json_sign_ins \
                 WHERE session_sha256 = ?1 AND ended_at IS NULL",
                params![hash(cookie)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some(found) = found else {
            return Ok(None);
        };
        let targets = ended(&tx, &[found], "signed_out", now)?;
        tx.commit()?;
        Ok(Some(targets))
    }

    /// Ends every sign-in expired at `now`, and every one whose token went unspent for
    /// [`TOKEN_TTL_S`] (`expired`): the names of their targets, which went with them.
    pub fn guacamole_json_purge(&mut self, now: i64) -> Result<Vec<String>> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let gone: Vec<(String, String)> = tx
            .prepare(
                "SELECT id, address FROM guacamole_json_sign_ins WHERE ended_at IS NULL \
                 AND (expires_at <= ?1 OR (session_sha256 IS NULL AND created_at + ?2 <= ?1)) \
                 ORDER BY id",
            )?
            .query_map(params![now, TOKEN_TTL_S], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<crate::db::Result<_>>()?;
        let targets = ended(&tx, &gone, "expired", now)?;
        tx.execute(
            "DELETE FROM guacamole_json_sign_ins WHERE ended_at <= ?1",
            params![now - KEPT_S],
        )?;
        tx.execute(
            "DELETE FROM guacamole_json_spent WHERE expires_at <= ?1",
            params![now],
        )?;
        tx.commit()?;
        Ok(targets)
    }
}

/// A joiner's joins (`j`), the joiner (`b`), the targets whose connection has the `id` they join
/// (`t`) and those targets' sign-ins (`a`), as [`LIVE`] keeps them.
const JOINED: &str = "FROM guacamole_json_joins j \
     JOIN guacamole_json_sign_ins b ON b.id = j.sign_in \
     JOIN guacamole_json_target_uses t ON t.join_id = j.join_id \
     JOIN guacamole_json_sign_ins a ON a.id = t.sign_in";

/// [`JOINED`]'s rows of joiner `?1`, live at `?2`, and of live sign-ins of its key alone: ids
/// belong to their key.
const LIVE: &str = "j.sign_in = ?1 AND b.ended_at IS NULL AND b.expires_at > ?2 \
     AND b.session_sha256 IS NOT NULL \
     AND a.ended_at IS NULL AND a.expires_at > ?2 AND a.key_id = b.key_id";

/// Whether the blob of `mark` is spent at `now`.
fn spent(conn: &crate::db::Connection, mark: &[u8; 32], now: i64) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM guacamole_json_spent WHERE blob_sha256 = ?1 AND expires_at > ?2",
            params![mark.to_vec(), now],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .is_some())
}

/// Spends the blob of `mark` until `until` (Unix seconds).
fn spend(conn: &crate::db::Connection, mark: &[u8; 32], until: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO guacamole_json_spent (blob_sha256, expires_at) VALUES (?1, ?2) \
         ON CONFLICT (blob_sha256) DO UPDATE SET expires_at = excluded.expires_at",
        params![mark.to_vec(), until],
    )?;
    Ok(())
}

const SIGN_IN: &str = "SELECT id, username, key_id, address, created_at, expires_at \
                       FROM guacamole_json_sign_ins";

fn sign_in(r: &crate::db::Row<'_>) -> crate::db::Result<SignIn> {
    Ok(SignIn {
        id: r.get(0)?,
        username: r.get(1)?,
        key_id: r.get(2)?,
        address: r.get(3)?,
        created_at: r.get(4)?,
        expires_at: r.get(5)?,
    })
}
