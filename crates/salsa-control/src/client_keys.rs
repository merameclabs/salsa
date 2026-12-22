//! Enrolment keys: one key enrols many computers' Salsa clients, each as a
//! target of its own in a folder, with no code made for each.
//!
//! - **A key** is made for a folder ([`Store::client_key_make`]): what its computers offer (the
//!   desktop, the shell or both, from one enrolment), the shell's user, when it ends, how many
//!   computers it may enrol (its cap), how many a minute, and whether each waits for an admin. It
//!   is shown once (`sek_…`); the store keeps its SHA-256 alone, and lists and the audit log name it
//!   by its id (`ek-…`). A key goes with its folder.
//! - **An enrolment** ([`Store::enrol_with_key`]) sends the key with the computer's host name (and
//!   its sshd's host key pin, for a key that offers the shell, or that it offers no shell
//!   ([`ItsShell::Off`]): then a key that offers both enrols its desktop alone). The computer becomes a client
//!   target named from its host name ([`computer_name`]), with its shell an ssh target through it
//!   named `NAME-shell` ([`SHELL_SUFFIX`]): in the key's folder, under the folder's grants, unless
//!   the key asks for admission. Two computers of one name are told apart by `-2`, `-3`… on the
//!   second and later ([`Store::enrol_with_key`]).
//! - **Refusals,** each with a reason of its own ([`Refusal`]): no such key, a revoked one, one that
//!   has ended, one at its cap, more enrolments this minute than the key allows, a host name that
//!   can't name a target, and a key that offers a shell with no host key sent. A refusal writes
//!   nothing: a flood of refused enrolments reads the store and never takes its write lock
//!   ([`Store::enrol_with_key`] checks before its transaction, and again inside it).
//! - **Revoking a key** ([`Store::client_key_revoke`]) refuses the next computer; what it enrolled
//!   stays enrolled.
//! - **Admission:** a key that asks for it enrols each computer into no folder (so nobody may open
//!   it: a target is opened through its roles or its folder's) until an admin admits it
//!   ([`Store::client_admit`]), which puts it in the key's folder; refusing it
//!   ([`Store::client_refuse`]) removes its targets, and its client stops.

use anyhow::Result;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::audit::{ByKey, Event};
use crate::db::{OptionalExtension, params};
use crate::inventory::{Source, TargetInput, TargetKind};
use crate::store::Store;

/// The prefix of an enrolment key.
pub const KEY_PREFIX: &str = "sek_";
/// The prefix of a key's id.
pub const ID_PREFIX: &str = "ek-";
/// What a computer's shell target's name adds to the computer's.
pub const SHELL_SUFFIX: &str = "-shell";
/// The most computers one key may enrol.
pub const MAX_CAP: i64 = 100_000;
/// The most enrolments a minute one key may allow.
pub const MAX_PER_MINUTE: i64 = 10_000;
/// The longest a key lasts, in seconds: a year.
pub const MAX_TTL_S: i64 = 365 * 86_400;
/// The window its rate is counted in, in seconds.
pub const WINDOW_S: i64 = 60;
/// The random bytes of a key.
const KEY_BYTES: usize = 32;

/// What the enrolling computer says of its shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItsShell<'a> {
    /// Its sshd, with its host key's pin when it sent one.
    Sshd(Option<&'a str>),
    /// None (`salsa-client enrol … --ssh off`): a key that offers both enrols its desktop alone,
    /// and a key that offers only the shell refuses it.
    Off,
}

/// What a key's computers offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offers {
    Desktop,
    Shell,
    Both,
}

impl Offers {
    pub const NAMES: [&'static str; 3] = ["desktop", "shell", "both"];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Shell => "shell",
            Self::Both => "both",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "desktop" => Self::Desktop,
            "shell" => Self::Shell,
            "both" => Self::Both,
            _ => return None,
        })
    }

    pub fn desktop(self) -> bool {
        self != Self::Shell
    }

    pub fn shell(self) -> bool {
        self != Self::Desktop
    }
}

/// A key as an admin asks for it.
#[derive(Debug, Clone)]
pub struct KeyInput {
    /// The folder its computers go in, made if it isn't there.
    pub folder: String,
    pub offers: Offers,
    /// The shell's user: required when the key offers the shell, refused otherwise.
    pub shell_user: Option<String>,
    /// Whether each computer waits for an admin.
    pub admit: bool,
    pub cap: i64,
    pub per_minute: i64,
    pub expires_at: i64,
}

impl KeyInput {
    /// Its rules, at `now`: the reason it is refused.
    pub fn check(&self, now: i64) -> Result<(), String> {
        crate::groups::check_path("the folder", &self.folder)?;
        match (&self.shell_user, self.offers.shell()) {
            (None, true) => {
                return Err(format!(
                    "a key that offers the {} needs the shell's user",
                    if self.offers == Offers::Both {
                        "desktop and the shell"
                    } else {
                        "shell"
                    }
                ));
            }
            (Some(_), false) => {
                return Err("a key that offers no shell takes no shell user".into());
            }
            (Some(user), true) => crate::validate::check_ssh_user("the shell's user", user)?,
            (None, false) => {}
        }
        if !(1..=MAX_CAP).contains(&self.cap) {
            return Err(format!(
                "a key enrols 1 to {MAX_CAP} computers, not {}",
                self.cap
            ));
        }
        if !(1..=MAX_PER_MINUTE).contains(&self.per_minute) {
            return Err(format!(
                "a key allows 1 to {MAX_PER_MINUTE} enrolments a minute, not {}",
                self.per_minute
            ));
        }
        if self.expires_at <= now || self.expires_at > now + MAX_TTL_S {
            return Err("a key lasts from a second to a year".into());
        }
        Ok(())
    }
}

/// A key just made: shown once.
pub struct NewKey {
    pub id: String,
    pub key: Zeroizing<String>,
    pub expires_at: i64,
}

/// A key as lists show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientKey {
    pub id: String,
    pub folder: String,
    pub offers: Offers,
    /// Empty when it offers no shell.
    pub shell_user: String,
    pub admit: bool,
    pub cap: i64,
    pub per_minute: i64,
    pub expires_at: i64,
    /// The actor that made it: a user's id, or `cli:UID`.
    pub made_by: String,
    pub made_at: i64,
    /// When it was revoked.
    pub revoked_at: Option<i64>,
    /// How many computers it has enrolled.
    pub enrolled: i64,
}

impl ClientKey {
    /// Whether it enrols a computer at `now`, its rate aside.
    pub fn live(&self, now: i64) -> bool {
        self.revoked_at.is_none() && self.expires_at > now && self.enrolled < self.cap
    }
}

/// Why a key enrolled no computer. Each is its own exit code on the computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// No key is what was sent.
    Unknown,
    Revoked,
    Expired,
    /// It has enrolled as many computers as its cap.
    Full {
        cap: i64,
    },
    /// More enrolments this minute than it allows: the next is in `retry_after` seconds.
    RateLimited {
        retry_after: i64,
    },
    /// The host name can't name a target: why.
    Hostname(String),
    /// The key offers a shell, and the computer sent no host key (or one that is no pin): why.
    HostKey(String),
}

impl Refusal {
    /// Its reason as the API says it.
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Unknown => "key_unknown",
            Self::Revoked => "key_revoked",
            Self::Expired => "key_expired",
            Self::Full { .. } => "key_full",
            Self::RateLimited { .. } => "rate_limited",
            Self::Hostname(_) => "hostname",
            Self::HostKey(_) => "host_key",
        }
    }

    /// What the computer is told.
    pub fn message(&self) -> String {
        match self {
            Self::Unknown => {
                "the enrolment key isn't valid: it was mistyped, or is no key of this server's"
                    .into()
            }
            Self::Revoked => "the enrolment key was revoked: ask an admin for a new one".into(),
            Self::Expired => "the enrolment key has ended: ask an admin for a new one".into(),
            Self::Full { cap } => format!(
                "the enrolment key has enrolled as many computers as it may (its cap, {cap}): ask \
                 an admin for a new one"
            ),
            Self::RateLimited { retry_after } => format!(
                "the enrolment key has enrolled as many computers this minute as it allows: try \
                 again in {retry_after} s"
            ),
            Self::Hostname(why) | Self::HostKey(why) => why.clone(),
        }
    }
}

/// What a key's enrolment gives the client: its target's name, its shell target's, the shell's
/// user, its token (shown once), and whether it waits for an admin.
pub struct KeyEnrolled {
    pub target: String,
    pub shell: Option<String>,
    pub shell_user: Option<String>,
    /// Whether its desktop is offered: not by a key that offers the shell alone.
    pub desktop: bool,
    pub token: Zeroizing<String>,
    pub waiting: bool,
    pub key: String,
}

/// A computer a key enrolled that waits for an admin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub target: String,
    pub shell: Option<String>,
    pub hostname: String,
    pub key: String,
    /// The folder it goes in when admitted (none when that folder was removed meanwhile).
    pub folder: Option<String>,
    pub enrolled_at: i64,
}

/// The target name a computer's host name gives: its first part (up to the first `.`),
/// lowercased, which must be a target's name (`^[a-z0-9][a-z0-9-]{0,62}$`, not `sbx-…`, an
/// agent's sandbox's, nor `gj-…`, a sign-in by Guacamole's encrypted JSON's). The client checks
/// the same before it sends anything.
pub fn computer_name(hostname: &str) -> Result<String, String> {
    let first = hostname.trim().split('.').next().unwrap_or_default();
    let name = first.to_ascii_lowercase();
    if !crate::validate::valid_name(&name)
        || crate::inventory::check_not_sandbox_name(&name).is_err()
    {
        return Err(format!(
            "the host name {hostname:?} can't name a target: its first part, lowercased, must be \
             1 to 63 letters, digits and dashes, starting with a letter or a digit, and not sbx-… \
             or gj-…"
        ));
    }
    Ok(name)
}

/// `base` cut so that it, `suffix` and a shell's suffix (with `shell`) fit a target's name, with
/// no `-` left at the cut, then `suffix`.
fn fit(base: &str, suffix: &str, shell: bool) -> String {
    let room =
        crate::validate::MAX_NAME - suffix.len() - if shell { SHELL_SUFFIX.len() } else { 0 };
    let cut = base[..base.len().min(room)].trim_end_matches('-');
    format!("{cut}{suffix}")
}

/// The SHA-256 of a key as the client sends it.
fn key_digest(key: &str) -> [u8; 32] {
    Sha256::digest(key.as_bytes()).into()
}

fn new_key() -> Zeroizing<String> {
    let mut bytes = Zeroizing::new([0u8; KEY_BYTES]);
    getrandom::fill(bytes.as_mut()).expect("the OS random number generator works");
    use base64::Engine;
    Zeroizing::new(format!(
        "{KEY_PREFIX}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes.as_ref())
    ))
}

fn new_id() -> String {
    let mut bytes = [0u8; 6];
    getrandom::fill(&mut bytes).expect("the OS random number generator works");
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{ID_PREFIX}{hex}")
}

const KEY_COLUMNS: &str = "id, folder, offers, shell_user, admit, cap, per_minute, expires_at, \
                           made_by, made_at, revoked_at, enrolled";

fn key_of(r: &crate::db::Row<'_>) -> crate::db::Result<ClientKey> {
    let offers: String = r.get(2)?;
    let revoked_at: i64 = r.get(10)?;
    Ok(ClientKey {
        id: r.get(0)?,
        folder: r.get(1)?,
        offers: Offers::parse(&offers).unwrap_or(Offers::Desktop),
        shell_user: r.get(3)?,
        admit: r.get::<_, i64>(4)? != 0,
        cap: r.get(5)?,
        per_minute: r.get(6)?,
        expires_at: r.get(7)?,
        made_by: r.get(8)?,
        made_at: r.get(9)?,
        revoked_at: (revoked_at != 0).then_some(revoked_at),
        enrolled: r.get(11)?,
    })
}

/// A key's row as an enrolment reads it: the key, and its minute's window.
struct KeyRow {
    key: ClientKey,
    window_at: i64,
    window_count: i64,
}

fn key_row(conn: &crate::db::Connection, digest: &[u8; 32]) -> Result<Option<KeyRow>> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT {KEY_COLUMNS}, window_at, window_count FROM client_keys WHERE key_sha256 = ?1"
        ))?
        .query_row(params![digest.to_vec()], |r| {
            Ok(KeyRow {
                key: key_of(r)?,
                window_at: r.get(12)?,
                window_count: r.get(13)?,
            })
        })
        .optional()?)
}

impl KeyRow {
    /// Why it enrols nobody at `now`; else its window's start and count, a new minute's when the
    /// last has ended.
    fn check(&self, now: i64) -> Result<(i64, i64), Refusal> {
        let key = &self.key;
        if key.revoked_at.is_some() {
            return Err(Refusal::Revoked);
        }
        if key.expires_at <= now {
            return Err(Refusal::Expired);
        }
        if key.enrolled >= key.cap {
            return Err(Refusal::Full { cap: key.cap });
        }
        let (at, count) = if now - self.window_at >= WINDOW_S {
            (now, 0)
        } else {
            (self.window_at, self.window_count)
        };
        if count >= key.per_minute {
            return Err(Refusal::RateLimited {
                retry_after: (at + WINDOW_S - now).max(1),
            });
        }
        Ok((at, count))
    }
}

/// Whether a target of `name` exists.
fn taken(conn: &crate::db::Connection, name: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached("SELECT EXISTS (SELECT 1 FROM targets WHERE name = ?1)")?
        .query_row(params![name], |r| r.get(0))?)
}

/// The shell targets reached through the client target `computer`.
fn shells_of(conn: &crate::db::Connection, computer: &str) -> Result<Vec<String>> {
    Ok(conn
        .prepare_cached(
            "SELECT t.name FROM client_shells cs JOIN targets t ON t.name = cs.target \
             WHERE t.host = ?1 ORDER BY t.name",
        )?
        .query_map(params![computer], |r| r.get(0))?
        .collect::<crate::db::Result<Vec<String>>>()?)
}

impl Store {
    /// Makes an enrolment key, audited as `actor` (`client_key.made`; never the key), with its
    /// folder made if it isn't there. `Err` of `Ok`: the input's rule it breaks.
    pub fn client_key_make(
        &mut self,
        input: &KeyInput,
        actor: &str,
        now: i64,
    ) -> Result<Result<NewKey, String>> {
        if let Err(why) = input.check(now) {
            return Ok(Err(why));
        }
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        crate::groups::make(&tx, &input.folder, now)?;
        let (id, key) = (new_id(), new_key());
        let shell_user = input.shell_user.clone().unwrap_or_default();
        tx.execute(
            "INSERT INTO client_keys (id, key_sha256, folder, offers, shell_user, admit, cap, \
               per_minute, expires_at, made_by, made_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                id,
                key_digest(&key).to_vec(),
                input.folder,
                input.offers.as_str(),
                shell_user,
                i64::from(input.admit),
                input.cap,
                input.per_minute,
                input.expires_at,
                actor,
                now
            ],
        )?;
        let event = Event::ClientKeyMade {
            folder: input.folder.clone(),
            offers: input.offers.as_str().to_owned(),
            shell_user,
            admit: input.admit,
            cap: input.cap,
            per_minute: input.per_minute,
            expires_at: input.expires_at,
        };
        crate::audit::append(&tx, actor, &id, &event, now)?;
        tx.commit()?;
        Ok(Ok(NewKey {
            id,
            key,
            expires_at: input.expires_at,
        }))
    }

    /// Every enrolment key, the newest first.
    pub fn client_keys(&self) -> Result<Vec<ClientKey>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {KEY_COLUMNS} FROM client_keys ORDER BY made_at DESC, id"
            ))?
            .query_map([], key_of)?
            .collect::<crate::db::Result<Vec<_>>>()?)
    }

    /// The enrolment key `id`.
    pub fn client_key(&self, id: &str) -> Result<Option<ClientKey>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {KEY_COLUMNS} FROM client_keys WHERE id = ?1"
            ))?
            .query_row(params![id], key_of)
            .optional()?)
    }

    /// Revokes the key `id`, audited as `actor` (`client_key.revoked`): no computer enrols with it
    /// from then on, and those it enrolled stay. `None`: no such key; `Some(false)`: it was
    /// revoked already (nothing is written).
    pub fn client_key_revoke(&mut self, id: &str, actor: &str, now: i64) -> Result<Option<bool>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let revoked_at: Option<i64> = tx
            .query_row(
                "SELECT revoked_at FROM client_keys WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()?;
        match revoked_at {
            None => return Ok(None),
            Some(at) if at != 0 => return Ok(Some(false)),
            Some(_) => {}
        }
        tx.execute(
            "UPDATE client_keys SET revoked_at = ?2 WHERE id = ?1",
            params![id, now.max(1)],
        )?;
        crate::audit::append(&tx, actor, id, &Event::ClientKeyRevoked, now)?;
        tx.commit()?;
        Ok(Some(true))
    }

    /// Enrols the computer `hostname` with the key `typed` (with `its_shell`, its sshd's host key
    /// pin, for a key that offers the shell, or that it offers none): a client target named from
    /// the host name, its shell target, in the key's folder unless it waits for an admin, and a
    /// token. Audited as the target (`client.enrolled`, with the host name and the key). A refusal
    /// writes nothing.
    pub fn enrol_with_key(
        &mut self,
        typed: &str,
        hostname: &str,
        its_shell: ItsShell<'_>,
        now: i64,
    ) -> Result<Result<KeyEnrolled, Refusal>> {
        if !typed.starts_with(KEY_PREFIX) {
            return Ok(Err(Refusal::Unknown));
        }
        let digest = key_digest(typed);
        // Read first, outside a write: a flood of refusals never takes the write lock.
        let Some(row) = key_row(&self.conn, &digest)? else {
            return Ok(Err(Refusal::Unknown));
        };
        if let Err(refusal) = row.check(now) {
            return Ok(Err(refusal));
        }
        let base = match crate::salsa_client::check_hostname(hostname)
            .and_then(|()| computer_name(hostname))
        {
            Ok(base) => base,
            Err(why) => return Ok(Err(Refusal::Hostname(why))),
        };
        // What this computer offers: the key's, less the shell when it has none.
        let (offers, host_key) = match (row.key.offers, its_shell) {
            (Offers::Desktop, _) => (Offers::Desktop, None),
            (Offers::Both, ItsShell::Off) => (Offers::Desktop, None),
            (Offers::Shell, ItsShell::Off) => {
                return Ok(Err(Refusal::HostKey(
                    "the enrolment key offers only this computer's shell, and its client offers \
                     none (--ssh off): enrol it with a key that offers its desktop"
                        .into(),
                )));
            }
            (offers, ItsShell::Sshd(None)) => {
                return Ok(Err(Refusal::HostKey(format!(
                    "the enrolment key offers this computer's shell, and no host key was sent: \
                     give the client its sshd's host key (--host-key){}",
                    if offers == Offers::Both {
                        ", or enrol it with --ssh off for its desktop alone"
                    } else {
                        ""
                    }
                ))));
            }
            (offers, ItsShell::Sshd(Some(pin))) => {
                if let Err(why) = crate::validate::check_host_key("the host key", pin) {
                    return Ok(Err(Refusal::HostKey(why)));
                }
                (offers, Some(pin))
            }
        };

        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let Some(row) = key_row(&tx, &digest)? else {
            return Ok(Err(Refusal::Unknown));
        };
        let (window_at, window_count) = match row.check(now) {
            Ok(window) => window,
            Err(refusal) => return Ok(Err(refusal)),
        };
        let key = row.key;
        // Its name, and its shell's: the first of NAME, NAME-2, NAME-3… free for both.
        let mut n = 1;
        let (target, shell) = loop {
            let suffix = if n == 1 {
                String::new()
            } else {
                format!("-{n}")
            };
            let name = fit(&base, &suffix, offers.shell());
            let shell = offers.shell().then(|| format!("{name}{SHELL_SUFFIX}"));
            if !taken(&tx, &name)?
                && !shell
                    .as_deref()
                    .map(|s| taken(&tx, s))
                    .transpose()?
                    .unwrap_or(false)
            {
                break (name, shell);
            }
            n += 1;
            if n > MAX_CAP + 1 {
                anyhow::bail!("no free name for {base}");
            }
        };
        let waiting = key.admit;
        let folder = (!waiting).then_some(key.folder.as_str());

        let computer = TargetInput {
            client: true,
            kind: TargetKind::Vnc,
            ..TargetInput::empty(&target)
        }
        .check()
        .map_err(|e| anyhow::anyhow!("the computer's target: {e}"))?;
        crate::inventory::upsert(
            &tx,
            &computer.target,
            &[],
            folder.filter(|_| offers.desktop()),
            Source::Api,
            now,
        )?;
        let token = crate::salsa_client::new_token();
        tx.execute(
            "UPDATE clients SET token_sha256 = ?2, hostname = ?3, enrolled_at = ?4 \
             WHERE target = ?1",
            params![
                target,
                crate::salsa_client::token_digest(&token).to_vec(),
                hostname,
                now
            ],
        )?;
        if let Some(shell) = &shell {
            let input = TargetInput {
                client_of: Some(target.clone()),
                kind: TargetKind::Ssh,
                user: key.shell_user.clone(),
                host_key_sha256: host_key.map(str::to_owned),
                ..TargetInput::empty(shell)
            };
            let entry = input
                .check()
                .map_err(|e| anyhow::anyhow!("the computer's shell target: {e}"))?;
            crate::inventory::upsert(&tx, &entry.target, &[], folder, Source::Api, now)?;
        }
        tx.execute(
            "INSERT INTO client_key_enrolments (target, key, folder, offers, waiting) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                target,
                key.id,
                key.folder,
                offers.as_str(),
                i64::from(waiting)
            ],
        )?;
        tx.execute(
            "UPDATE client_keys SET enrolled = enrolled + 1, window_at = ?2, window_count = ?3 \
             WHERE id = ?1",
            params![key.id, window_at, window_count + 1],
        )?;
        let event = Event::ClientEnrolled {
            hostname: hostname.to_owned(),
            by_key: Some(ByKey {
                key: key.id.clone(),
                folder: key.folder.clone(),
                shell: shell.clone(),
                waiting,
            }),
        };
        crate::audit::append(&tx, &format!("client:{target}"), &target, &event, now)?;
        tx.commit()?;
        Ok(Ok(KeyEnrolled {
            target,
            shell,
            shell_user: offers.shell().then_some(key.shell_user),
            desktop: offers.desktop(),
            token,
            waiting,
            key: key.id,
        }))
    }

    /// The computers keys enrolled that wait for an admin, by name.
    pub fn waiting_clients(&self) -> Result<Vec<Waiting>> {
        let rows = self
            .conn
            .prepare_cached(
                "SELECT e.target, c.hostname, e.key, e.folder, c.enrolled_at \
                 FROM client_key_enrolments e JOIN clients c ON c.target = e.target \
                 WHERE e.waiting = 1 ORDER BY e.target",
            )?
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?
            .collect::<crate::db::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(target, hostname, key, folder, enrolled_at)| {
                Ok(Waiting {
                    shell: shells_of(&self.conn, &target)?.into_iter().next(),
                    target,
                    hostname,
                    key,
                    folder,
                    enrolled_at,
                })
            })
            .collect()
    }

    /// Whether the client target `target` was enrolled by a key and waits for an admin.
    pub fn client_waiting(&self, target: &str) -> Result<bool> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM client_key_enrolments WHERE target = ?1 AND \
                 waiting = 1)",
            )?
            .query_row(params![target], |r| r.get(0))?)
    }

    /// The waiting computer `target`'s row in `tx`: its folder and what it offers.
    fn waiting_row(
        tx: &crate::db::Connection,
        target: &str,
    ) -> Result<Option<(Option<String>, Offers)>> {
        Ok(tx
            .query_row(
                "SELECT folder, offers FROM client_key_enrolments WHERE target = ?1 AND \
                 waiting = 1",
                params![target],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
            .map(|(folder, offers)| (folder, Offers::parse(&offers).unwrap_or(Offers::Desktop))))
    }

    /// Admits the waiting computer `target`, audited as `actor` (`client.admitted`): it and its
    /// shell go in the key's folder, under the folder's grants. `false`: no such computer waits.
    pub fn client_admit(&mut self, target: &str, actor: &str, now: i64) -> Result<bool> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let Some((folder, offers)) = Self::waiting_row(&tx, target)? else {
            return Ok(false);
        };
        if offers.desktop() {
            crate::groups::set_member(&tx, target, folder.as_deref(), now)?;
        }
        for shell in shells_of(&tx, target)? {
            crate::groups::set_member(&tx, &shell, folder.as_deref(), now)?;
        }
        tx.execute(
            "UPDATE client_key_enrolments SET waiting = 0 WHERE target = ?1",
            params![target],
        )?;
        crate::audit::append(&tx, actor, target, &Event::ClientAdmitted { folder }, now)?;
        tx.commit()?;
        Ok(true)
    }

    /// Refuses the waiting computer `target`, audited as `actor` (`client.refused`): its targets
    /// are removed, and its client is told so and stops. `false`: no such computer waits.
    pub fn client_refuse(&mut self, target: &str, actor: &str, now: i64) -> Result<bool> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        if Self::waiting_row(&tx, target)?.is_none() {
            return Ok(false);
        }
        let shells = shells_of(&tx, target)?;
        let node = self.node.clone().unwrap_or_default();
        crate::salsa_client::client_removed(&tx, target, &node, now)?;
        for name in shells.iter().map(String::as_str).chain([target]) {
            tx.execute("DELETE FROM targets WHERE name = ?1", params![name])?;
        }
        let event = Event::ClientRefused {
            shell: shells.into_iter().next(),
        };
        crate::audit::append(&tx, actor, target, &event, now)?;
        tx.commit()?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
