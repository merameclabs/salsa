//! The Salsa client's updates: an admin's choice of whether the clients take
//! the builds their server offers, and what each client said of its own build.
//!
//! - **The choice** ([`Mode`]): off (the default), on, or a share of each system's fleet at a
//!   time, which an admin raises to move it on. `salsa target updates` writes it
//!   ([`Store::client_updates_set`]), audited as `client_updates.set`.
//! - **The client build key's public key**, which `salsa target updates sign` writes as it signs a
//!   build ([`Store::client_build_key_set`]): the edge offers it with each build, and a client
//!   keeps the first it is given.
//! - **What each client said** as its link last opened ([`ClientSaid`], `client_builds`): its
//!   version, its build's SHA-256 and its system, which Connections counts, and which the edge's
//!   rollout reads for a share of the fleet. Written in the link's own transaction
//!   ([`Store::client_linked`]): no store call of its own.
//! - **A build a client couldn't take** (it didn't link, or its signature didn't hold): the client
//!   says so as it links again on its old build, and the build is halted (`halted_*`): no client
//!   is offered it from then on, on any node, until an admin chooses again. Audited as the client
//!   target, `client.update_failed`.

use anyhow::{Result, bail};

use crate::audit::Event;
use crate::db::{Connection, OptionalExtension, params};
use crate::store::Store;

/// Whether `signature` (standard base64, a build's `.sig`) is the client build key `public`'s
/// (standard base64) over the build `file` whose SHA-256 is `sha256`: the message
/// `salsa_keys::client_build::message` signs, and the client checks.
pub fn signature_holds(public: &str, file: &str, sha256: &str, signature: &str) -> bool {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    let (Ok(public), Ok(signature)) = (
        STANDARD.decode(public.trim()),
        STANDARD.decode(signature.trim()),
    ) else {
        return false;
    };
    let message = [
        b"salsa-client build v1" as &[u8],
        file.as_bytes(),
        sha256.as_bytes(),
    ]
    .join(&0);
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public)
        .verify(&message, &signature)
        .is_ok()
}

/// The most bytes of a client's own words that are kept: its version, its system, a failure's
/// message.
pub const SAID_MAX: usize = 300;

/// Whether the clients take the builds their server offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    On,
    /// This percent of each system's fleet at a time, 1 to 99.
    Share(u8),
}

impl Mode {
    /// `off`, `on`, or a share: `10%`.
    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "off" => return Ok(Self::Off),
            "on" => return Ok(Self::On),
            _ => {}
        }
        let share: u8 = text
            .strip_suffix('%')
            .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
            .unwrap_or_default()
            .parse()
            .ok()
            .filter(|n| (1..=100).contains(n))
            .ok_or_else(|| {
                anyhow::anyhow!("{text:?}: give off, on, or a share of the fleet, 1% to 100%")
            })?;
        Ok(if share == 100 {
            Self::On
        } else {
            Self::Share(share)
        })
    }

    /// As [`Mode::parse`] reads it.
    pub fn as_string(self) -> String {
        match self {
            Self::Off => "off".to_owned(),
            Self::On => "on".to_owned(),
            Self::Share(n) => format!("{n}%"),
        }
    }

    fn of_row(mode: &str, share: i64) -> Self {
        match mode {
            "on" => Self::On,
            "share" => Self::Share(share.clamp(1, 99) as u8),
            _ => Self::Off,
        }
    }

    /// How many of a system's `fleet` computers may be on a new build at once: none when off, a
    /// share's floor (none of fewer than 10 at 10%).
    pub fn allowed(self, fleet: usize) -> usize {
        match self {
            Self::Off => 0,
            Self::On => fleet,
            Self::Share(share) => fleet * usize::from(share) / 100,
        }
    }

    fn to_row(self) -> (&'static str, i64) {
        match self {
            Self::Off => ("off", 100),
            Self::On => ("on", 100),
            Self::Share(n) => ("share", i64::from(n)),
        }
    }
}

/// A build no client is offered, because a client couldn't take it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Halted {
    /// The build's SHA-256.
    pub build: String,
    /// The client target that couldn't take it.
    pub target: String,
    /// What its client said.
    pub message: String,
    pub at: i64,
}

/// The admin's choice, and what goes with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Updates {
    pub mode: Mode,
    /// The client build key's public key (standard base64), once a build was signed.
    pub build_key: Option<String>,
    pub halted: Option<Halted>,
    /// Who chose, and when: empty and 0 before anyone did.
    pub changed_by: String,
    pub changed_at: i64,
}

impl Default for Updates {
    fn default() -> Self {
        Self {
            mode: Mode::Off,
            build_key: None,
            halted: None,
            changed_by: String::new(),
            changed_at: 0,
        }
    }
}

/// What a client says of itself as its link opens (its link's headers).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientSaid {
    pub version: String,
    /// Its program's SHA-256, 64 lowercase hex digits.
    pub build: String,
    /// Its system and architecture, as its download's name says them: `linux-x86_64`.
    pub platform: String,
    /// A build it couldn't take since its last link: the build's SHA-256, and why.
    pub failed: Option<(String, String)>,
}

/// A client's build, as its link last said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientBuild {
    pub target: String,
    pub version: String,
    pub build: String,
    pub platform: String,
    pub seen_at: i64,
}

/// Whether `text` is a SHA-256 in lowercase hex.
pub fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `text` names a system and architecture: letters, digits, `-` and `_`, 1 to 40.
pub fn is_platform(text: &str) -> bool {
    (1..=40).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn clip(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(SAID_MAX)
        .collect()
}

/// In `conn`'s transaction, the link of `target` just placed: what its client said, and the
/// build it couldn't take halted.
pub(crate) fn record(conn: &Connection, target: &str, said: &ClientSaid, now: i64) -> Result<()> {
    if !is_sha256(&said.build) || !is_platform(&said.platform) {
        bail!("a client's build is a SHA-256 and its system a name");
    }
    conn.execute(
        "INSERT INTO client_builds (target, version, build, platform, seen_at) \
         VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (target) DO UPDATE SET \
           version = excluded.version, build = excluded.build, platform = excluded.platform, \
           seen_at = excluded.seen_at",
        params![target, clip(&said.version), said.build, said.platform, now],
    )?;
    let Some((build, message)) = &said.failed else {
        return Ok(());
    };
    if !is_sha256(build) {
        return Ok(());
    }
    let message = clip(message);
    conn.execute(
        "INSERT INTO client_updates (id, halted_build, halted_target, halted_message, halted_at) \
         VALUES (1, ?1, ?2, ?3, ?4) ON CONFLICT (id) DO UPDATE SET \
           halted_build = excluded.halted_build, halted_target = excluded.halted_target, \
           halted_message = excluded.halted_message, halted_at = excluded.halted_at",
        params![build, target, message, now],
    )?;
    let event = Event::ClientUpdateFailed {
        build: build.clone(),
        message,
    };
    crate::audit::append(conn, &format!("client:{target}"), target, &event, now)?;
    Ok(())
}

impl Store {
    /// The admin's choice, and the build that is halted.
    pub fn client_updates(&self) -> Result<Updates> {
        let row = self
            .conn
            .query_row(
                "SELECT mode, share, build_key, halted_build, halted_target, halted_message, \
                   halted_at, changed_by, changed_at FROM client_updates WHERE id = 1",
                params![],
                |r| {
                    let mode: String = r.get(0)?;
                    let halted = match (
                        r.get::<_, Option<String>>(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ) {
                        (Some(build), Some(target), Some(message), Some(at)) => Some(Halted {
                            build,
                            target,
                            message,
                            at,
                        }),
                        _ => None,
                    };
                    Ok(Updates {
                        mode: Mode::of_row(&mode, r.get(1)?),
                        build_key: r.get(2)?,
                        halted,
                        changed_by: r.get(7)?,
                        changed_at: r.get(8)?,
                    })
                },
            )
            .optional()?;
        Ok(row.unwrap_or_default())
    }

    /// Sets the admin's choice, audited as `actor` (`client_updates.set`). A halted build is
    /// offered again from then on: choosing again is the admin's word that it may be.
    pub fn client_updates_set(&mut self, mode: Mode, actor: &str, now: i64) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let (name, share) = mode.to_row();
        tx.execute(
            "INSERT INTO client_updates (id, mode, share, changed_by, changed_at) \
             VALUES (1, ?1, ?2, ?3, ?4) ON CONFLICT (id) DO UPDATE SET \
               mode = excluded.mode, share = excluded.share, changed_by = excluded.changed_by, \
               changed_at = excluded.changed_at, halted_build = NULL, halted_target = NULL, \
               halted_message = NULL, halted_at = NULL",
            params![name, share, actor, now],
        )?;
        let event = Event::ClientUpdatesSet {
            mode: mode.as_string(),
        };
        crate::audit::append(&tx, actor, "client_updates", &event, now)?;
        tx.commit()?;
        Ok(())
    }

    /// Keeps the client build key's public key (standard base64), which the edge offers with each
    /// build. Whether it changed.
    pub fn client_build_key_set(&mut self, key: &str) -> Result<bool> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let old: Option<String> = tx
            .query_row(
                "SELECT build_key FROM client_updates WHERE id = 1",
                params![],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        if old.as_deref() == Some(key) {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO client_updates (id, build_key) VALUES (1, ?1) \
             ON CONFLICT (id) DO UPDATE SET build_key = excluded.build_key",
            params![key],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Each client's build, as its link last said, by target.
    pub fn client_builds(&self) -> Result<Vec<ClientBuild>> {
        let mut statement = self.conn.prepare_cached(
            "SELECT target, version, build, platform, seen_at FROM client_builds ORDER BY target",
        )?;
        let rows = statement.query_map(params![], |r| {
            Ok(ClientBuild {
                target: r.get(0)?,
                version: r.get(1)?,
                build: r.get(2)?,
                platform: r.get(3)?,
                seen_at: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests;
