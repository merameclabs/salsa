//! Service principals: agents' identities, in the store. Each has a name
//! (its OAuth `client_id`), a P-256 public key and roles, and may use a target that has one of its
//! roles, as a user may. `salsa principal` manages them; the token endpoint and every agent
//! request read them, with no cache, so a change reaches a running server at its next request.

use crate::db::{OptionalExtension, params};
use anyhow::Result;
use salsa_ipc::keys::Precondition;

use crate::people::AdminRoles;
use crate::store::Store;
use crate::ticket::Jwk;
use crate::validate;

/// A service principal, as the store holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServicePrincipal {
    /// `sp-` + 24 lowercase hex, new at every add.
    pub id: String,
    pub name: String,
    pub jwk: Jwk,
    /// The JWK's RFC 7638 thumbprint.
    pub jkt: String,
    /// Sorted.
    pub roles: Vec<String>,
    pub created_at: i64,
}

/// Why `add_principal` refused.
#[derive(Debug)]
pub enum AddError {
    /// A principal with this name exists.
    Exists(String),
    /// Another principal, named here, has this key.
    KeyTaken(String),
    Store(anyhow::Error),
}

impl std::fmt::Display for AddError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exists(name) => write!(f, "a principal named {name} exists; remove it first"),
            Self::KeyTaken(other) => write!(f, "principal {other} has this key"),
            Self::Store(e) => write!(f, "{e:#}"),
        }
    }
}

impl std::error::Error for AddError {}

impl From<crate::db::Error> for AddError {
    fn from(e: crate::db::Error) -> Self {
        Self::Store(e.into())
    }
}

/// A principal's name: the rule of target names and roles.
pub fn check_name(name: &str) -> Result<(), String> {
    validate::check_role("principal name", name)
}

/// The public key a principal is added with: exactly `{"kty":"EC","crv":"P-256","x","y"}`, with
/// any other member (`d` included) refused.
pub fn parse_jwk(text: &[u8]) -> Result<Jwk, String> {
    let value: serde_json::Value =
        serde_json::from_slice(text).map_err(|e| format!("the JWK isn't JSON: {e}"))?;
    Jwk::from_value(&value).ok_or_else(|| {
        "the JWK must be exactly a P-256 public key: {\"kty\":\"EC\",\"crv\":\"P-256\",\"x\",\"y\"}, \
         with no other member"
            .to_owned()
    })
}

/// What an admin sets of a principal (Agents' access): `PrincipalSettings`, `{"jwk", "roles"}`, members
/// in the schema's order. Its tag is computed over it.
pub fn settings_document(p: &ServicePrincipal) -> serde_json::Value {
    serde_json::json!({"jwk": p.jwk.to_value(), "roles": p.roles})
}

/// A principal's tag: the first 32 hex digits of SHA-256 over [`settings_document`].
pub fn principal_etag(p: &ServicePrincipal) -> String {
    crate::settings::etag(&settings_document(p))
}

/// What [`Store::put_principal`] did.
#[derive(Debug)]
pub enum Put {
    Created(ServicePrincipal),
    Replaced(ServicePrincipal),
}

/// Why [`Store::put_principal`] or [`Store::delete_principal`] wrote nothing.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// `If-None-Match: *`, and a principal has the name.
    Exists,
    /// `If-Match`, and no principal has the name.
    NotFound,
    /// `If-Match` with a tag that isn't the principal's.
    Stale,
    /// Another principal, named here, has the key.
    KeyTaken(String),
    /// A replace with another key: a principal's key never changes.
    KeyChanged,
    /// A sysadmin's change would give or take away a role that makes a kind of admin (admin
    /// roles).
    Reserved(crate::people::Reserved),
}

/// A new principal id: `sp-` + 24 lowercase hex.
fn new_principal_id() -> String {
    salsa_ipc::random_id::<12>("sp-")
}

/// Whether principal `?1` may use target `t`: it has one of the principal's roles.
pub(crate) const PRINCIPAL_ROLES: &str =
    "SELECT pr.role FROM principal_roles pr WHERE pr.principal = ?1";

const COLUMNS: &str = "id, name, jwk, jkt, created_at";

impl Store {
    /// Adds a principal named `name` (checked) with `jwk` and `roles` (checked), in one
    /// transaction: its id.
    pub fn add_principal(
        &mut self,
        name: &str,
        jwk: &Jwk,
        roles: &[String],
        now: i64,
    ) -> Result<String, AddError> {
        let jkt = jwk.thumbprint();
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        if tx
            .query_row(
                "SELECT 1 FROM service_principals WHERE name = ?1",
                params![name],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
        {
            return Err(AddError::Exists(name.to_owned()));
        }
        let id = insert_new(&tx, name, jwk, &jkt, roles, now)
            .map_err(AddError::Store)?
            .map_err(AddError::KeyTaken)?;
        let event = crate::audit::Event::PrincipalAdded {
            name: name.to_owned(),
            roles: roles.to_vec(),
            jkt,
        };
        crate::audit::append_as(self.actor.as_deref(), &tx, &id, &event, now)
            .map_err(AddError::Store)?;
        tx.commit()?;
        Ok(id)
    }

    /// Removes the principal named `name` and its roles; false if there is none.
    pub fn remove_principal(&mut self, name: &str) -> Result<bool> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let id: Option<String> = tx
            .query_row(
                "SELECT id FROM service_principals WHERE name = ?1",
                params![name],
                |r| r.get(0),
            )
            .optional()?;
        let Some(id) = id else { return Ok(false) };
        tx.execute("DELETE FROM service_principals WHERE id = ?1", params![id])?;
        let event = crate::audit::Event::PrincipalRemoved {
            name: name.to_owned(),
        };
        crate::audit::append_as(self.actor.as_deref(), &tx, &id, &event, crate::store::now())?;
        tx.commit()?;
        Ok(true)
    }

    /// `admin_principal_put` (Agents' access): creates the principal `name` with `jwk` and `roles` (both
    /// checked, roles sorted) for `If-None-Match: *`, or replaces its roles for `If-Match`, in one
    /// transaction with the precondition's check, audited as `actor` (`principal.added`, or
    /// `principal.changed`). A replace keeps the id and the key: another key is refused. A
    /// sysadmin's (`sysadmin`: the kinds of admin, `None` for an admin's) is refused when it
    /// gives or takes away a role that makes a kind of admin.
    #[allow(clippy::too_many_arguments)]
    pub fn put_principal(
        &mut self,
        name: &str,
        jwk: &Jwk,
        roles: &[String],
        precondition: &Precondition,
        sysadmin: Option<&AdminRoles>,
        actor: &str,
        now: i64,
    ) -> Result<Result<Put, Refusal>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let current = named(&tx, name)?;
        let jkt = jwk.thumbprint();
        let (id, event) = match (precondition, current) {
            (Precondition::Absent, Some(_)) => return Ok(Err(Refusal::Exists)),
            (Precondition::Absent, None) => {
                if let Some(reserved) = sysadmin.and_then(|kinds| kinds.first_reserved(roles)) {
                    return Ok(Err(Refusal::Reserved(reserved)));
                }
                let id = match insert_new(&tx, name, jwk, &jkt, roles, now)? {
                    Ok(id) => id,
                    Err(other) => return Ok(Err(Refusal::KeyTaken(other))),
                };
                let event = crate::audit::Event::PrincipalAdded {
                    name: name.to_owned(),
                    roles: roles.to_vec(),
                    jkt,
                };
                (id, event)
            }
            (_, None) => return Ok(Err(Refusal::NotFound)),
            (precondition, Some(before)) => {
                if let Precondition::Etag(tag) = precondition
                    && *tag != principal_etag(&before)
                {
                    return Ok(Err(Refusal::Stale));
                }
                if before.jkt != jkt {
                    return Ok(Err(Refusal::KeyChanged));
                }
                let changed = roles
                    .iter()
                    .filter(|r| !before.roles.contains(r))
                    .chain(before.roles.iter().filter(|r| !roles.contains(r)));
                if let Some(reserved) = sysadmin.and_then(|kinds| kinds.first_reserved(changed)) {
                    return Ok(Err(Refusal::Reserved(reserved)));
                }
                tx.execute(
                    "DELETE FROM principal_roles WHERE principal = ?1",
                    params![before.id],
                )?;
                insert_roles(&tx, &before.id, roles)?;
                let event = crate::audit::Event::PrincipalChanged {
                    name: name.to_owned(),
                    roles: roles.to_vec(),
                };
                (before.id, event)
            }
        };
        let created = matches!(event, crate::audit::Event::PrincipalAdded { .. });
        crate::audit::append(&tx, actor, &id, &event, now)?;
        let written =
            named(&tx, name)?.ok_or_else(|| anyhow::anyhow!("principal {name} wasn't written"))?;
        tx.commit()?;
        Ok(Ok(if created {
            Put::Created(written)
        } else {
            Put::Replaced(written)
        }))
    }

    /// `admin_principal_delete` (Agents' access): removes the principal `name` if `precondition` holds
    /// (`If-Match`), audited as `actor` (`principal.removed`), in one transaction with the check:
    /// its id. Its tokens are refused from their next request. A sysadmin's (`sysadmin`: the kinds
    /// of admin, `None` for an admin's) is refused when the principal holds a role that makes a
    /// kind of admin.
    pub fn delete_principal(
        &mut self,
        name: &str,
        precondition: &Precondition,
        sysadmin: Option<&AdminRoles>,
        actor: &str,
        now: i64,
    ) -> Result<Result<String, Refusal>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let Some(before) = named(&tx, name)? else {
            return Ok(Err(Refusal::NotFound));
        };
        match precondition {
            Precondition::Absent => return Ok(Err(Refusal::Exists)),
            Precondition::Etag(tag) if *tag != principal_etag(&before) => {
                return Ok(Err(Refusal::Stale));
            }
            Precondition::Etag(_) | Precondition::Exists => {}
        }
        if let Some(reserved) = sysadmin.and_then(|kinds| kinds.first_reserved(&before.roles)) {
            return Ok(Err(Refusal::Reserved(reserved)));
        }
        tx.execute(
            "DELETE FROM service_principals WHERE id = ?1",
            params![before.id],
        )?;
        let event = crate::audit::Event::PrincipalRemoved {
            name: name.to_owned(),
        };
        crate::audit::append(&tx, actor, &before.id, &event, now)?;
        tx.commit()?;
        Ok(Ok(before.id))
    }

    /// Every principal, sorted by name.
    pub fn list_principals(&self) -> Result<Vec<ServicePrincipal>> {
        let rows = self
            .conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM service_principals ORDER BY name"
            ))?
            .query_map([], principal_of)?
            .collect::<crate::db::Result<Vec<_>>>()?;
        rows.into_iter().map(|p| self.with_roles(p)).collect()
    }

    /// The principal named `name`: the token endpoint's lookup of an assertion's `iss`.
    pub fn principal_named(&self, name: &str) -> Result<Option<ServicePrincipal>> {
        let found = self
            .conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM service_principals WHERE name = ?1"
            ))?
            .query_row(params![name], principal_of)
            .optional()?;
        found.map(|p| self.with_roles(p)).transpose()
    }

    /// The name of the principal with id `id`, if it exists: an access token's last check.
    pub fn principal_name(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .prepare_cached("SELECT name FROM service_principals WHERE id = ?1")?
            .query_row(params![id], |r| r.get(0))
            .optional()?)
    }

    /// The roles of the service principal with `id`, sorted: none if there is no such principal.
    pub fn principal_roles(&self, id: &str) -> Result<Vec<String>> {
        Ok(self
            .conn
            .prepare_cached(&format!("{PRINCIPAL_ROLES} ORDER BY pr.role"))?
            .query_map(params![id], |r| r.get(0))?
            .collect::<crate::db::Result<_>>()?)
    }

    fn with_roles(&self, mut p: ServicePrincipal) -> Result<ServicePrincipal> {
        p.roles = self.principal_roles(&p.id)?;
        Ok(p)
    }
}

/// Inserts the principal `name` with `jwk` (whose thumbprint is `jkt`) and `roles` in `conn` (a
/// transaction's), unless another principal has the key: its new id, or the other's name.
fn insert_new(
    conn: &crate::db::Connection,
    name: &str,
    jwk: &Jwk,
    jkt: &str,
    roles: &[String],
    now: i64,
) -> Result<Result<String, String>> {
    if let Some(other) = conn
        .query_row(
            "SELECT name FROM service_principals WHERE jkt = ?1",
            params![jkt],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        return Ok(Err(other));
    }
    let id = new_principal_id();
    conn.execute(
        "INSERT INTO service_principals (id, name, jwk, jkt, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, name, jwk.to_value().to_string(), jkt, now],
    )?;
    insert_roles(conn, &id, roles)?;
    Ok(Ok(id))
}

/// Gives the principal `id` each of `roles`, in `conn` (a transaction's).
fn insert_roles(conn: &crate::db::Connection, id: &str, roles: &[String]) -> Result<()> {
    for role in roles {
        conn.execute(
            "INSERT OR IGNORE INTO principal_roles (principal, role) VALUES (?1, ?2)",
            params![id, role],
        )?;
    }
    Ok(())
}

/// The principal named `name`, with its roles, read in `conn` (a transaction's).
fn named(conn: &crate::db::Connection, name: &str) -> Result<Option<ServicePrincipal>> {
    let found = conn
        .prepare_cached(&format!(
            "SELECT {COLUMNS} FROM service_principals WHERE name = ?1"
        ))?
        .query_row(params![name], principal_of)
        .optional()?;
    let Some(mut p) = found else { return Ok(None) };
    p.roles = conn
        .prepare_cached(&format!("{PRINCIPAL_ROLES} ORDER BY pr.role"))?
        .query_map(params![p.id], |r| r.get(0))?
        .collect::<crate::db::Result<_>>()?;
    Ok(Some(p))
}

/// A principal, without its roles, from a row of [`COLUMNS`].
fn principal_of(row: &crate::db::Row<'_>) -> crate::db::Result<ServicePrincipal> {
    let text: String = row.get(2)?;
    let jwk = serde_json::from_str(&text)
        .ok()
        .and_then(|v| Jwk::from_value(&v))
        .ok_or_else(|| {
            crate::db::Error::FromSqlConversionFailure(
                2,
                crate::db::types::Type::Text,
                "a JWK that isn't a P-256 public key".into(),
            )
        })?;
    Ok(ServicePrincipal {
        id: row.get(0)?,
        name: row.get(1)?,
        jwk,
        jkt: row.get(3)?,
        roles: Vec::new(),
        created_at: row.get(4)?,
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::db::Connection;

    use super::*;
    use crate::Principal;
    use crate::inventory::TargetInput;
    use crate::store::{DB_FILE, SCHEMA_V1, SCHEMA_V2};

    /// A P-256 public key with x and y from `seed`. Off the curve, which the store doesn't
    /// mind: it holds the key, and only signatures check it.
    fn jwk(seed: u8) -> Jwk {
        let mut point = vec![4];
        point.extend([seed; 32]);
        point.extend([seed.wrapping_add(1); 32]);
        Jwk::from_point(&point).unwrap()
    }

    fn add_target(store: &mut Store, name: &str, roles: &[&str]) {
        let entry = TargetInput {
            group: None,
            client: false,
            client_of: None,
            name: name.into(),
            kind: crate::inventory::TargetKind::Ssh,
            host: Some("10.0.0.1".into()),
            port: Some(22),
            url: None,
            headers: Vec::new(),
            user: "u".into(),
            host_key_sha256: Some("SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg".into()),
            host_ca: None,
            max_sessions: None,
            sudo_path: None,
            password_ref: None,
            osc52: None,
            osc8_schemes: None,
            roles: roles.iter().map(|r| (*r).to_owned()).collect(),
            tags: Vec::new(),
            cert_sha256: None,
            cert_ca: None,
            clipboard: None,
            clipboard_max_bytes: None,
            clipboard_formats: None,
            clipboard_max_image_bytes: None,
            files: None,
            class: None,
            audio: None,
            session_hosts: Vec::new(),
            rdp_login: Default::default(),
        }
        .check()
        .unwrap();
        store.add_target(&entry, false, 1).unwrap();
    }

    /// A database at `version` (1 or 2) in `dir`, with a target and a user.
    fn make_old(dir: &Path, version: i64) {
        std::fs::create_dir_all(dir).unwrap();
        let conn = Connection::open(dir.join(DB_FILE)).unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        if version == 2 {
            conn.execute_batch(SCHEMA_V2).unwrap();
        }
        conn.execute_batch(
            "INSERT INTO targets VALUES ('old-ssh', 'ssh', '127.0.0.1', 22, 'u', '/k', \
               'SHA256:x', 10, '/usr/bin/sudo', 'deny', '[]', 'cli', 1, 1);
             INSERT INTO target_roles VALUES ('old-ssh', 'ops');
             INSERT INTO users (id, issuer, subject, email, email_verified, name, created_at, \
               last_login_at) VALUES ('u-1', 'https://idp.example', 's', 'old@example.test', 1, \
               NULL, 1, 1);",
        )
        .unwrap();
    }

    /// The version of the store in `dir` and how many targets and users it holds, read without
    /// migrating it.
    fn version_and_rows(dir: &Path) -> (i64, i64, i64) {
        let store = Store::open_read_only(dir).unwrap().unwrap();
        let count = |table: &str| -> i64 {
            store
                .conn
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                .unwrap()
        };
        (store.version().unwrap(), count("targets"), count("users"))
    }

    fn names(store: &Store, p: &Principal) -> Vec<String> {
        store
            .usable_targets(p)
            .unwrap()
            .into_iter()
            .map(|(n, _)| n)
            .collect()
    }

    #[test]
    fn principals_store_and_roles() {
        let dir = tempfile::tempdir().unwrap();

        // An empty, a version 1 and a version 2 database each become the current version,
        // rows kept.
        let empty = dir.path().join("empty");
        Store::open(&empty).unwrap();
        assert_eq!(
            version_and_rows(&empty),
            (crate::store::SCHEMA_VERSION, 0, 0)
        );
        for version in [1, 2] {
            let old = dir.path().join(format!("v{version}"));
            make_old(&old, version);
            let store = Store::open(&old).unwrap();
            assert!(store.list_principals().unwrap().is_empty());
            drop(store);
            assert_eq!(
                version_and_rows(&old),
                (crate::store::SCHEMA_VERSION, 1, 1),
                "version {version}"
            );
        }

        // Add and list: sorted by name, roles sorted and deduplicated, the JWK and its jkt.
        let mut store = Store::open(&empty).unwrap();
        let roles = |r: &[&str]| r.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let ci = store
            .add_principal("ci", &jwk(1), &roles(&["ops", "lab", "ops"]), 100)
            .unwrap();
        assert!(
            ci.len() == 27
                && ci.starts_with("sp-")
                && ci[3..]
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "{ci}"
        );
        let bot = store.add_principal("bot", &jwk(2), &[], 200).unwrap();
        assert_ne!(ci, bot);
        let listed = store.list_principals().unwrap();
        assert_eq!(
            listed,
            [
                ServicePrincipal {
                    id: bot.clone(),
                    name: "bot".into(),
                    jwk: jwk(2),
                    jkt: jwk(2).thumbprint(),
                    roles: vec![],
                    created_at: 200,
                },
                ServicePrincipal {
                    id: ci.clone(),
                    name: "ci".into(),
                    jwk: jwk(1),
                    jkt: jwk(1).thumbprint(),
                    roles: roles(&["lab", "ops"]),
                    created_at: 100,
                },
            ]
        );
        // The JWK's text is exactly Jwk::to_value's.
        let text: String = store
            .conn
            .query_row(
                "SELECT jwk FROM service_principals WHERE id = ?1",
                params![ci],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(text, jwk(1).to_value().to_string());
        assert_eq!(
            store.principal_named("ci").unwrap(),
            Some(listed[1].clone())
        );
        assert_eq!(store.principal_named("nobody").unwrap(), None);
        assert_eq!(store.principal_name(&ci).unwrap().as_deref(), Some("ci"));
        assert_eq!(store.principal_name("sp-0").unwrap(), None);

        // Duplicate names and keys are refused, and write nothing.
        let e = store.add_principal("ci", &jwk(3), &[], 1).unwrap_err();
        assert_eq!(
            e.to_string(),
            "a principal named ci exists; remove it first"
        );
        let e = store.add_principal("other", &jwk(1), &[], 1).unwrap_err();
        assert_eq!(e.to_string(), "principal ci has this key");
        assert_eq!(store.list_principals().unwrap().len(), 2);

        // The name, role and JWK rules.
        assert!(check_name("ci-2").is_ok());
        for bad in ["", "Bad", "-x", "a_b", &"a".repeat(64)] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
        let good = jwk(1).to_value();
        assert_eq!(parse_jwk(good.to_string().as_bytes()), Ok(jwk(1)));
        let with = |key: &str, value: serde_json::Value| {
            let mut v = good.clone();
            v[key] = value;
            parse_jwk(v.to_string().as_bytes())
        };
        assert!(with("d", "AAAA".into()).is_err());
        assert!(with("kid", "k".into()).is_err());
        assert!(with("crv", "P-384".into()).is_err());
        assert!(with("kty", "RSA".into()).is_err());
        assert!(with("x", "AAAA".into()).is_err());
        assert!(parse_jwk(b"not json").is_err());
        assert!(parse_jwk(b"[]").is_err());

        // Usable targets follow the principal's roles, as a user's do.
        add_target(&mut store, "ops-box", &["ops"]);
        add_target(&mut store, "lab-box", &["lab"]);
        add_target(&mut store, "nobodys", &[]);
        let ci_p = Principal::Service(ci.clone());
        let bot_p = Principal::Service(bot.clone());
        assert_eq!(ci_p.id(), ci);
        assert_eq!(names(&store, &ci_p), ["lab-box", "ops-box"]);
        assert!(names(&store, &bot_p).is_empty());
        assert!(store.usable_target(&ci_p, "ops-box").unwrap().is_some());
        assert!(store.usable_target(&ci_p, "nobodys").unwrap().is_none());
        assert!(store.usable_target(&bot_p, "ops-box").unwrap().is_none());
        assert!(
            names(
                &store,
                &Principal::Service("sp-000000000000000000000000".into())
            )
            .is_empty()
        );
        // A user with the same id string gets nothing from the principal's roles.
        assert!(names(&store, &Principal::User(ci.clone())).is_empty());

        // Removing a principal removes its roles; an unknown name is false.
        assert!(store.remove_principal("ci").unwrap());
        assert!(!store.remove_principal("ci").unwrap());
        let orphans: i64 = store
            .conn
            .query_row("SELECT count(*) FROM principal_roles", [], |r| r.get(0))
            .unwrap();
        assert_eq!(orphans, 0);
        assert!(names(&store, &ci_p).is_empty());
        assert_eq!(
            store
                .list_principals()
                .unwrap()
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["bot"]
        );
        // Added again, it gets a new id.
        let again = store.add_principal("ci", &jwk(1), &[], 300).unwrap();
        assert_ne!(again, ci);
    }
}
