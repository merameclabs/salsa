//! Invitations: an admin invites a person by email to a local account, which
//! they make themselves with a passkey.
//!
//! - **An invitation** names an email (lowercased), a name, and the roles its email is granted
//!   when it is used. Its code is first run's kind ([`Code`]: 100 bits), shown once to the admin
//!   in the link's fragment; the store keeps only its SHA-256, by which the link finds it. It is
//!   valid for [`TTL_S`].
//! - **Made** ([`Store::create_invitation`]) while no user has the email and no live invitation
//!   names it, audited as the admin.
//! - **Blocked** ([`Store::invitation_blocked`]) while it is live but can't be used: someone has
//!   its email (they signed in through the identity provider since), or who made it is no longer
//!   an admin (a revoked admin's invitation grants nothing). The link is refused before any passkey
//!   is made, and Users shows why.
//! - **Used** ([`Store::accept_invitation`]) in one transaction, as first run's finish: while it is
//!   live and not blocked, the local account (a `users` row whose issuer is [`LOCAL_ISSUER`]), its passkey, the
//!   grants of its roles to the email (audited as the admin who invited), and the invitation
//!   marked used, audited as the new account.
//! - **Withdrawn** ([`Store::withdraw_invitation`]) before it is used, audited as the admin. A row
//!   stays once used or withdrawn, so that its link is refused with the reason.
//!
//! **A sign-in link** (`salsa user link`, [`Store::create_sign_in_link`]) is an invitation to an
//! account that is there: a local account whose passkeys no longer work (the server moved to
//! another name, which passkeys are bound to, or the device is lost) gets a passkey more, and
//! nothing else changes. Its row names the account from the start (`user_id`, with no `used_at`).
//! It is valid for [`LINK_TTL_S`], the account's next one withdraws it, and it is made on the
//! server's own computer alone, by whoever may write the store: no route makes one, and Users
//! doesn't list it.

use crate::db::{Connection, OptionalExtension, params};
use anyhow::Result;
use zeroize::Zeroizing;

use crate::audit::{self, Event};
use crate::first_run::{Code, LOCAL_ISSUER};
use crate::passkey::store::{HANDLE_LEN, insert_passkey};
use crate::people::AdminRoles;
use crate::principals::PRINCIPAL_ROLES;
use crate::store::Store;
use crate::users::{self, USER_ROLES};

/// How long an invitation is valid, in seconds: seven days.
pub const TTL_S: i64 = 7 * 24 * 3600;

/// How long a sign-in link is valid, in seconds: a day.
pub const LINK_TTL_S: i64 = 24 * 3600;

/// An invitation's id: `i-` and 24 lowercase hex digits.
pub fn new_invitation_id() -> String {
    salsa_ipc::random_id::<12>("i-")
}

/// Where an invitation stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// It may be used until `expires_at`.
    Live,
    /// Its time is up, unused.
    Expired,
    /// Used: the account it made.
    Used { at: i64, user_id: String },
    /// Withdrawn by an admin.
    Withdrawn { at: i64 },
}

/// An invitation, as the store reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invitation {
    pub id: String,
    /// Lowercased.
    pub email: String,
    pub name: String,
    /// Sorted, once each.
    pub roles: Vec<String>,
    /// Who made it: an actor's id.
    pub created_by: String,
    pub created_at: i64,
    pub expires_at: i64,
    used_at: Option<i64>,
    user_id: Option<String>,
    withdrawn_at: Option<i64>,
}

impl Invitation {
    /// Where it stands at `now`.
    pub fn standing(&self, now: i64) -> Standing {
        if let (Some(at), Some(user_id)) = (self.used_at, &self.user_id) {
            return Standing::Used {
                at,
                user_id: user_id.clone(),
            };
        }
        if let Some(at) = self.withdrawn_at {
            return Standing::Withdrawn { at };
        }
        if now >= self.expires_at {
            Standing::Expired
        } else {
            Standing::Live
        }
    }

    /// The account a sign-in link is for: `None` for an invitation, which makes one, and once
    /// used.
    pub fn link_for(&self) -> Option<&str> {
        self.user_id.as_deref().filter(|_| self.used_at.is_none())
    }

    /// Neither used nor withdrawn: listed, and an admin may withdraw it (expired too).
    pub fn is_pending(&self) -> bool {
        self.used_at.is_none() && self.withdrawn_at.is_none()
    }
}

/// A new invitation, as an admin asks for it: the email lowercased, the roles sorted, once each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewInvitation {
    pub email: String,
    pub name: String,
    pub roles: Vec<String>,
}

/// Why no invitation was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotInvited {
    /// A user has that email already: their id, and their name if they have one.
    IsAUser { id: String, name: Option<String> },
    /// A live invitation names it: its id.
    Invited(String),
}

/// Why a live invitation can't be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    /// A user has its email: they signed in (through the identity provider) since it was made.
    Taken,
    /// Who made it holds none of the admin roles now (revoked, or disabled).
    InviterNotAdmin,
    /// A sign-in link's account is turned off, or was removed.
    AccountOff,
}

/// Why no sign-in link was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoLink {
    /// No email was given, and first run made no admin here whose account it could be for.
    NoFirstAdmin,
    /// Nobody has that email.
    NoAccount,
    /// They sign in through the identity provider.
    NotLocal,
    /// An admin turned the account off.
    Off,
}

/// Why an invitation wasn't used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotAccepted {
    /// No such invitation, or it isn't live (how it stands).
    Gone(Option<Standing>),
    /// It is live but can't be used.
    Blocked(Blocked),
    /// The credential is registered already.
    AlreadyRegistered,
}

/// A pending invitation as Users lists it: whether it is blocked, and who made it, by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub invitation: Invitation,
    /// Why it can't be used, if it is live and can't be.
    pub blocked: Option<Blocked>,
    /// Its author's name: a user's name (else their email), or a service principal's name.
    pub created_by_name: Option<String>,
}

/// The passkey an invited person registered, for [`Store::accept_invitation`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPasskey {
    /// The WebAuthn user handle the registration used.
    pub handle: [u8; HANDLE_LEN],
    /// Its credential id and webauthn-rs's `Passkey` JSON.
    pub credential_id: Vec<u8>,
    pub passkey: String,
}

/// Why a withdrawal wrote nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotWithdrawn<E> {
    /// No such invitation, or it was used or withdrawn already.
    NotFound,
    /// The caller's check refused it.
    Refused(E),
}

const COLUMNS: &str = "id, email, name, roles, created_by, created_at, expires_at, used_at, \
    user_id, withdrawn_at";

fn invitation_of(row: &crate::db::Row<'_>) -> crate::db::Result<Invitation> {
    let roles: String = row.get(3)?;
    Ok(Invitation {
        id: row.get(0)?,
        email: row.get(1)?,
        name: row.get(2)?,
        roles: roles.split_whitespace().map(str::to_owned).collect(),
        created_by: row.get(4)?,
        created_at: row.get(5)?,
        expires_at: row.get(6)?,
        used_at: row.get(7)?,
        user_id: row.get(8)?,
        withdrawn_at: row.get(9)?,
    })
}

fn by_id(conn: &Connection, id: &str) -> Result<Option<Invitation>> {
    Ok(conn
        .prepare_cached(&format!("SELECT {COLUMNS} FROM invitations WHERE id = ?1"))?
        .query_row(params![id], invitation_of)
        .optional()?)
}

/// The id and name of a user whose email, lowercased, is `email`.
fn user_with_email(conn: &Connection, email: &str) -> Result<Option<(String, Option<String>)>> {
    Ok(conn
        .prepare_cached(
            "SELECT id, name FROM users WHERE lower(email) = ?1 ORDER BY created_at LIMIT 1",
        )?
        .query_row(params![email], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?)
}

/// The roles actor `id` holds now: a user's (none while disabled) or a service principal's.
fn actor_roles(conn: &Connection, id: &str) -> Result<Vec<String>> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT role FROM ({USER_ROLES}) UNION SELECT role FROM ({PRINCIPAL_ROLES})"
        ))?
        .query_map(params![id], |r| r.get(0))?
        .collect::<crate::db::Result<_>>()?)
}

/// Why live invitation `i` can't be used now, if it can't: someone has its email, or its author
/// could no longer make it (`admins`: no longer an admin or a sysadmin, or a sysadmin whose
/// invitation gives a role that makes a kind of admin).
fn blocked(conn: &Connection, i: &Invitation, admins: &AdminRoles) -> Result<Option<Blocked>> {
    if let Some(user) = i.link_for() {
        let on = local_account(conn, "u.id = ?1", user)?.is_some_and(|a| a.local && !a.off);
        return Ok((!on).then_some(Blocked::AccountOff));
    }
    if user_with_email(conn, &i.email)?.is_some() {
        return Ok(Some(Blocked::Taken));
    }
    let roles = actor_roles(conn, &i.created_by)?;
    if !admins.administers(&roles) || admins.may_change(&roles, &i.roles).is_err() {
        return Ok(Some(Blocked::InviterNotAdmin));
    }
    Ok(None)
}

/// The link an invitation's code makes, and a sign-in link's: the code is in its fragment, so that
/// no request line or proxy log holds it.
pub fn link(public_url: &str, code: &Code) -> Zeroizing<String> {
    Zeroizing::new(format!(
        "{}/app/invite#code={}",
        public_url.trim_end_matches('/'),
        code.display().as_str()
    ))
}

/// An account, as a sign-in link asks about it.
struct LinkAccount {
    id: String,
    email: String,
    name: String,
    local: bool,
    off: bool,
}

/// The oldest account that `which` (SQL over `users u`, with `value` as `?1`) names, a local one
/// before an identity provider's.
fn local_account(conn: &Connection, which: &str, value: &str) -> Result<Option<LinkAccount>> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT u.id, coalesce(u.email, ''), coalesce(u.name, u.email, ''), u.issuer, \
               (SELECT count(*) FROM disabled_users d WHERE d.user_id = u.id) \
             FROM users u WHERE {which} \
             ORDER BY CASE WHEN u.issuer = '{LOCAL_ISSUER}' THEN 0 ELSE 1 END, u.created_at \
             LIMIT 1"
        ))?
        .query_row(params![value], |r| {
            Ok(LinkAccount {
                id: r.get(0)?,
                email: r.get(1)?,
                name: r.get(2)?,
                local: r.get::<_, String>(3)? == LOCAL_ISSUER,
                off: r.get::<_, i64>(4)? != 0,
            })
        })
        .optional()?)
}

/// Actor `id`'s name: a user's name, else their email; a service principal's name.
/// A principal's name: a user's name (else their email), or a service principal's; `None` for
/// an id that is neither's (`dev`).
pub(crate) fn actor_name(conn: &Connection, id: &str) -> Result<Option<String>> {
    Ok(conn
        .prepare_cached(
            "SELECT coalesce(name, email) FROM users WHERE id = ?1 \
             UNION ALL SELECT name FROM service_principals WHERE id = ?1 LIMIT 1",
        )?
        .query_row(params![id], |r| r.get(0))
        .optional()?
        .flatten())
}

impl Store {
    /// An admin's invitation, in one transaction with its audit entry as
    /// `actor`: refused while a user has the email or a live invitation names it. `code_sha256` is
    /// its code's [`digest`](crate::first_run::Code::digest).
    pub fn create_invitation(
        &mut self,
        new: &NewInvitation,
        code_sha256: &[u8; 32],
        actor: &str,
        now: i64,
    ) -> Result<Result<Invitation, NotInvited>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        if let Some((id, name)) = user_with_email(&tx, &new.email)? {
            return Ok(Err(NotInvited::IsAUser { id, name }));
        }
        let live: Option<String> = tx
            .prepare_cached(
                "SELECT id FROM invitations WHERE email = ?1 AND used_at IS NULL \
                   AND withdrawn_at IS NULL AND expires_at > ?2 LIMIT 1",
            )?
            .query_row(params![new.email, now], |r| r.get(0))
            .optional()?;
        if let Some(id) = live {
            return Ok(Err(NotInvited::Invited(id)));
        }
        let id = new_invitation_id();
        tx.execute(
            "INSERT INTO invitations (id, code_sha256, email, name, roles, created_by, created_at, \
               expires_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                id,
                code_sha256.to_vec(),
                new.email,
                new.name,
                new.roles.join(" "),
                actor,
                now,
                now + TTL_S
            ],
        )?;
        let event = Event::InvitationCreated {
            email: new.email.clone(),
            name: new.name.clone(),
            roles: new.roles.clone(),
        };
        audit::append(&tx, actor, &id, &event, now)?;
        let made = by_id(&tx, &id)?.expect("written in this transaction");
        tx.commit()?;
        Ok(Ok(made))
    }

    /// A sign-in link for the local account with `email` (lowercased), or with none for the first
    /// admin's, in one transaction with its audit entry: the account's earlier link, if one is
    /// unused, is withdrawn. `code_sha256` as [`create_invitation`](Self::create_invitation)'s.
    pub fn create_sign_in_link(
        &mut self,
        email: Option<&str>,
        code_sha256: &[u8; 32],
        actor: &str,
        now: i64,
    ) -> Result<Result<Invitation, NoLink>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let account = match email {
            Some(email) => match local_account(&tx, "lower(u.email) = ?1", email)? {
                Some(account) => account,
                None => return Ok(Err(NoLink::NoAccount)),
            },
            None => {
                let first = "u.id = (SELECT user_id FROM first_run WHERE id = 1) AND ?1 = ''";
                match local_account(&tx, first, "")? {
                    Some(account) => account,
                    None => return Ok(Err(NoLink::NoFirstAdmin)),
                }
            }
        };
        if !account.local {
            return Ok(Err(NoLink::NotLocal));
        }
        if account.off {
            return Ok(Err(NoLink::Off));
        }
        tx.execute(
            "UPDATE invitations SET withdrawn_at = ?2, withdrawn_by = ?3 \
             WHERE user_id = ?1 AND used_at IS NULL AND withdrawn_at IS NULL",
            params![account.id, now, actor],
        )?;
        let id = new_invitation_id();
        tx.execute(
            "INSERT INTO invitations (id, code_sha256, email, name, roles, created_by, created_at, \
               expires_at, user_id) VALUES (?1, ?2, ?3, ?4, '', ?5, ?6, ?7, ?8)",
            params![
                id,
                code_sha256.to_vec(),
                account.email,
                account.name,
                actor,
                now,
                now + LINK_TTL_S,
                account.id
            ],
        )?;
        let event = Event::SignInLinkCreated {
            email: account.email.clone(),
        };
        audit::append(&tx, actor, &account.id, &event, now)?;
        let made = by_id(&tx, &id)?.expect("written in this transaction");
        tx.commit()?;
        Ok(Ok(made))
    }

    /// The invitations neither used nor withdrawn (expired ones too; sign-in links aside), by `created_at` then id.
    pub fn pending_invitations(&self) -> Result<Vec<Invitation>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM invitations WHERE used_at IS NULL AND withdrawn_at IS NULL \
                   AND user_id IS NULL \
                 ORDER BY created_at, id"
            ))?
            .query_map([], invitation_of)?
            .collect::<crate::db::Result<_>>()?)
    }

    /// The pending invitations, as [`pending_invitations`](Self::pending_invitations) reads them,
    /// each [`listed`](Self::listed).
    pub fn pending_invitations_listed(
        &self,
        admins: &AdminRoles,
        now: i64,
    ) -> Result<Vec<Pending>> {
        self.pending_invitations()?
            .into_iter()
            .map(|invitation| self.listed(invitation, admins, now))
            .collect()
    }

    /// `invitation` as Users lists it at `now`: whether it is blocked (`admins`: the kinds of
    /// admin), if it is live, and its author's name.
    pub fn listed(&self, invitation: Invitation, admins: &AdminRoles, now: i64) -> Result<Pending> {
        let blocked = match invitation.standing(now) {
            Standing::Live => blocked(&self.conn, &invitation, admins)?,
            _ => None,
        };
        let created_by_name = actor_name(&self.conn, &invitation.created_by)?;
        Ok(Pending {
            invitation,
            blocked,
            created_by_name,
        })
    }

    /// Why live invitation `i` can't be used now, if it can't (`admins`: the kinds of admin).
    pub fn invitation_blocked(
        &self,
        i: &Invitation,
        admins: &AdminRoles,
    ) -> Result<Option<Blocked>> {
        blocked(&self.conn, i, admins)
    }

    /// Invitation `id`, however it stands.
    pub fn invitation(&self, id: &str) -> Result<Option<Invitation>> {
        by_id(&self.conn, id)
    }

    /// The invitation whose code's SHA-256 is `code_sha256`, however it stands.
    pub fn invitation_by_code(&self, code_sha256: &[u8; 32]) -> Result<Option<Invitation>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM invitations WHERE code_sha256 = ?1"
            ))?
            .query_row(params![code_sha256.to_vec()], invitation_of)
            .optional()?)
    }

    /// An admin's withdrawal of pending invitation `id`, in one transaction: `check` sees it as
    /// it is and may refuse; then it is marked withdrawn, audited as `actor`.
    pub fn withdraw_invitation<E>(
        &mut self,
        id: &str,
        actor: &str,
        now: i64,
        check: impl FnOnce(&Invitation) -> Result<(), E>,
    ) -> Result<Result<Invitation, NotWithdrawn<E>>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let Some(before) = by_id(&tx, id)?.filter(Invitation::is_pending) else {
            return Ok(Err(NotWithdrawn::NotFound));
        };
        if let Err(e) = check(&before) {
            return Ok(Err(NotWithdrawn::Refused(e)));
        }
        tx.execute(
            "UPDATE invitations SET withdrawn_at = ?2, withdrawn_by = ?3 WHERE id = ?1",
            params![id, now, actor],
        )?;
        let event = Event::InvitationWithdrawn {
            email: before.email.clone(),
        };
        audit::append(&tx, actor, id, &event, now)?;
        let after = by_id(&tx, id)?.expect("read in this transaction");
        tx.commit()?;
        Ok(Ok(after))
    }

    /// Invitation `id` used, in one transaction: while it is live and not
    /// [blocked](Self::invitation_blocked) (no user has its email, and its author could still
    /// make it, by `admins`), the local account with `passkey`, the grants of its roles to its email (`role.granted` as the
    /// admin who invited), and the invitation marked used (`invitation.accepted` as the new
    /// account). The new account's id. A sign-in link's `passkey` is added to its account instead,
    /// audited with the `address` it came from, and the account's id answered.
    pub fn accept_invitation(
        &mut self,
        id: &str,
        passkey: &NewPasskey,
        admins: &AdminRoles,
        address: &str,
        now: i64,
    ) -> Result<Result<String, NotAccepted>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let Some(invitation) = by_id(&tx, id)? else {
            return Ok(Err(NotAccepted::Gone(None)));
        };
        let standing = invitation.standing(now);
        if standing != Standing::Live {
            return Ok(Err(NotAccepted::Gone(Some(standing))));
        }
        if let Some(why) = blocked(&tx, &invitation, admins)? {
            return Ok(Err(NotAccepted::Blocked(why)));
        }
        if let Some(user) = invitation.link_for() {
            let added = insert_passkey(&tx, user, &passkey.credential_id, &passkey.passkey, now)?;
            let Some(added) = added else {
                return Ok(Err(NotAccepted::AlreadyRegistered));
            };
            tx.execute(
                "UPDATE invitations SET used_at = ?2 WHERE id = ?1",
                params![id, now],
            )?;
            let event = Event::PasskeyAdded {
                address: address.to_owned(),
            };
            audit::append(&tx, user, &added.id, &event, now)?;
            tx.commit()?;
            return Ok(Ok(user.to_owned()));
        }
        let user = users::new_user_id();
        tx.execute(
            "INSERT INTO users (id, issuer, subject, email, email_verified, name, created_at, \
               last_login_at, passkey_handle) VALUES (?1, ?2, ?1, ?3, 1, ?4, ?5, ?5, ?6)",
            params![
                user,
                LOCAL_ISSUER,
                invitation.email,
                invitation.name,
                now,
                passkey.handle.to_vec()
            ],
        )?;
        if insert_passkey(&tx, &user, &passkey.credential_id, &passkey.passkey, now)?.is_none() {
            return Ok(Err(NotAccepted::AlreadyRegistered));
        }
        if !invitation.roles.is_empty() {
            users::insert_grants(&tx, &invitation.email, &invitation.roles, now)?;
            let granted = Event::RoleGranted {
                roles: invitation.roles.clone(),
            };
            audit::append(
                &tx,
                &invitation.created_by,
                &invitation.email,
                &granted,
                now,
            )?;
        }
        tx.execute(
            "UPDATE invitations SET used_at = ?2, user_id = ?3 WHERE id = ?1",
            params![id, now, user],
        )?;
        let accepted = Event::InvitationAccepted {
            email: invitation.email.clone(),
        };
        audit::append(&tx, &user, id, &accepted, now)?;
        tx.commit()?;
        Ok(Ok(user))
    }
}

#[cfg(test)]
mod tests;
