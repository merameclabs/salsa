//! A person's Microsoft Teams account, linked to Salsa: one row per principal in
//! the store's `teams_links` table.
//!
//! - **What a link holds:** the Teams user (their id in the bot's conversations, `29:…`, and their
//!   Entra object id when Teams gave one), the name Teams shows, their tenant, and the bot's
//!   conversation with them: its service URL and its id, where Salsa sends what it tells them.
//! - **One each way:** a principal links one Teams account, and a Teams account one principal.
//!   Linking again replaces the principal's link, and takes the Teams account from whoever held it.
//! - **How it is made:** the person asks Salsa for a code in Preferences and sends it to the bot
//!   from their Teams account (the edge's `teams`): only the person signed in to Salsa and the
//!   person signed in to Teams together can link the two.

use crate::db::{OptionalExtension, params};
use anyhow::Result;

use crate::store::Store;

/// The longest member of a link that Teams gives (an id, a name, a URL), in bytes.
pub const MAX_FIELD: usize = 1024;

/// A principal's Teams account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub principal: String,
    /// The Teams user's id in the bot's conversations (`from.id`).
    pub user_id: String,
    /// Their Entra object id (`from.aadObjectId`), or `""`.
    pub aad_object_id: String,
    /// The name Teams shows for them.
    pub name: String,
    /// Their tenant's id, or `""`.
    pub tenant: String,
    /// The Bot Framework service URL of the bot's conversation with them.
    pub service_url: String,
    /// The conversation's id.
    pub conversation: String,
    pub linked_at: i64,
}

fn row(r: &crate::db::Row<'_>) -> crate::db::Result<Link> {
    Ok(Link {
        principal: r.get(0)?,
        user_id: r.get(1)?,
        aad_object_id: r.get(2)?,
        name: r.get(3)?,
        tenant: r.get(4)?,
        service_url: r.get(5)?,
        conversation: r.get(6)?,
        linked_at: r.get(7)?,
    })
}

const COLUMNS: &str =
    "principal, user_id, aad_object_id, name, tenant, service_url, conversation, linked_at";

impl Store {
    /// Writes `link`, replacing the principal's link and any other principal's of the same Teams
    /// user, in one transaction: the principal whose link of that user it took, if another's.
    pub fn put_teams_link(&mut self, link: &Link) -> Result<Option<String>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let taken: Option<String> = tx
            .query_row(
                "SELECT principal FROM teams_links WHERE user_id = ?1 AND principal != ?2",
                params![link.user_id, link.principal],
                |r| r.get(0),
            )
            .optional()?;
        tx.execute(
            "DELETE FROM teams_links WHERE principal = ?1 OR user_id = ?2",
            params![link.principal, link.user_id],
        )?;
        tx.execute(
            &format!("INSERT INTO teams_links ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"),
            params![
                link.principal,
                link.user_id,
                link.aad_object_id,
                link.name,
                link.tenant,
                link.service_url,
                link.conversation,
                link.linked_at
            ],
        )?;
        tx.commit()?;
        Ok(taken)
    }

    /// The principal's Teams account, if they linked one.
    pub fn teams_link(&self, principal: &str) -> Result<Option<Link>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM teams_links WHERE principal = ?1"
            ))?
            .query_row([principal], row)
            .optional()?)
    }

    /// The link of the Teams user `user_id`, if one is and its principal isn't a user an admin
    /// turned off: what the bot acts on for that Teams user (a confirmation decided there).
    pub fn teams_link_of_user(&self, user_id: &str) -> Result<Option<Link>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM teams_links WHERE user_id = ?1 AND principal NOT IN \
                 (SELECT user_id FROM disabled_users)"
            ))?
            .query_row([user_id], row)
            .optional()?)
    }

    /// Who a message to `email` reaches: whether a user has it, verified and not turned off,
    /// and the first such user's link (by id) when one linked Teams. An unverified email names
    /// no one: anyone may sign in with an email they don't own.
    pub fn teams_link_of_email(&self, email: &str) -> Result<(bool, Option<Link>)> {
        let mut found = self.conn.prepare_cached(
            "SELECT u.id, t.principal IS NOT NULL FROM users u \
             LEFT JOIN teams_links t ON t.principal = u.id \
             WHERE lower(u.email) = lower(?1) AND u.email_verified = 1 \
             AND u.id NOT IN (SELECT user_id FROM disabled_users) \
             ORDER BY t.principal IS NULL, u.id LIMIT 1",
        )?;
        let first: Option<(String, bool)> = found
            .query_row([email], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        match first {
            None => Ok((false, None)),
            Some((_, false)) => Ok((true, None)),
            Some((id, true)) => Ok((true, self.teams_link(&id)?)),
        }
    }

    /// Removes the principal's link: whether there was one.
    pub fn remove_teams_link(&mut self, principal: &str) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM teams_links WHERE principal = ?1", [principal])?
            > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(principal: &str, user: &str) -> Link {
        Link {
            principal: principal.into(),
            user_id: user.into(),
            aad_object_id: format!("aad-{user}"),
            name: format!("Name {user}"),
            tenant: "t-1".into(),
            service_url: "https://smba.trafficmanager.net/amer/".into(),
            conversation: format!("a:{user}"),
            linked_at: 100,
        }
    }

    /// A principal links one Teams account and a Teams account one principal;
    /// linking again replaces, and takes the account from another principal.
    #[test]
    fn teams_links_are_one_each_way() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        assert_eq!(store.teams_link("u-a").unwrap(), None);
        assert_eq!(store.put_teams_link(&link("u-a", "29:1")).unwrap(), None);
        assert_eq!(store.teams_link("u-a").unwrap(), Some(link("u-a", "29:1")));
        assert_eq!(
            store.teams_link_of_user("29:1").unwrap().unwrap().principal,
            "u-a"
        );
        // Again, with another Teams account: the principal's link is replaced.
        assert_eq!(store.put_teams_link(&link("u-a", "29:2")).unwrap(), None);
        assert_eq!(store.teams_link_of_user("29:1").unwrap(), None);
        assert_eq!(store.teams_link("u-a").unwrap().unwrap().user_id, "29:2");
        // Another principal links the same Teams account: it moves to them.
        assert_eq!(
            store.put_teams_link(&link("u-b", "29:2")).unwrap(),
            Some("u-a".into())
        );
        assert_eq!(store.teams_link("u-a").unwrap(), None);
        assert_eq!(
            store.teams_link_of_user("29:2").unwrap().unwrap().principal,
            "u-b"
        );
        assert!(store.remove_teams_link("u-b").unwrap());
        assert!(!store.remove_teams_link("u-b").unwrap());
        assert_eq!(store.teams_link_of_user("29:2").unwrap(), None);
    }

    /// A message's `to` names a user by their email only when it is verified and
    /// they aren't turned off; one of theirs who linked Teams is found before one who didn't.
    #[test]
    fn a_message_reaches_a_verified_user_alone() {
        use crate::users::Identity;
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let mut sign_in = |subject: &str, email: &str, verified: bool| {
            let identity = Identity {
                issuer: "https://idp.example".into(),
                subject: subject.into(),
                email: Some(email.into()),
                email_verified: verified,
                name: None,
            };
            store.upsert_user(&identity, 1).unwrap()
        };
        let mallory = sign_in("m", "boss@example.test", false);
        let boss = sign_in("b", "Boss@Example.test", true);
        assert_eq!(
            store.teams_link_of_email("nobody@example.test").unwrap(),
            (false, None)
        );
        // An unverified email's Teams link isn't where a message to that email goes.
        store.put_teams_link(&link(&mallory, "29:m")).unwrap();
        assert_eq!(
            store.teams_link_of_email("boss@example.test").unwrap(),
            (true, None)
        );
        store.put_teams_link(&link(&boss, "29:b")).unwrap();
        assert_eq!(
            store.teams_link_of_email("BOSS@example.test").unwrap(),
            (true, Some(link(&boss, "29:b")))
        );
        assert_eq!(
            store.teams_link_of_user("29:b").unwrap(),
            Some(link(&boss, "29:b"))
        );
        // Turned off, they are no one to message, nor anyone the bot acts for (a confirmation
        // decided from their Teams).
        store
            .conn
            .execute(
                "INSERT INTO disabled_users VALUES (?1, 2, 'u-admin')",
                [&boss],
            )
            .unwrap();
        assert_eq!(
            store.teams_link_of_email("boss@example.test").unwrap(),
            (false, None)
        );
        assert_eq!(store.teams_link_of_user("29:b").unwrap(), None);
    }
}
