//! The mail server an admin sets in the app: the one
//! notifications go out through when the server config names none (`[smtp]` wins when both are
//! there). One row at most, `mail_server`; its password is the keys process's
//! (`keys/vault/mail/`), never the store's: the store keeps only when it was last written.
//!
//! - **Its settings** are checked by the edge, as `[smtp]`'s are (`salsa_edge::config`): a host
//!   name or address, a port, `starttls`, `tls` or `none`, a user (never with `none`) and the
//!   address mail comes from. The dialer reads the host and port from here to reach the server, as
//!   it reads a provider's base URL: the edge names no address.
//! - **The password** was written for the server it was written with: a change of the host, the
//!   port or the security, or of the user, needs it again, so that no change of settings sends a
//!   kept password somewhere new ([`Refusal::PasswordRequired`]).

use crate::db::{OptionalExtension, params};
use anyhow::Result;
use salsa_ipc::keys::Precondition;
use serde_json::{Value, json};

use crate::store::Store;

/// What an admin sets of the mail server: `MailSettings`, members in the schema's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Lowercase, an IPv6 literal without its brackets.
    pub host: String,
    pub port: u16,
    /// `starttls`, `tls` or `none`.
    pub security: String,
    pub user: Option<String>,
    pub from: String,
}

impl Settings {
    /// `{"host", "port", "security", "user", "from"}`.
    pub fn document(&self) -> Value {
        json!({
            "host": self.host,
            "port": self.port,
            "security": self.security,
            "user": self.user,
            "from": self.from,
        })
    }
}

/// The app's mail server, as the store holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailServer {
    pub settings: Settings,
    /// When its password was last written, Unix seconds; 0 for none.
    pub password_updated_at: i64,
    pub updated_at: i64,
}

impl MailServer {
    /// Its tag: the first 32 hex digits of SHA-256 over its settings and when its password was
    /// written, so that a new password is a new tag.
    pub fn etag(&self) -> String {
        let mut doc = self.settings.document();
        doc["password_updated_at"] = self.password_updated_at.into();
        crate::settings::etag(&doc)
    }
}

/// What [`Store::put_mail_server`] did.
#[derive(Debug)]
pub enum Put {
    Created(MailServer),
    Replaced(MailServer),
}

/// Why [`Store::put_mail_server`] or [`Store::delete_mail_server`] wrote nothing.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    Exists,
    NotFound,
    Stale,
    /// A user, and no password written now for the server and user it would go to.
    PasswordRequired,
}

fn read(conn: &crate::db::Connection) -> crate::db::Result<Option<MailServer>> {
    conn.prepare_cached(
        "SELECT host, port, security, user_name, from_address, password_updated_at, updated_at \
         FROM mail_server WHERE id = 1",
    )?
    .query_row([], |r| {
        let user: String = r.get(3)?;
        Ok(MailServer {
            settings: Settings {
                host: r.get(0)?,
                port: r.get::<_, i64>(1)?.clamp(0, 65_535) as u16,
                security: r.get(2)?,
                user: (!user.is_empty()).then_some(user),
                from: r.get(4)?,
            },
            password_updated_at: r.get(5)?,
            updated_at: r.get(6)?,
        })
    })
    .optional()
}

/// Whether `settings` may be put over `current` (the store's mail server now) by `precondition`,
/// with a password written now when `password_written`: whether it is created, and when its
/// password was written (`now`, the kept one's time, or 0 with no user). A user needs a password
/// written now unless the host, port, security and user are those the kept one was written for.
/// The edge asks before it writes the password to the vault; the store again, in its transaction.
pub fn admit(
    current: Option<&MailServer>,
    settings: &Settings,
    password_written: bool,
    precondition: &Precondition,
    now: i64,
) -> Result<(bool, i64), Refusal> {
    let created = match (precondition, current) {
        (Precondition::Absent, Some(_)) => return Err(Refusal::Exists),
        (Precondition::Absent, None) => true,
        (_, None) => return Err(Refusal::NotFound),
        (Precondition::Etag(tag), Some(before)) if *tag != before.etag() => {
            return Err(Refusal::Stale);
        }
        (_, Some(_)) => false,
    };
    let kept = current.filter(|c| {
        c.password_updated_at > 0
            && c.settings.host == settings.host
            && c.settings.port == settings.port
            && c.settings.security == settings.security
            && c.settings.user == settings.user
    });
    let password_updated_at = match (&settings.user, password_written, kept) {
        (None, _, _) => 0,
        (Some(_), true, _) => now,
        (Some(_), false, Some(c)) => c.password_updated_at,
        (Some(_), false, None) => return Err(Refusal::PasswordRequired),
    };
    Ok((created, password_updated_at))
}

impl Store {
    /// The app's mail server, if an admin set one.
    pub fn mail_server(&self) -> Result<Option<MailServer>> {
        Ok(read(&self.conn)?)
    }

    /// `admin_mail_put`: writes the mail server's `settings` (checked) if `precondition` holds,
    /// marking its password written at `now` when `password_written`, audited as `actor`
    /// (`mail.set`), in one transaction with the check. With no user, no password is kept. With
    /// one, a password must be written now unless the host, port, security and user are those
    /// it was written with ([`Refusal::PasswordRequired`]).
    pub fn put_mail_server(
        &mut self,
        settings: &Settings,
        password_written: bool,
        precondition: &Precondition,
        actor: &str,
        now: i64,
    ) -> Result<Result<Put, Refusal>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let (created, password_updated_at) = match admit(
            read(&tx)?.as_ref(),
            settings,
            password_written,
            precondition,
            now,
        ) {
            Ok(admitted) => admitted,
            Err(refusal) => return Ok(Err(refusal)),
        };
        tx.execute(
            "INSERT INTO mail_server (id, host, port, security, user_name, from_address, \
               password_updated_at, updated_at) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7) \
             ON CONFLICT(id) DO UPDATE SET host = ?1, port = ?2, security = ?3, user_name = ?4, \
               from_address = ?5, password_updated_at = ?6, updated_at = ?7",
            params![
                settings.host,
                settings.port,
                settings.security,
                settings.user.as_deref().unwrap_or(""),
                settings.from,
                password_updated_at,
                now
            ],
        )?;
        let event = crate::audit::Event::MailSet {
            host: settings.host.clone(),
            port: settings.port,
            security: settings.security.clone(),
            user: settings.user.clone(),
            from: settings.from.clone(),
            password: password_written && settings.user.is_some(),
        };
        crate::audit::append(&tx, actor, "mail", &event, now)?;
        let written =
            read(&tx)?.ok_or_else(|| anyhow::anyhow!("the mail server wasn't written"))?;
        tx.commit()?;
        Ok(Ok(if created {
            Put::Created(written)
        } else {
            Put::Replaced(written)
        }))
    }

    /// `admin_mail_delete`: removes the app's mail server if `precondition` holds, audited as
    /// `actor` (`mail.removed`). Its password is the keys process's to remove.
    pub fn delete_mail_server(
        &mut self,
        precondition: &Precondition,
        actor: &str,
        now: i64,
    ) -> Result<Result<(), Refusal>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let Some(before) = read(&tx)? else {
            return Ok(Err(Refusal::NotFound));
        };
        match precondition {
            Precondition::Absent => return Ok(Err(Refusal::Exists)),
            Precondition::Etag(tag) if *tag != before.etag() => return Ok(Err(Refusal::Stale)),
            Precondition::Etag(_) | Precondition::Exists => {}
        }
        tx.execute("DELETE FROM mail_server WHERE id = 1", [])?;
        crate::audit::append(&tx, actor, "mail", &crate::audit::Event::MailRemoved, now)?;
        tx.commit()?;
        Ok(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(user: Option<&str>) -> Settings {
        Settings {
            host: "smtp.example.com".into(),
            port: 587,
            security: "starttls".into(),
            user: user.map(str::to_owned),
            from: "salsa@example.com".into(),
        }
    }

    /// The app's mail server is put by its tag and removed; a user's password is written with
    /// its server, and a change of where it would go needs it again; no user keeps none.
    #[test]
    fn the_mail_server_is_put_by_tag_and_its_password_goes_nowhere_new() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        assert!(store.mail_server().unwrap().is_none());
        let any = Precondition::Exists;
        assert_eq!(
            store
                .put_mail_server(&settings(None), false, &any, "u-a", 10)
                .unwrap()
                .unwrap_err(),
            Refusal::NotFound
        );
        // A user needs its password.
        assert_eq!(
            store
                .put_mail_server(
                    &settings(Some("me")),
                    false,
                    &Precondition::Absent,
                    "u-a",
                    10
                )
                .unwrap()
                .unwrap_err(),
            Refusal::PasswordRequired
        );
        let Put::Created(made) = store
            .put_mail_server(
                &settings(Some("me")),
                true,
                &Precondition::Absent,
                "u-a",
                10,
            )
            .unwrap()
            .unwrap()
        else {
            panic!("not created")
        };
        assert_eq!(made.password_updated_at, 10);
        assert_eq!(store.mail_server().unwrap().unwrap(), made);
        assert_eq!(
            store
                .put_mail_server(&settings(None), false, &Precondition::Absent, "u-a", 11)
                .unwrap()
                .unwrap_err(),
            Refusal::Exists
        );
        assert_eq!(
            store
                .put_mail_server(
                    &settings(Some("me")),
                    false,
                    &Precondition::Etag("\"0\"".into()),
                    "u-a",
                    11
                )
                .unwrap()
                .unwrap_err(),
            Refusal::Stale
        );
        // The same server and user keep the password; a new from address is no new place.
        let mut from = settings(Some("me"));
        from.from = "other@example.com".into();
        let Put::Replaced(kept) = store
            .put_mail_server(&from, false, &Precondition::Etag(made.etag()), "u-a", 12)
            .unwrap()
            .unwrap()
        else {
            panic!("not replaced")
        };
        assert_eq!(kept.password_updated_at, 10);
        assert_ne!(kept.etag(), made.etag());
        // A new host, port, security or user needs it again.
        for change in [
            |s: &mut Settings| s.host = "elsewhere.example.com".into(),
            |s: &mut Settings| s.port = 2525,
            |s: &mut Settings| s.security = "tls".into(),
            |s: &mut Settings| s.user = Some("someone-else".into()),
        ] {
            let mut moved = kept.settings.clone();
            change(&mut moved);
            assert_eq!(
                store
                    .put_mail_server(&moved, false, &any, "u-a", 13)
                    .unwrap()
                    .unwrap_err(),
                Refusal::PasswordRequired,
                "{moved:?}"
            );
        }
        // No user keeps no password; a user again then needs one.
        let none = store
            .put_mail_server(&settings(None), false, &any, "u-a", 14)
            .unwrap()
            .unwrap();
        let Put::Replaced(none) = none else {
            panic!("not replaced")
        };
        assert_eq!(none.password_updated_at, 0);
        assert_eq!(
            store
                .put_mail_server(&settings(Some("me")), false, &any, "u-a", 15)
                .unwrap()
                .unwrap_err(),
            Refusal::PasswordRequired
        );
        // Removed by its tag.
        assert_eq!(
            store
                .delete_mail_server(&Precondition::Etag("\"0\"".into()), "u-a", 16)
                .unwrap()
                .unwrap_err(),
            Refusal::Stale
        );
        store
            .delete_mail_server(&Precondition::Etag(none.etag()), "u-a", 16)
            .unwrap()
            .unwrap();
        assert!(store.mail_server().unwrap().is_none());
        assert_eq!(
            store
                .delete_mail_server(&any, "u-a", 17)
                .unwrap()
                .unwrap_err(),
            Refusal::NotFound
        );
        // Each write is audited, never with a password.
        let entries = store.audit_entries(0).unwrap();
        let actions: Vec<&str> = entries.iter().map(|e| e.action.as_str()).collect();
        assert_eq!(
            actions,
            ["mail.set", "mail.set", "mail.set", "mail.removed"]
        );
        assert_eq!(
            entries[0].detail,
            json!({"host": "smtp.example.com", "port": 587, "security": "starttls", "user": "me",
                   "from": "salsa@example.com", "password": true})
        );
        assert_eq!(entries[1].detail["password"], false);
    }
}
