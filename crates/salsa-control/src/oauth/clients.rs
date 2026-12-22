//! Hosted MCP clients, their grants and the grants' refresh tokens, in the store
//! (store version 7).
//!
//! - **A client** is `registered` (by `salsa client add`: its `client_id` is a name, its redirect
//!   URIs the admin's) or `cimd` (its `client_id` an HTTPS URL whose document is fetched at each
//!   authorization request, its row made at its first consent). Each has an id `mc-` + 24 hex.
//! - **A grant** is a user's consent to a client, one per (user, client), with an id `g-` + 24
//!   hex. Revoking it deletes it and its refresh tokens.
//! - **Refresh tokens** are stored only as their SHA-256 ([`super::refresh`]).
//!
//! The CLIs' changes are audited as `cli:UID` ([`Store::audited_as`]); a user's consent and its
//! revocation as the user, a replay's as the client principal.

use crate::db::{OptionalExtension, params};
use anyhow::Result;
pub use salsa_ipc::keys::{Precondition, composite};

use super::client_token::Subject;
use crate::audit::{self, Event};
use crate::store::Store;

/// The most redirect URIs a client has.
pub const MAX_REDIRECT_URIS: usize = 10;
/// A client's display name's length range, in characters.
pub const NAME_CHARS: std::ops::RangeInclusive<usize> = 1..=100;

/// How a client's identity is known (`actor_assurance`), fixed per
/// authorization: `loopback` for a loopback redirect URI whatever the client, else the client's
/// kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Assurance {
    Cimd,
    Registered,
    Loopback,
}

impl Assurance {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cimd => "cimd",
            Self::Registered => "registered",
            Self::Loopback => "loopback",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "cimd" => Self::Cimd,
            "registered" => Self::Registered,
            "loopback" => Self::Loopback,
            _ => return None,
        })
    }

    /// An authorization's assurance: `loopback` for a loopback redirect, else the kind's.
    pub fn of(kind: ClientKind, loopback: bool) -> Self {
        match (loopback, kind) {
            (true, _) => Self::Loopback,
            (false, ClientKind::Registered) => Self::Registered,
            (false, ClientKind::Cimd) => Self::Cimd,
        }
    }
}

/// A client's kind, told apart by whether its `client_id` starts with `https://`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ClientKind {
    Registered,
    Cimd,
}

impl ClientKind {
    pub fn of(client_id: &str) -> Self {
        if client_id.starts_with("https://") {
            Self::Cimd
        } else {
            Self::Registered
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Registered => "registered",
            Self::Cimd => "cimd",
        }
    }
}

/// A client, as the store holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    /// `mc-` + 24 lowercase hex.
    pub id: String,
    pub client_id: String,
    pub kind: ClientKind,
    pub name: String,
    /// A registered client's, in the admin's order; empty for a CIMD client.
    pub redirect_uris: Vec<String>,
    /// Whether its grants get refresh tokens.
    pub refresh: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

/// A grant, with its client, as the grants API lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    /// `g-` + 24 lowercase hex.
    pub id: String,
    pub user_id: String,
    /// The client's `mc-…` id.
    pub client: String,
    pub client_id: String,
    pub name: String,
    pub kind: ClientKind,
    pub assurance: Assurance,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    /// The targets the consent narrowed it to, sorted: `None` for every target the user may use.
    pub targets: Option<Vec<String>>,
}

impl Grant {
    /// The client principal's id: `mc-…/for:u-…`.
    pub fn principal(&self) -> String {
        composite(&self.client, &self.user_id)
    }

    /// Whom a client token on this grant acts for, at `assurance`.
    pub fn subject(&self, assurance: Assurance) -> Subject {
        Subject {
            user: self.user_id.clone(),
            client_id: self.client_id.clone(),
            client: self.client.clone(),
            grant: self.id.clone(),
            assurance,
        }
    }
}

/// Why a grant was revoked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revocation {
    /// Its user, from Connected apps.
    User,
    /// A replayed code or refresh token.
    Replay,
}

impl Revocation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Replay => "replay",
        }
    }
}

/// A client's settings, as `admin_client_put` takes them: `{name, redirect_uris}`.
pub fn client_settings(c: &Client) -> serde_json::Value {
    serde_json::json!({"name": c.name, "redirect_uris": c.redirect_uris})
}

/// A client's tag: a hash of its id, `client_id`, settings and last change (a CIMD client's
/// changes at each consent, which may rename it).
pub fn client_etag(c: &Client) -> String {
    crate::settings::etag(&serde_json::json!({
        "id": c.id,
        "client_id": c.client_id,
        "settings": client_settings(c),
        "refresh": c.refresh,
        "updated_at": c.updated_at,
    }))
}

/// What [`Store::put_client`] did.
#[derive(Debug)]
pub enum ClientPut {
    Created(Client),
    Replaced(Client),
}

/// Why [`Store::put_client`] or [`Store::delete_client`] wrote nothing.
#[derive(Debug, PartialEq, Eq)]
pub enum ClientRefusal {
    /// `If-None-Match: *`, and a client has the `client_id`.
    Exists,
    /// `If-Match`, and no client has the `client_id`.
    NotFound,
    /// `If-Match` with a tag that isn't the client's.
    Stale,
    /// A replace of a CIMD client, whose metadata is its document's.
    Cimd,
}

/// Why `add_client` refused.
#[derive(Debug)]
pub enum AddClientError {
    /// A client with this `client_id` exists.
    Exists(String),
    Store(anyhow::Error),
}

impl std::fmt::Display for AddClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exists(name) => write!(f, "a client {name} exists; remove it first"),
            Self::Store(e) => write!(f, "{e:#}"),
        }
    }
}

impl std::error::Error for AddClientError {}

impl From<crate::db::Error> for AddClientError {
    fn from(e: crate::db::Error) -> Self {
        Self::Store(e.into())
    }
}

/// A display name: 1–100 characters, none of them a control character.
pub fn check_display_name(name: &str) -> Result<(), String> {
    if !NAME_CHARS.contains(&name.chars().count()) || name.chars().any(char::is_control) {
        return Err(format!(
            "the display name {name:?} must be 1–100 characters, with no control character"
        ));
    }
    Ok(())
}

fn new_client_id() -> String {
    salsa_ipc::random_id::<12>("mc-")
}

fn new_grant_id() -> String {
    salsa_ipc::random_id::<12>("g-")
}

const CLIENT_COLUMNS: &str =
    "c.id, c.client_id, c.kind, c.name, c.redirect_uris, c.refresh, c.created_at, c.updated_at";

fn bad(i: usize, what: &str) -> crate::db::Error {
    crate::db::Error::FromSqlConversionFailure(
        i,
        crate::db::types::Type::Text,
        format!("an unknown {what}").into(),
    )
}

fn kind_at(row: &crate::db::Row<'_>, i: usize) -> crate::db::Result<ClientKind> {
    match row.get::<_, String>(i)?.as_str() {
        "registered" => Ok(ClientKind::Registered),
        "cimd" => Ok(ClientKind::Cimd),
        _ => Err(bad(i, "client kind")),
    }
}

fn assurance_at(row: &crate::db::Row<'_>, i: usize) -> crate::db::Result<Assurance> {
    Assurance::parse(&row.get::<_, String>(i)?).ok_or_else(|| bad(i, "assurance"))
}

/// A client from a row of [`CLIENT_COLUMNS`].
fn client_of(row: &crate::db::Row<'_>) -> crate::db::Result<Client> {
    let uris: String = row.get(4)?;
    Ok(Client {
        id: row.get(0)?,
        client_id: row.get(1)?,
        kind: kind_at(row, 2)?,
        name: row.get(3)?,
        redirect_uris: serde_json::from_str(&uris).map_err(|_| bad(4, "redirect_uris"))?,
        refresh: row.get::<_, i64>(5)? != 0,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

/// Grants with their clients' `client_id`, name and kind; a query adds its `WHERE`.
const GRANTS: &str = "SELECT g.id, g.user_id, g.client, c.client_id, c.name, c.kind, g.assurance, \
    g.created_at, g.last_used_at, g.targets FROM oauth_grants g JOIN oauth_clients c ON c.id = g.client";

/// A grant from a row of [`GRANTS`].
fn grant_of(row: &crate::db::Row<'_>) -> crate::db::Result<Grant> {
    Ok(Grant {
        id: row.get(0)?,
        user_id: row.get(1)?,
        client: row.get(2)?,
        client_id: row.get(3)?,
        name: row.get(4)?,
        kind: kind_at(row, 5)?,
        assurance: assurance_at(row, 6)?,
        created_at: row.get(7)?,
        last_used_at: row.get(8)?,
        targets: row
            .get::<_, Option<String>>(9)?
            .map(|t| serde_json::from_str(&t).map_err(|_| bad(9, "targets")))
            .transpose()?,
    })
}

/// The client whose `column` is `value`, on a connection.
fn client_in(conn: &crate::db::Connection, column: &str, value: &str) -> Result<Option<Client>> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT {CLIENT_COLUMNS} FROM oauth_clients c WHERE c.{column} = ?1"
        ))?
        .query_row(params![value], client_of)
        .optional()?)
}

/// Inserts the registered client `client_id` with its display name and redirect URIs (checked by
/// the caller), on a connection inside a write transaction: its `mc-…` id.
fn insert_registered(
    conn: &crate::db::Connection,
    client_id: &str,
    name: &str,
    redirect_uris: &[String],
    now: i64,
) -> Result<String> {
    let id = new_client_id();
    conn.execute(
        "INSERT INTO oauth_clients (id, client_id, kind, name, redirect_uris, refresh, \
           created_at, updated_at) VALUES (?1, ?2, 'registered', ?3, ?4, 1, ?5, ?5)",
        params![
            id,
            client_id,
            name,
            serde_json::to_string(redirect_uris)?,
            now
        ],
    )?;
    Ok(id)
}

/// The grants of the client `id` (its `mc-…` id), oldest first, on a connection.
fn client_grants(conn: &crate::db::Connection, id: &str) -> Result<Vec<Grant>> {
    Ok(conn
        .prepare_cached(&format!(
            "{GRANTS} WHERE g.client = ?1 ORDER BY g.created_at, g.rowid"
        ))?
        .query_map(params![id], grant_of)?
        .collect::<crate::db::Result<_>>()?)
}

/// The grant `?1`, with its client.
/// Deletes grant `grant` (its refresh tokens go with it) and audits it, on a connection inside a
/// write transaction: the client principal for a replay, else the user, is the actor.
pub(crate) fn delete_grant(
    conn: &crate::db::Connection,
    grant: &Grant,
    reason: Revocation,
    now: i64,
) -> Result<()> {
    conn.execute("DELETE FROM oauth_grants WHERE id = ?1", params![grant.id])?;
    let actor = match reason {
        Revocation::User => grant.user_id.clone(),
        Revocation::Replay => grant.principal(),
    };
    let event = Event::ConsentRevoked {
        client: grant.client.clone(),
        client_id: grant.client_id.clone(),
        reason: reason.as_str(),
    };
    audit::append(conn, &actor, &grant.id, &event, now)?;
    Ok(())
}

/// [`Store::touch_grant`], on a connection.
pub(crate) fn touch_grant(
    conn: &crate::db::Connection,
    id: &str,
    assurance: Assurance,
    now: i64,
) -> Result<()> {
    conn.prepare_cached("UPDATE oauth_grants SET last_used_at = ?2, assurance = ?3 WHERE id = ?1")?
        .execute(params![id, now, assurance.as_str()])?;
    Ok(())
}

pub(crate) fn grant_by_id(conn: &crate::db::Connection, id: &str) -> Result<Option<Grant>> {
    Ok(conn
        .prepare_cached(&format!("{GRANTS} WHERE g.id = ?1"))?
        .query_row(params![id], grant_of)
        .optional()?)
}

impl Store {
    /// Adds a registered client (`salsa client add`): `name` (its `client_id`), its display name
    /// and redirect URIs, all checked by the caller. Its `mc-…` id.
    pub fn add_client(
        &mut self,
        name: &str,
        display_name: &str,
        redirect_uris: &[String],
        now: i64,
    ) -> Result<String, AddClientError> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        if tx
            .query_row(
                "SELECT 1 FROM oauth_clients WHERE client_id = ?1",
                params![name],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
        {
            return Err(AddClientError::Exists(name.to_owned()));
        }
        let id = insert_registered(&tx, name, display_name, redirect_uris, now)
            .map_err(AddClientError::Store)?;
        let event = Event::ClientAdded {
            client_id: name.to_owned(),
            name: display_name.to_owned(),
            redirect_uris: redirect_uris.to_vec(),
        };
        audit::append_as(self.actor.as_deref(), &tx, &id, &event, now)
            .map_err(AddClientError::Store)?;
        tx.commit()?;
        Ok(id)
    }

    /// Removes the client `client_id` (a name or a CIMD URL), its grants and their refresh
    /// tokens: how many grants went, or `None` when there is no such client.
    pub fn remove_client(&mut self, client_id: &str, now: i64) -> Result<Option<u64>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let Some(id): Option<String> = tx
            .query_row(
                "SELECT id FROM oauth_clients WHERE client_id = ?1",
                params![client_id],
                |r| r.get(0),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let grants: i64 = tx.query_row(
            "SELECT count(*) FROM oauth_grants WHERE client = ?1",
            params![id],
            |r| r.get(0),
        )?;
        tx.execute("DELETE FROM oauth_clients WHERE id = ?1", params![id])?;
        let event = Event::ClientRemoved {
            client_id: client_id.to_owned(),
            grants: grants as u64,
        };
        audit::append_as(self.actor.as_deref(), &tx, &id, &event, now)?;
        tx.commit()?;
        Ok(Some(grants as u64))
    }

    /// `admin_client_put`: pre-registers the client `client_id` (a
    /// name) with `name` and `redirect_uris` (all checked by the caller) for `If-None-Match: *`,
    /// or replaces a registered client's name and redirect URIs for `If-Match`, in one transaction
    /// with the precondition's check, audited as `actor` (`client.added`, or `client.changed`).
    /// A replace keeps the id and the grants; a CIMD client's are its document's.
    pub fn put_client(
        &mut self,
        client_id: &str,
        name: &str,
        redirect_uris: &[String],
        precondition: &Precondition,
        actor: &str,
        now: i64,
    ) -> Result<Result<ClientPut, ClientRefusal>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let current = client_in(&tx, "client_id", client_id)?;
        let (id, event) = match (precondition, current) {
            (Precondition::Absent, Some(_)) => return Ok(Err(ClientRefusal::Exists)),
            (Precondition::Absent, None) => {
                let id = insert_registered(&tx, client_id, name, redirect_uris, now)?;
                let event = Event::ClientAdded {
                    client_id: client_id.to_owned(),
                    name: name.to_owned(),
                    redirect_uris: redirect_uris.to_vec(),
                };
                (id, event)
            }
            (_, None) => return Ok(Err(ClientRefusal::NotFound)),
            (precondition, Some(before)) => {
                if let Precondition::Etag(tag) = precondition
                    && *tag != client_etag(&before)
                {
                    return Ok(Err(ClientRefusal::Stale));
                }
                if before.kind == ClientKind::Cimd {
                    return Ok(Err(ClientRefusal::Cimd));
                }
                tx.execute(
                    "UPDATE oauth_clients SET name = ?2, redirect_uris = ?3, updated_at = ?4 \
                     WHERE id = ?1",
                    params![before.id, name, serde_json::to_string(redirect_uris)?, now],
                )?;
                let event = Event::ClientChanged {
                    client_id: client_id.to_owned(),
                    name: name.to_owned(),
                    redirect_uris: redirect_uris.to_vec(),
                };
                (before.id, event)
            }
        };
        let created = matches!(event, Event::ClientAdded { .. });
        audit::append(&tx, actor, &id, &event, now)?;
        let written = client_in(&tx, "id", &id)?
            .ok_or_else(|| anyhow::anyhow!("client {client_id} wasn't written"))?;
        tx.commit()?;
        Ok(Ok(if created {
            ClientPut::Created(written)
        } else {
            ClientPut::Replaced(written)
        }))
    }

    /// `admin_client_delete`: removes the client `client_id` (a name
    /// or a CIMD URL) if `precondition` holds (`If-Match`), with its grants and their refresh
    /// tokens, audited as `actor` (`client.removed`), in one transaction with the check. The
    /// client and the grants that went: their tokens are refused from their next request, and
    /// the caller closes their sessions.
    pub fn delete_client(
        &mut self,
        client_id: &str,
        precondition: &Precondition,
        actor: &str,
        now: i64,
    ) -> Result<Result<(Client, Vec<Grant>), ClientRefusal>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let Some(before) = client_in(&tx, "client_id", client_id)? else {
            return Ok(Err(ClientRefusal::NotFound));
        };
        match precondition {
            Precondition::Absent => return Ok(Err(ClientRefusal::Exists)),
            Precondition::Etag(tag) if *tag != client_etag(&before) => {
                return Ok(Err(ClientRefusal::Stale));
            }
            _ => {}
        }
        let grants = client_grants(&tx, &before.id)?;
        tx.execute(
            "DELETE FROM oauth_clients WHERE id = ?1",
            params![before.id],
        )?;
        let event = Event::ClientRemoved {
            client_id: client_id.to_owned(),
            grants: grants.len() as u64,
        };
        audit::append(&tx, actor, &before.id, &event, now)?;
        tx.commit()?;
        Ok(Ok((before, grants)))
    }

    /// The grants of the client `id` (its `mc-…` id), oldest first.
    pub fn client_grants(&self, id: &str) -> Result<Vec<Grant>> {
        client_grants(&self.conn, id)
    }

    /// Every grant, of every user and client, oldest first.
    pub fn all_grants(&self) -> Result<Vec<Grant>> {
        Ok(self
            .conn
            .prepare_cached(&format!("{GRANTS} ORDER BY g.created_at, g.rowid"))?
            .query_map([], grant_of)?
            .collect::<crate::db::Result<_>>()?)
    }

    /// Every client with how many grants it has, sorted by `client_id`.
    pub fn list_clients(&self) -> Result<Vec<(Client, u64)>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {CLIENT_COLUMNS}, (SELECT count(*) FROM oauth_grants g WHERE g.client = c.id) \
                 FROM oauth_clients c ORDER BY c.client_id"
            ))?
            .query_map([], |r| Ok((client_of(r)?, r.get::<_, i64>(8)? as u64)))?
            .collect::<crate::db::Result<_>>()?)
    }

    /// The client whose `client_id` is `client_id`.
    pub fn client(&self, client_id: &str) -> Result<Option<Client>> {
        self.client_where("client_id", client_id)
    }

    /// The client whose id is `id` (`mc-…`).
    pub fn client_by_id(&self, id: &str) -> Result<Option<Client>> {
        self.client_where("id", id)
    }

    /// The client whose `column` is `value`.
    fn client_where(&self, column: &str, value: &str) -> Result<Option<Client>> {
        client_in(&self.conn, column, value)
    }

    /// A CIMD client's row at a consent: made at its first, its name and refresh flag updated at
    /// each later one. Its `mc-…` id.
    pub fn upsert_cimd_client(
        &mut self,
        client_id: &str,
        name: &str,
        refresh: bool,
        now: i64,
    ) -> Result<String> {
        Ok(self.conn.query_row(
            "INSERT INTO oauth_clients (id, client_id, kind, name, redirect_uris, refresh, \
               created_at, updated_at) VALUES (?1, ?2, 'cimd', ?3, '[]', ?4, ?5, ?5) \
             ON CONFLICT (client_id) DO UPDATE SET name = excluded.name, \
               refresh = excluded.refresh, updated_at = excluded.updated_at \
             RETURNING id",
            params![new_client_id(), client_id, name, refresh as i64, now],
            |r| r.get(0),
        )?)
    }

    /// User `user`'s grant to client `client` (its `mc-…` id), if they have one.
    pub fn grant_of(&self, user: &str, client: &str) -> Result<Option<Grant>> {
        Ok(self
            .conn
            .prepare_cached(&format!("{GRANTS} WHERE g.user_id = ?1 AND g.client = ?2"))?
            .query_row(params![user, client], grant_of)
            .optional()?)
    }

    /// An `allow`: user `user`'s grant to client `client`, made at the first (audited
    /// `consent.granted`), its assurance updated at a later one. Either way its targets become
    /// `targets` (sorted), or every target the user may use when `None`; a changed scope isn't a
    /// new grant. The grant, and whether it is new.
    pub fn consent(
        &mut self,
        user: &str,
        client: &str,
        assurance: Assurance,
        targets: Option<&[String]>,
        now: i64,
    ) -> Result<(Grant, bool)> {
        let targets = targets
            .map(|t| {
                let mut t = t.to_vec();
                t.sort();
                serde_json::to_string(&t)
            })
            .transpose()?;
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT id FROM oauth_grants WHERE user_id = ?1 AND client = ?2",
                params![user, client],
                |r| r.get(0),
            )
            .optional()?;
        let new = existing.is_none();
        let id = match existing {
            Some(id) => {
                tx.execute(
                    "UPDATE oauth_grants SET assurance = ?2, targets = ?3 WHERE id = ?1",
                    params![id, assurance.as_str(), targets],
                )?;
                id
            }
            None => {
                let id = new_grant_id();
                tx.execute(
                    "INSERT INTO oauth_grants (id, user_id, client, assurance, created_at, \
                       targets) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![id, user, client, assurance.as_str(), now, targets],
                )?;
                id
            }
        };
        let grant = grant_by_id(&tx, &id)?
            .ok_or_else(|| anyhow::anyhow!("grant {id} vanished in its own transaction"))?;
        if new {
            let event = Event::ConsentGranted {
                client: grant.client.clone(),
                client_id: grant.client_id.clone(),
                assurance: assurance.as_str(),
            };
            audit::append(&tx, user, &grant.id, &event, now)?;
        }
        tx.commit()?;
        Ok((grant, new))
    }

    /// The grant `id` when it is of user `user` and client `client` (its `mc-…` id), and the user
    /// exists and isn't turned off: a code's and a client token's last check.
    pub fn live_grant(&self, id: &str, user: &str, client: &str) -> Result<Option<Grant>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "{GRANTS} WHERE g.id = ?1 AND g.user_id = ?2 AND g.client = ?3 \
                 AND EXISTS (SELECT 1 FROM users u WHERE u.id = g.user_id) \
                 AND NOT EXISTS (SELECT 1 FROM disabled_users d WHERE d.user_id = g.user_id)"
            ))?
            .query_row(params![id, user, client], grant_of)
            .optional()?)
    }

    /// A token issued on grant `id`: its `last_used_at`, and the authorization's assurance.
    pub fn touch_grant(&mut self, id: &str, assurance: Assurance, now: i64) -> Result<()> {
        touch_grant(&self.conn, id, assurance, now)
    }

    /// User `user`'s grants, newest first.
    pub fn user_grants(&self, user: &str) -> Result<Vec<Grant>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "{GRANTS} WHERE g.user_id = ?1 ORDER BY g.created_at DESC, g.rowid DESC"
            ))?
            .query_map(params![user], grant_of)?
            .collect::<crate::db::Result<_>>()?)
    }

    /// Revokes grant `id`, if it exists and, when `user` is given, is theirs: it and its refresh
    /// tokens are deleted, and the audit log has `consent.revoked`. The grant, or `None`.
    pub fn revoke_grant(
        &mut self,
        id: &str,
        user: Option<&str>,
        reason: Revocation,
        now: i64,
    ) -> Result<Option<Grant>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let Some(grant) = grant_by_id(&tx, id)?.filter(|g| user.is_none_or(|u| g.user_id == u))
        else {
            return Ok(None);
        };
        delete_grant(&tx, &grant, reason, now)?;
        tx.commit()?;
        Ok(Some(grant))
    }
}
