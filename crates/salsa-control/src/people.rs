//! People, as an admin manages them: users with their
//! settings, turning one off, and the roles' list.
//!
//! - **A user's settings** are their roles and whether they are turned off. Their roles are the
//!   grants of their email, lowercased, when it is verified, read without the turned-off rule, so
//!   a user turned off still shows the roles they will have back.
//! - **An edit** ([`Store::put_user_settings`]) reads the user, lets the caller check its
//!   precondition and rules against what it read, and writes, in one transaction: the email's
//!   grants become exactly the set, and turning off adds a `disabled_users` row and deletes their
//!   sign-in sessions. Each change is audited as the caller.
//! - **Removing a user** ([`Store::remove_user`], admin roles) deletes the account in one
//!   transaction: their email's grants, their passkeys, sign-in sessions, connected apps and
//!   connector tokens, and what Salsa kept for them alone (preferences, push subscriptions, chat
//!   links, recent targets), audited as the caller. The audit log and their recordings stay.
//! - **The kinds of admin** ([`AdminRoles`], admin roles): the roles that make an admin, a
//!   sysadmin or an auditor, which only an admin gives or takes away.
//! - **Turned off**: the roles' query, `Store::session`, `live_grant` and the
//!   connector check read `disabled_users`.
//! - **The roles' list** is derived from what holds a role: grants, service principals and
//!   targets but agents' sandbox targets.

use crate::db::{Connection, OptionalExtension, Value, params};
use anyhow::Result;

use crate::audit::{self, Event};
use crate::store::Store;
use crate::users::{self, User};

/// The most roles a user's settings name.
pub const MAX_USER_ROLES: usize = 64;

/// A user's settings: the request of `admin_user_put`, and `AdminUser.settings`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UserSettings {
    /// Sorted, once each.
    pub roles: Vec<String>,
    pub disabled: bool,
}

/// A user as an admin reads them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub user: User,
    pub settings: UserSettings,
    /// How many passkeys they have.
    pub passkeys: i64,
    /// When they were turned off, if they are.
    pub disabled_at: Option<i64>,
}

impl Person {
    /// Whether this is a local account (first run's).
    pub fn is_local(&self) -> bool {
        self.user.issuer == crate::first_run::LOCAL_ISSUER
    }

    /// Their verified email, lowercased: the one their roles are granted to.
    pub fn verified_email(&self) -> Option<String> {
        verified_email(&self.user)
    }
}

/// `user`'s email, lowercased, when it is verified.
pub fn verified_email(user: &User) -> Option<String> {
    user.email
        .as_deref()
        .filter(|_| user.email_verified)
        .map(str::to_ascii_lowercase)
}

/// What an edit changed, for the effects outside the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    pub person: Person,
    /// The user was turned off by this edit.
    pub turned_off: bool,
}

/// Why an edit wrote nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotPut<E> {
    /// No such user.
    NotFound,
    /// The caller's check refused it.
    Refused(E),
}

/// The kind of admin a role makes (admin roles).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdminKind {
    /// `[admin] roles`: everything.
    Admin,
    /// `[admin] sysadmin_roles`: the admin API, and nothing an auditor reads.
    Sysadmin,
    /// `[recording] auditor_role`: the recordings, the audit log and the live sessions, read.
    Auditor,
    /// `[admin] approver_roles` (approver role): the calls a policy holds for an approver, but
    /// their own agents', decided.
    Approver,
}

impl AdminKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Sysadmin => "sysadmin",
            Self::Auditor => "auditor",
            Self::Approver => "approver",
        }
    }
}

/// The roles that make an admin of each kind (admin roles): the config's `[admin] roles`,
/// `[admin] sysadmin_roles`, `[recording] auditor_role` and `[admin] approver_roles` (approver
/// role). A role is of one kind at most.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AdminRoles {
    pub admins: Vec<String>,
    pub sysadmins: Vec<String>,
    pub auditor: String,
    pub approvers: Vec<String>,
}

impl AdminRoles {
    /// The kind of admin `role` makes, if it makes one: such a role is given and taken away by
    /// an admin alone.
    pub fn kind(&self, role: &str) -> Option<AdminKind> {
        if self.admins.iter().any(|r| r == role) {
            Some(AdminKind::Admin)
        } else if self.sysadmins.iter().any(|r| r == role) {
            Some(AdminKind::Sysadmin)
        } else if self.auditor == role {
            Some(AdminKind::Auditor)
        } else if self.approvers.iter().any(|r| r == role) {
            Some(AdminKind::Approver)
        } else {
            None
        }
    }

    /// Whether `roles` hold one that makes an admin.
    pub fn admin(&self, roles: &[String]) -> bool {
        roles.iter().any(|r| self.admins.contains(r))
    }

    /// Whether `roles` hold one that makes an approver, or an admin, who is one too (approver
    /// role): who decides the calls a policy holds for an approver.
    pub fn approves(&self, roles: &[String]) -> bool {
        self.admin(roles) || roles.iter().any(|r| self.approvers.contains(r))
    }

    /// Whether `roles` hold one that makes an admin or a sysadmin: the admin API's callers.
    pub fn administers(&self, roles: &[String]) -> bool {
        roles
            .iter()
            .any(|r| self.admins.contains(r) || self.sysadmins.contains(r))
    }

    /// The first of `changed` that makes a kind of admin: what a sysadmin's change may not give
    /// or take away.
    pub fn first_reserved<'a>(
        &self,
        changed: impl IntoIterator<Item = &'a String>,
    ) -> Option<Reserved> {
        changed.into_iter().find_map(|role| {
            self.kind(role).map(|kind| Reserved {
                role: role.clone(),
                kind,
            })
        })
    }

    /// Whether a holder of `roles` may give or take away each of `changed`: an admin any role, a
    /// sysadmin any that makes no kind of admin.
    pub fn may_change<'a>(
        &self,
        roles: &[String],
        changed: impl IntoIterator<Item = &'a String>,
    ) -> Result<(), Reserved> {
        match self.first_reserved(changed) {
            Some(reserved) if !self.admin(roles) => Err(reserved),
            _ => Ok(()),
        }
    }
}

/// A role a sysadmin's change would give or take away, and the kind of admin it makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reserved {
    pub role: String,
    pub kind: AdminKind,
}

/// The most names of each kind of holder a role's entry lists: the first, sorted.
/// Its counts say how many there are.
pub const ROLE_SHOWN: usize = 10;

/// A role and what holds it: of each kind of holder, how many, and the first
/// [`ROLE_SHOWN`] names.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RoleHolders {
    pub role: String,
    /// The emails it is granted to, sorted.
    pub emails: Holders,
    /// The service principals' names, sorted.
    pub principals: Holders,
    /// The targets, but agents' sandbox targets, sorted.
    pub targets: Holders,
}

/// Of one kind of a role's holders: how many, and the first [`ROLE_SHOWN`] names, sorted.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Holders {
    pub count: i64,
    pub first: Vec<String>,
}

const USER_COLUMNS: &str = "u.id, u.issuer, u.subject, u.email, u.email_verified, u.name, \
    u.created_at, u.last_login_at, \
    (SELECT count(*) FROM passkeys p WHERE p.user_id = u.id), \
    (SELECT d.disabled_at FROM disabled_users d WHERE d.user_id = u.id)";

/// A [`USER_COLUMNS`] row: the user's columns, as [`users::user_of`] reads them, then the
/// passkey count and when they were turned off.
fn person_of(row: &crate::db::Row<'_>) -> crate::db::Result<(User, i64, Option<i64>)> {
    Ok((users::user_of(row)?, row.get(8)?, row.get(9)?))
}

/// The roles granted to each of `emails`, sorted, in one read: an email with none isn't in it.
fn grants_of_all(
    conn: &Connection,
    emails: &[String],
) -> Result<std::collections::HashMap<String, Vec<String>>> {
    let mut grants: std::collections::HashMap<String, Vec<String>> = Default::default();
    if emails.is_empty() {
        return Ok(grants);
    }
    let marks: Vec<String> = (1..=emails.len()).map(|i| format!("?{i}")).collect();
    let mut statement = conn.prepare(&format!(
        "SELECT email, role FROM role_grants WHERE email IN ({}) ORDER BY email, role",
        marks.join(", ")
    ))?;
    let rows = statement.query_map(
        crate::db::params_from_iter(emails.iter().map(|e| Value::from(e.as_str()))),
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
    )?;
    for row in rows {
        let (email, role) = row?;
        grants.entry(email).or_default().push(role);
    }
    Ok(grants)
}

/// The roles granted to `email`, sorted.
fn grants_of(conn: &Connection, email: &str) -> Result<Vec<String>> {
    Ok(conn
        .prepare_cached("SELECT role FROM role_grants WHERE email = ?1 ORDER BY role")?
        .query_map(params![email], |r| r.get(0))?
        .collect::<crate::db::Result<_>>()?)
}

/// The people of `rows`, their roles read in one read for them all.
fn complete(conn: &Connection, rows: Vec<(User, i64, Option<i64>)>) -> Result<Vec<Person>> {
    let mut emails: Vec<String> = rows
        .iter()
        .filter_map(|(u, ..)| verified_email(u))
        .collect();
    emails.sort();
    emails.dedup();
    let grants = grants_of_all(conn, &emails)?;
    Ok(rows
        .into_iter()
        .map(|(user, passkeys, disabled_at)| {
            let roles = verified_email(&user)
                .and_then(|email| grants.get(&email).cloned())
                .unwrap_or_default();
            Person {
                settings: UserSettings {
                    roles,
                    disabled: disabled_at.is_some(),
                },
                user,
                passkeys,
                disabled_at,
            }
        })
        .collect())
}

fn person(conn: &Connection, id: &str) -> Result<Option<Person>> {
    let found = conn
        .prepare_cached(&format!(
            "SELECT {USER_COLUMNS} FROM users u WHERE u.id = ?1"
        ))?
        .query_row(params![id], person_of)
        .optional()?;
    Ok(complete(conn, found.into_iter().collect())?.pop())
}

/// The statement of [`Store::people`]'s page: after (`?1`, `?2`), `?3` a `LIKE` pattern or null,
/// at most `?4`.
fn people_sql() -> String {
    format!(
        "SELECT {USER_COLUMNS} FROM users u \
         WHERE (u.created_at, u.id) > (?1, ?2) \
           AND (CAST(?3 AS TEXT) IS NULL OR u.email LIKE ?3 ESCAPE '\\' OR u.name LIKE ?3 ESCAPE '\\') \
         ORDER BY u.created_at, u.id LIMIT ?4"
    )
}

/// The statement of a page of roles' names: those after `?1`, at most `?2`, each the first role
/// of any holder after the one before, found by three seeks of the roles' indexes (a loose scan:
/// a role held a thousand times is read once).
fn roles_sql() -> String {
    let next = |bound: &str| {
        format!(
            "(SELECT min(m) FROM ( \
               SELECT (SELECT min(role) FROM role_grants WHERE role > {bound}) AS m \
               UNION ALL SELECT (SELECT min(role) FROM principal_roles WHERE role > {bound}) \
               UNION ALL SELECT (SELECT min(r.role) FROM target_roles r \
                 JOIN targets t ON t.name = r.target WHERE t.owner = '' AND r.role > {bound}) \
             ) x)"
        )
    };
    format!(
        "WITH RECURSIVE page(role, n) AS ( \
           SELECT {}, CAST(1 AS BIGINT) \
           UNION ALL SELECT {}, page.n + 1 FROM page WHERE page.role IS NOT NULL AND page.n < ?2) \
         SELECT role FROM page WHERE role IS NOT NULL ORDER BY role",
        next("?1"),
        next("page.role")
    )
}

/// Each kind of a role's holders: its rows `h` (with a `role`), and its name's column.
const HOLDERS: [(&str, &str); 3] = [
    ("role_grants h", "h.email"),
    (
        "principal_roles h JOIN service_principals p ON p.id = h.principal",
        "p.name",
    ),
    (
        "target_roles h JOIN targets t ON t.name = h.target AND t.owner = ''",
        "h.target",
    ),
];

/// The statement of the holders of one kind (of [`HOLDERS`]) of `roles` roles (`?2` on): each
/// role's first `?1` by name, with how many it has.
fn holders_sql((from, name): &(&str, &str), roles: usize) -> String {
    let marks: Vec<String> = (2..roles + 2).map(|i| format!("?{i}")).collect();
    format!(
        "SELECT role, name, n FROM ( \
           SELECT h.role AS role, {name} AS name, \
             ROW_NUMBER() OVER (PARTITION BY h.role ORDER BY {name}) AS i, \
             COUNT(*) OVER (PARTITION BY h.role) AS n \
           FROM {from} WHERE h.role IN ({})) x \
         WHERE i <= ?1 ORDER BY role, name",
        marks.join(", ")
    )
}

/// SQL `LIKE`'s escape of `q`, with `\`.
pub(crate) fn like(q: &str) -> String {
    let mut out = String::with_capacity(q.len() + 2);
    out.push('%');
    for c in q.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

impl Store {
    /// Whether user `id` is turned off.
    pub fn is_disabled(&self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .prepare_cached("SELECT 1 FROM disabled_users WHERE user_id = ?1")?
            .query_row(params![id], |_| Ok(()))
            .optional()?
            .is_some())
    }

    /// User `id`, as an admin reads them.
    pub fn person(&self, id: &str) -> Result<Option<Person>> {
        person(&self.conn, id)
    }

    /// Up to `limit` users after `after` (`created_at`, id), by `created_at` then id; with `q`,
    /// those whose email or name contains it, ASCII case-insensitive. Two reads, whatever the
    /// number of users: the page, by `users_created` in its order, and
    /// its people's roles.
    pub fn people(
        &self,
        q: Option<&str>,
        after: Option<(i64, &str)>,
        limit: usize,
    ) -> Result<Vec<Person>> {
        let (after_at, after_id) = after.unwrap_or((i64::MIN, ""));
        let pattern = q.map(like);
        let rows: Vec<(User, i64, Option<i64>)> = self
            .conn
            .prepare_cached(&people_sql())?
            .query_map(
                params![after_at, after_id, pattern, limit as i64],
                person_of,
            )?
            .collect::<crate::db::Result<_>>()?;
        complete(&self.conn, rows)
    }

    /// An admin's edit of user `id`, in one transaction. `check` sees
    /// the user as they are and the caller's own row (`caller`, a user's id), and refuses with
    /// its error; then the email's grants become exactly `settings.roles`, and the user is turned
    /// off or on, each change audited as `actor`. Turning off deletes their sign-in sessions.
    pub fn put_user_settings<E>(
        &mut self,
        id: &str,
        settings: &UserSettings,
        actor: &str,
        caller: Option<&str>,
        now: i64,
        check: impl FnOnce(&Person, Option<&User>) -> Result<(), E>,
    ) -> Result<Result<Changed, NotPut<E>>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let Some(before) = person(&tx, id)? else {
            return Ok(Err(NotPut::NotFound));
        };
        let caller_row = match caller {
            Some(caller) => users::user(&tx, caller)?,
            None => None,
        };
        if let Err(e) = check(&before, caller_row.as_ref()) {
            return Ok(Err(NotPut::Refused(e)));
        }
        if let Some(email) = before.verified_email() {
            let added: Vec<String> = settings
                .roles
                .iter()
                .filter(|r| !before.settings.roles.contains(r))
                .cloned()
                .collect();
            let removed: Vec<String> = before
                .settings
                .roles
                .iter()
                .filter(|r| !settings.roles.contains(r))
                .cloned()
                .collect();
            users::insert_grants(&tx, &email, &added, now)?;
            users::delete_grants(&tx, &email, &removed)?;
            if !added.is_empty() {
                let event = Event::RoleGranted { roles: added };
                audit::append(&tx, actor, &email, &event, now)?;
            }
            if !removed.is_empty() {
                let event = Event::RoleRevoked { roles: removed };
                audit::append(&tx, actor, &email, &event, now)?;
            }
        }
        let turned_off = settings.disabled && !before.settings.disabled;
        let email = before.user.email.clone();
        if turned_off {
            tx.execute(
                "INSERT INTO disabled_users (user_id, disabled_at, disabled_by) VALUES (?1, ?2, ?3)",
                params![id, now, actor],
            )?;
            audit::append(&tx, actor, id, &Event::UserDisabled { email }, now)?;
            // Each of their login sessions ends, audited after the change that ended it.
            crate::sessions::end_turned_off(&tx, id, actor, now)?;
        } else if !settings.disabled && before.settings.disabled {
            tx.execute("DELETE FROM disabled_users WHERE user_id = ?1", params![id])?;
            audit::append(&tx, actor, id, &Event::UserEnabled { email }, now)?;
        }
        let after = person(&tx, id)?.expect("the user was read in this transaction");
        tx.commit()?;
        Ok(Ok(Changed {
            person: after,
            turned_off,
        }))
    }

    /// An admin's removal of user `id` (admin roles), in one transaction. `check` sees the user
    /// as they are and the caller's own row (`caller`, a user's id), and refuses with its error;
    /// then their verified email's grants are revoked, the account is deleted with its passkeys,
    /// connected apps and connector tokens, and so is what Salsa kept for them alone, each
    /// audited as `actor`: `role.revoked`, `user.removed`, and a `login.ended` for each sign-in
    /// session. An identity provider's user who signs in again is a new user, with no roles.
    pub fn remove_user<E>(
        &mut self,
        id: &str,
        actor: &str,
        caller: Option<&str>,
        now: i64,
        check: impl FnOnce(&Person, Option<&User>) -> Result<(), E>,
    ) -> Result<Result<Person, NotPut<E>>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let Some(before) = person(&tx, id)? else {
            return Ok(Err(NotPut::NotFound));
        };
        let caller_row = match caller {
            Some(caller) => users::user(&tx, caller)?,
            None => None,
        };
        if let Err(e) = check(&before, caller_row.as_ref()) {
            return Ok(Err(NotPut::Refused(e)));
        }
        if let Some(email) = before.verified_email()
            && !before.settings.roles.is_empty()
        {
            users::delete_grants(&tx, &email, &before.settings.roles)?;
            let event = Event::RoleRevoked {
                roles: before.settings.roles.clone(),
            };
            audit::append(&tx, actor, &email, &event, now)?;
        }
        let count =
            |sql: &str| -> Result<i64> { Ok(tx.query_row(sql, params![id], |r| r.get(0))?) };
        let apps = count("SELECT count(*) FROM oauth_grants WHERE user_id = ?1")?;
        let tokens = count("SELECT count(*) FROM connector_tokens WHERE user_id = ?1")?;
        let event = Event::UserRemoved {
            email: before.user.email.clone(),
            passkeys: before.passkeys,
            apps,
            tokens,
        };
        audit::append(&tx, actor, id, &event, now)?;
        // Each of their login sessions ends, audited after the change that ended it.
        crate::sessions::end_removed(&tx, id, actor, now)?;
        // What is kept by their principal id, with no reference to the user's row.
        for sql in [
            "DELETE FROM preferences WHERE principal = ?1",
            "DELETE FROM push_subscriptions WHERE principal = ?1",
            "DELETE FROM teams_links WHERE principal = ?1",
            "DELETE FROM chat_links WHERE principal = ?1",
            "DELETE FROM recent_targets WHERE actor = ?1",
        ] {
            tx.execute(sql, params![id])?;
        }
        // The account: its passkeys, connected apps (with their refresh tokens), connector tokens
        // and turned-off mark go with the row.
        tx.execute("DELETE FROM users WHERE id = ?1", params![id])?;
        tx.commit()?;
        Ok(Ok(before))
    }

    /// An admin's grant of `roles` to `email` (lowercased), whether or not anyone with it has
    /// signed in, in one transaction: the roles it didn't hold yet are granted
    /// and audited as one `role.granted` by `actor`. The email's roles after it, sorted.
    pub fn grant_to_email(
        &mut self,
        email: &str,
        roles: &[String],
        actor: &str,
        now: i64,
    ) -> Result<Vec<String>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let before = grants_of(&tx, email)?;
        let mut added: Vec<String> = roles
            .iter()
            .filter(|r| !before.contains(r))
            .cloned()
            .collect();
        added.sort();
        added.dedup();
        if !added.is_empty() {
            users::insert_grants(&tx, email, &added, now)?;
            let event = Event::RoleGranted { roles: added };
            audit::append(&tx, actor, email, &event, now)?;
        }
        let after = grants_of(&tx, email)?;
        tx.commit()?;
        Ok(after)
    }

    /// Every role a grant, a service principal or a target (but a sandbox target) holds, sorted by
    /// name, after `after`, up to `limit`; of each kind of holder how many, and the first
    /// [`ROLE_SHOWN`]. Four reads, whatever the number of roles and holders:
    /// the page's names, each the next role after the one before by
    /// the roles' indexes, and then each kind of holder of the page's roles.
    pub fn role_holders(&self, after: Option<&str>, limit: usize) -> Result<Vec<RoleHolders>> {
        let roles: Vec<String> = self
            .conn
            .prepare_cached(&roles_sql())?
            .query_map(
                params![after.unwrap_or(""), limit.min(i64::MAX as usize) as i64],
                |r| r.get(0),
            )?
            .collect::<crate::db::Result<_>>()?;
        if roles.is_empty() {
            return Ok(Vec::new());
        }
        let mut page: Vec<RoleHolders> = roles
            .iter()
            .map(|role| RoleHolders {
                role: role.clone(),
                ..RoleHolders::default()
            })
            .collect();
        let args = || {
            std::iter::once(Value::Integer(ROLE_SHOWN as i64))
                .chain(roles.iter().map(|r| Value::from(r.as_str())))
        };
        // Of each kind, the holders of the page's roles: how many, and the first ROLE_SHOWN.
        let kinds: [fn(&mut RoleHolders) -> &mut Holders; 3] =
            [|r| &mut r.emails, |r| &mut r.principals, |r| &mut r.targets];
        for (kind, holders) in HOLDERS.iter().zip(kinds) {
            let mut statement = self.conn.prepare(&holders_sql(kind, roles.len()))?;
            let rows = statement.query_map(crate::db::params_from_iter(args()), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?;
            for row in rows {
                let (role, name, count) = row?;
                let Ok(at) = roles.binary_search(&role) else {
                    continue;
                };
                let shown = holders(&mut page[at]);
                shown.count = count;
                shown.first.push(name);
            }
        }
        Ok(page)
    }
}

#[cfg(test)]
mod tests;
