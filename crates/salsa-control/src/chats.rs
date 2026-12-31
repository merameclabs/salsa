//! A person's Slack or Discord account, linked to Salsa: one row per
//! principal and chat in the store's `chat_links` table. Microsoft Teams' links are
//! [`crate::teams`]'s, which hold more of Teams' own.
//!
//! - **What a link holds:** the chat's id of the person (Slack's `U…`, Discord's snowflake), the
//!   Slack workspace (empty on Discord), the name the chat shows, and the bot's direct-message
//!   channel with them, where Salsa sends what it tells them.
//! - **One each way, in each chat:** a principal links one account of a chat, and an account one
//!   principal. Linking again replaces the principal's link, and takes the account from whoever
//!   held it.
//! - **How it is made:** as Teams' is: a code from Preferences, sent to the bot from the chat.

use crate::db::{OptionalExtension, params};
use anyhow::Result;

use crate::store::Store;

/// The longest member of a link that a chat gives (an id, a name), in bytes.
pub const MAX_FIELD: usize = 1024;

/// A principal's account in a chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatLink {
    pub principal: String,
    /// `slack` or `discord`.
    pub chat: String,
    /// The chat's id of the person.
    pub user_id: String,
    /// Their Slack workspace's id, or `""`.
    pub workspace: String,
    /// The name the chat shows for them.
    pub name: String,
    /// The bot's direct-message channel with them.
    pub channel: String,
    pub linked_at: i64,
}

fn row(r: &crate::db::Row<'_>) -> crate::db::Result<ChatLink> {
    Ok(ChatLink {
        principal: r.get(0)?,
        chat: r.get(1)?,
        user_id: r.get(2)?,
        workspace: r.get(3)?,
        name: r.get(4)?,
        channel: r.get(5)?,
        linked_at: r.get(6)?,
    })
}

const COLUMNS: &str = "principal, chat, user_id, workspace, name, channel, linked_at";

impl Store {
    /// Writes `link`, replacing the principal's link of its chat and any other principal's of
    /// the same account, in one transaction: the principal whose link it took, if another's.
    pub fn put_chat_link(&mut self, link: &ChatLink) -> Result<Option<String>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let taken: Option<String> = tx
            .query_row(
                "SELECT principal FROM chat_links WHERE chat = ?1 AND user_id = ?2 \
                 AND principal != ?3",
                params![link.chat, link.user_id, link.principal],
                |r| r.get(0),
            )
            .optional()?;
        tx.execute(
            "DELETE FROM chat_links WHERE chat = ?1 AND (principal = ?2 OR user_id = ?3)",
            params![link.chat, link.principal, link.user_id],
        )?;
        tx.execute(
            &format!("INSERT INTO chat_links ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"),
            params![
                link.principal,
                link.chat,
                link.user_id,
                link.workspace,
                link.name,
                link.channel,
                link.linked_at
            ],
        )?;
        tx.commit()?;
        Ok(taken)
    }

    /// The principal's account in `chat`, if they linked one.
    pub fn chat_link(&self, principal: &str, chat: &str) -> Result<Option<ChatLink>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM chat_links WHERE principal = ?1 AND chat = ?2"
            ))?
            .query_row(params![principal, chat], row)
            .optional()?)
    }

    /// The link of `chat`'s account `user_id`, if one is and its principal isn't a user an admin
    /// turned off: what the bot acts on for that account (a confirmation decided there).
    pub fn chat_link_of_user(&self, chat: &str, user_id: &str) -> Result<Option<ChatLink>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM chat_links WHERE chat = ?1 AND user_id = ?2 AND principal \
                 NOT IN (SELECT user_id FROM disabled_users)"
            ))?
            .query_row(params![chat, user_id], row)
            .optional()?)
    }

    /// The users whose email is `email` (any case), verified, and not turned off, by id: who a
    /// message to `email` may reach. An unverified email names no one: anyone may sign in with an
    /// email they don't own.
    pub fn users_of_email(&self, email: &str) -> Result<Vec<String>> {
        let mut found = self.conn.prepare_cached(
            "SELECT id FROM users WHERE lower(email) = lower(?1) AND email_verified = 1 \
             AND id NOT IN (SELECT user_id FROM disabled_users) ORDER BY id",
        )?;
        let ids = found
            .query_map([email], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(ids)
    }

    /// Removes the principal's link of `chat`: whether there was one.
    pub fn remove_chat_link(&mut self, principal: &str, chat: &str) -> Result<bool> {
        Ok(self.conn.execute(
            "DELETE FROM chat_links WHERE principal = ?1 AND chat = ?2",
            params![principal, chat],
        )? > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(principal: &str, chat: &str, user: &str) -> ChatLink {
        ChatLink {
            principal: principal.into(),
            chat: chat.into(),
            user_id: user.into(),
            workspace: "T1".into(),
            name: format!("Name {user}"),
            channel: format!("D-{user}"),
            linked_at: 100,
        }
    }

    /// In each chat, a principal links one account and an account one
    /// principal; linking again replaces, and takes the account from another principal; the
    /// chats are apart.
    #[test]
    fn chat_links_are_one_each_way_in_each_chat() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        assert_eq!(store.chat_link("u-a", "slack").unwrap(), None);
        assert_eq!(
            store.put_chat_link(&link("u-a", "slack", "U1")).unwrap(),
            None
        );
        // The same id in another chat is another account.
        assert_eq!(
            store.put_chat_link(&link("u-b", "discord", "U1")).unwrap(),
            None
        );
        assert_eq!(
            store.chat_link("u-a", "slack").unwrap(),
            Some(link("u-a", "slack", "U1"))
        );
        assert_eq!(
            store
                .chat_link_of_user("discord", "U1")
                .unwrap()
                .unwrap()
                .principal,
            "u-b"
        );
        // Again, with another account: replaced.
        store.put_chat_link(&link("u-a", "slack", "U2")).unwrap();
        assert_eq!(store.chat_link_of_user("slack", "U1").unwrap(), None);
        // Another principal links that account: it moves to them.
        assert_eq!(
            store.put_chat_link(&link("u-b", "slack", "U2")).unwrap(),
            Some("u-a".into())
        );
        assert_eq!(store.chat_link("u-a", "slack").unwrap(), None);
        assert!(store.chat_link("u-b", "discord").unwrap().is_some());
        assert!(store.remove_chat_link("u-b", "slack").unwrap());
        assert!(!store.remove_chat_link("u-b", "slack").unwrap());
        assert!(store.chat_link("u-b", "discord").unwrap().is_some());
    }

    /// A message's `to` names users by a verified email alone, and not a
    /// turned-off one; a turned-off user's link acts for no one.
    #[test]
    fn a_message_names_verified_users_alone() {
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
        let _mallory = sign_in("m", "boss@example.test", false);
        let boss = sign_in("b", "Boss@Example.test", true);
        assert_eq!(
            store.users_of_email("BOSS@example.test").unwrap(),
            vec![boss.clone()]
        );
        assert!(
            store
                .users_of_email("nobody@example.test")
                .unwrap()
                .is_empty()
        );
        store.put_chat_link(&link(&boss, "slack", "U1")).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO disabled_users VALUES (?1, 2, 'u-admin')",
                [&boss],
            )
            .unwrap();
        assert!(
            store
                .users_of_email("boss@example.test")
                .unwrap()
                .is_empty()
        );
        assert_eq!(store.chat_link_of_user("slack", "U1").unwrap(), None);
    }
}
