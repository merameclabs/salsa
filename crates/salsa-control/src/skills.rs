//! Skills: a task a person teaches Salsa once, in writing, and starts runs from.
//! Each has a name (the target names' rule, one namespace for the server), a description, its
//! instructions in Markdown, the targets it may use (none: any the person may), and the names of
//! its inputs (`change_id`, `service`), which a run fills in.
//!
//! - **Who sees one:** its owner (who wrote it first), whoever holds one of its roles, and an
//!   admin; `--dev`'s user every one. Anyone else is told nothing of it but, when they try to
//!   make one of the same name, that the name is taken.
//! - **Who changes or removes one:** its owner and an admin. Only an admin sets its roles, which
//!   is how a skill is shared.
//! - **Its targets:** a target a write adds must be one the writer may use (an admin: one that
//!   exists), so that a mistyped name isn't saved. One it already names stays, whoever writes.
//! - **Its version** is 1 when made, and one more at each change: a run names the version it was
//!   started from, and keeps that version's instructions.
//! - **Its earlier versions** are kept as they were written, the newest [`MAX_VERSIONS`], and go
//!   with it: who may change it reads them ([`Store::skill_versions`]) and brings one back by
//!   writing it again, a new version like any other. A change of its roles alone keeps none: it
//!   says the same.
//! - **Audit**, as the caller: `skill.set` (never the instructions) and `skill.removed`.

use crate::db::{OptionalExtension, params};
use anyhow::Result;
use salsa_ipc::keys::Precondition;
use serde_json::{Value, json};

use crate::store::Store;
use crate::validate;

/// The longest description, in characters.
pub const MAX_DESCRIPTION: usize = 280;
/// The longest instructions, in characters.
pub const MAX_INSTRUCTIONS: usize = 20_000;
/// The most targets a skill names: a run's most.
pub const MAX_TARGETS: usize = 8;
/// The most inputs a skill names.
pub const MAX_INPUTS: usize = 16;
/// The longest input's name, in bytes.
pub const MAX_INPUT_NAME: usize = 32;
/// The most roles a skill is shared with.
pub const MAX_ROLES: usize = 64;
/// The most earlier versions kept of a skill, the newest.
pub const MAX_VERSIONS: usize = 20;
/// The rule of an input's name.
pub const INPUT_RULE: &str = "an input's name must match ^[a-z][a-z0-9_]{0,31}$";

/// A skill, as the store holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    /// The `u-…` (or `dev`, `sp-…`) who wrote it first.
    pub owner: String,
    /// The owner's name, as read: the user's name (else their email), or the service
    /// principal's; `None` for `dev` or one removed.
    pub owner_name: Option<String>,
    pub settings: Settings,
    pub version: u64,
    pub created_at: i64,
    pub updated_at: i64,
}

/// What a skill said before a change of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub version: u64,
    pub description: String,
    pub instructions: String,
    pub targets: Vec<String>,
    pub inputs: Vec<String>,
    pub written_at: i64,
}

/// What a person writes of a skill: `SkillWrite`, members in the schema's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub description: String,
    pub instructions: String,
    /// In the person's order, once each.
    pub targets: Vec<String>,
    /// In the person's order, once each.
    pub inputs: Vec<String>,
    /// Sorted, once each.
    pub roles: Vec<String>,
}

impl Settings {
    /// `{"description", "instructions", "targets", "inputs", "roles"}`.
    pub fn document(&self) -> Value {
        json!({
            "description": self.description,
            "instructions": self.instructions,
            "targets": self.targets,
            "inputs": self.inputs,
            "roles": self.roles,
        })
    }
}

impl Settings {
    /// All but its roles: what a run is told, and where it may go.
    fn says(&self) -> (&str, &str, &[String], &[String]) {
        (
            &self.description,
            &self.instructions,
            &self.targets,
            &self.inputs,
        )
    }
}

impl Skill {
    /// Its tag: the first 32 hex digits of SHA-256 over its settings, owner and version.
    pub fn etag(&self) -> String {
        let mut doc = self.settings.document();
        doc["owner"] = self.owner.clone().into();
        doc["version"] = self.version.into();
        crate::settings::etag(&doc)
    }
}

/// Who asks: their id, whether they are an admin, and the roles they hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Viewer {
    pub id: String,
    /// An admin (or `--dev`'s user) sees and changes every skill, and sets roles.
    pub admin: bool,
    pub roles: Vec<String>,
}

impl Viewer {
    /// Whether they see `skill`: its owner, one of its roles, or an admin.
    pub fn sees(&self, skill: &Skill) -> bool {
        self.admin
            || skill.owner == self.id
            || skill.settings.roles.iter().any(|r| self.roles.contains(r))
    }

    /// Whether they may change or remove `skill`: its owner, or an admin.
    pub fn may_change(&self, skill: &Skill) -> bool {
        self.admin || skill.owner == self.id
    }
}

/// A line of 1 to `max` characters (a description): [`check_text`], and no control character, so
/// no newline. The reason it isn't.
pub fn check_line(text: &str, max: usize) -> Result<(), String> {
    check_text(text, max)?;
    if text.chars().any(char::is_control) {
        return Err("must be one line, with no newline or other control character".into());
    }
    Ok(())
}

/// A skill's name: the target names' rule.
pub fn check_name(name: &str) -> Result<(), String> {
    if validate::valid_name(name) {
        Ok(())
    } else {
        Err("a skill's name must match ^[a-z0-9][a-z0-9-]{0,62}$".into())
    }
}

/// Whether `name` is an input's name: `^[a-z][a-z0-9_]{0,31}$`.
pub fn valid_input(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= MAX_INPUT_NAME
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Text of 1 to `max` characters (instructions, a run's input), with no NUL: the reason it
/// isn't, which names the one rule it breaks (a person reads it under the field).
pub fn check_text(text: &str, max: usize) -> Result<(), String> {
    let length = text.chars().count();
    if text.trim().is_empty() {
        Err("must not be empty".into())
    } else if length > max {
        Err(format!("must be at most {max} characters: it has {length}"))
    } else if text.contains('\0') {
        Err("must not contain a NUL character".into())
    } else {
        Ok(())
    }
}

/// Checks a list of names (targets, inputs, roles): at most `max`, each by `valid`, once each.
pub fn check_names(
    names: &[String],
    max: usize,
    valid: impl Fn(&str) -> Result<(), String>,
) -> Result<(), String> {
    if names.len() > max {
        return Err(format!("at most {max}"));
    }
    for (i, name) in names.iter().enumerate() {
        valid(name)?;
        if names[..i].contains(name) {
            return Err(format!("{name} is named twice"));
        }
    }
    Ok(())
}

/// What [`Store::put_skill`] did.
#[derive(Debug)]
pub enum Put {
    Created(Skill),
    Replaced(Skill),
}

/// Why [`Store::put_skill`] or [`Store::delete_skill`] wrote nothing.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The name is taken: by a skill the caller sees, or one they don't.
    Exists,
    /// No such skill that the caller sees.
    NotFound,
    Stale,
    /// The caller sees it, but it isn't theirs, and they aren't an admin.
    NotYours,
    /// The roles would change, and the caller isn't an admin.
    RolesAdminOnly,
    /// Targets the write adds that the caller may not use: each one's place in the list, and
    /// its name.
    Targets(Vec<(usize, String)>),
}

const COLUMNS: &str =
    "name, owner, description, instructions, targets, inputs, version, created_at, updated_at";

fn list_of(text: &str) -> Vec<String> {
    serde_json::from_str(text).unwrap_or_default()
}

fn row_of(conn: &crate::db::Connection, r: &crate::db::Row<'_>) -> crate::db::Result<Skill> {
    let name: String = r.get(0)?;
    let roles = roles_of(conn, &name)?;
    let owner: String = r.get(1)?;
    let owner_name = crate::invitations::actor_name(conn, &owner)
        .map_err(|e| crate::db::Error::ToSqlConversionFailure(e.into()))?;
    Ok(Skill {
        owner,
        owner_name,
        settings: Settings {
            description: r.get(2)?,
            instructions: r.get(3)?,
            targets: list_of(&r.get::<_, String>(4)?),
            inputs: list_of(&r.get::<_, String>(5)?),
            roles,
        },
        version: r.get::<_, i64>(6)?.max(0) as u64,
        created_at: r.get(7)?,
        updated_at: r.get(8)?,
        name,
    })
}

fn roles_of(conn: &crate::db::Connection, name: &str) -> crate::db::Result<Vec<String>> {
    conn.prepare_cached("SELECT role FROM skill_roles WHERE skill = ?1 ORDER BY role")?
        .query_map(params![name], |r| r.get(0))?
        .collect()
}

fn named(conn: &crate::db::Connection, name: &str) -> crate::db::Result<Option<Skill>> {
    conn.prepare_cached(&format!("SELECT {COLUMNS} FROM skills WHERE name = ?1"))?
        .query_row(params![name], |r| row_of(conn, r))
        .optional()
}

/// Keeps `was`, a skill about to be written over, among its earlier versions, the newest
/// [`MAX_VERSIONS`].
fn keep(conn: &crate::db::Connection, was: &Skill) -> crate::db::Result<()> {
    conn.execute(
        "INSERT INTO skill_versions (skill, version, description, instructions, targets, inputs, \
           written_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            was.name,
            was.version as i64,
            was.settings.description,
            was.settings.instructions,
            json!(was.settings.targets).to_string(),
            json!(was.settings.inputs).to_string(),
            was.updated_at
        ],
    )?;
    conn.execute(
        "DELETE FROM skill_versions WHERE skill = ?1 AND version NOT IN \
           (SELECT version FROM skill_versions WHERE skill = ?1 ORDER BY version DESC LIMIT ?2)",
        params![was.name, MAX_VERSIONS as i64],
    )?;
    Ok(())
}

impl Store {
    /// What the skill `name` said before its changes, newest first: for who may change it, since
    /// what was taken out of a skill before it was shared is no reader's.
    pub fn skill_versions(
        &self,
        viewer: &Viewer,
        name: &str,
    ) -> Result<Result<Vec<Version>, Refusal>> {
        match self.skill(viewer, name)? {
            None => return Ok(Err(Refusal::NotFound)),
            Some(s) if !viewer.may_change(&s) => return Ok(Err(Refusal::NotYours)),
            Some(_) => {}
        }
        let kept = self
            .conn
            .prepare_cached(
                "SELECT version, description, instructions, targets, inputs, written_at \
                 FROM skill_versions WHERE skill = ?1 ORDER BY version DESC",
            )?
            .query_map(params![name], |r| {
                Ok(Version {
                    version: r.get::<_, i64>(0)?.max(0) as u64,
                    description: r.get(1)?,
                    instructions: r.get(2)?,
                    targets: list_of(&r.get::<_, String>(3)?),
                    inputs: list_of(&r.get::<_, String>(4)?),
                    written_at: r.get(5)?,
                })
            })?
            .collect::<crate::db::Result<_>>()?;
        Ok(Ok(kept))
    }

    /// The skills `viewer` sees, by name.
    pub fn skills(&self, viewer: &Viewer) -> Result<Vec<Skill>> {
        let conn = &self.conn;
        let all: Vec<Skill> = conn
            .prepare_cached(&format!("SELECT {COLUMNS} FROM skills ORDER BY name"))?
            .query_map([], |r| row_of(conn, r))?
            .collect::<crate::db::Result<_>>()?;
        Ok(all.into_iter().filter(|s| viewer.sees(s)).collect())
    }

    /// The skill `name`, if `viewer` sees it.
    pub fn skill(&self, viewer: &Viewer, name: &str) -> Result<Option<Skill>> {
        Ok(named(&self.conn, name)?.filter(|s| viewer.sees(s)))
    }

    /// `skill_put`: writes the skill `name` with `settings` (checked) if `precondition` holds and
    /// `viewer` may, audited as them (`skill.set`), in one transaction with the checks. A new
    /// skill is theirs, version 1; a change keeps its owner and counts its version up. A target
    /// it didn't name before must be one of `usable`: the targets `viewer` may name.
    pub fn put_skill(
        &mut self,
        name: &str,
        settings: &Settings,
        precondition: &Precondition,
        viewer: &Viewer,
        usable: &[String],
        now: i64,
    ) -> Result<Result<Put, Refusal>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let current = named(&tx, name)?;
        let seen = current.as_ref().filter(|c| viewer.sees(c));
        match (precondition, &current, seen) {
            (Precondition::Absent, Some(_), _) => return Ok(Err(Refusal::Exists)),
            (Precondition::Absent, None, _) => {}
            (_, _, None) => return Ok(Err(Refusal::NotFound)),
            (_, _, Some(c)) if !viewer.may_change(c) => return Ok(Err(Refusal::NotYours)),
            (Precondition::Etag(tag), _, Some(c)) if *tag != c.etag() => {
                return Ok(Err(Refusal::Stale));
            }
            _ => {}
        }
        let roles_before: &[String] = current.as_ref().map_or(&[], |c| &c.settings.roles);
        if !viewer.admin && settings.roles != roles_before {
            return Ok(Err(Refusal::RolesAdminOnly));
        }
        let targets_before: &[String] = current.as_ref().map_or(&[], |c| &c.settings.targets);
        let unusable: Vec<(usize, String)> = settings
            .targets
            .iter()
            .enumerate()
            .filter(|(_, t)| !targets_before.contains(t) && !usable.contains(t))
            .map(|(i, t)| (i, t.clone()))
            .collect();
        if !unusable.is_empty() {
            return Ok(Err(Refusal::Targets(unusable)));
        }
        let (owner, version, created_at) = match &current {
            Some(c) => (c.owner.clone(), c.version + 1, c.created_at),
            None => (viewer.id.clone(), 1, now),
        };
        if let Some(was) = current
            .as_ref()
            .filter(|c| c.settings.says() != settings.says())
        {
            keep(&tx, was)?;
        }
        tx.execute(
            "INSERT INTO skills (name, owner, description, instructions, targets, inputs, \
               version, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
             ON CONFLICT(name) DO UPDATE SET description = ?3, instructions = ?4, targets = ?5, \
               inputs = ?6, version = ?7, updated_at = ?9",
            params![
                name,
                owner,
                settings.description,
                settings.instructions,
                json!(settings.targets).to_string(),
                json!(settings.inputs).to_string(),
                version as i64,
                created_at,
                now
            ],
        )?;
        tx.execute("DELETE FROM skill_roles WHERE skill = ?1", params![name])?;
        for role in &settings.roles {
            tx.execute(
                "INSERT INTO skill_roles (skill, role) VALUES (?1, ?2)",
                params![name, role],
            )?;
        }
        let event = crate::audit::Event::SkillSet {
            owner,
            version,
            targets: settings.targets.clone(),
            inputs: settings.inputs.clone(),
            roles: settings.roles.clone(),
        };
        crate::audit::append(&tx, &viewer.id, name, &event, now)?;
        let written =
            named(&tx, name)?.ok_or_else(|| anyhow::anyhow!("skill {name} wasn't written"))?;
        tx.commit()?;
        Ok(Ok(if current.is_none() {
            Put::Created(written)
        } else {
            Put::Replaced(written)
        }))
    }

    /// `skill_delete`: removes the skill `name` if `precondition` holds and `viewer` may, audited
    /// as them (`skill.removed`).
    pub fn delete_skill(
        &mut self,
        name: &str,
        precondition: &Precondition,
        viewer: &Viewer,
        now: i64,
    ) -> Result<Result<(), Refusal>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let Some(before) = named(&tx, name)?.filter(|s| viewer.sees(s)) else {
            return Ok(Err(Refusal::NotFound));
        };
        if !viewer.may_change(&before) {
            return Ok(Err(Refusal::NotYours));
        }
        match precondition {
            Precondition::Absent => return Ok(Err(Refusal::Exists)),
            Precondition::Etag(tag) if *tag != before.etag() => return Ok(Err(Refusal::Stale)),
            Precondition::Etag(_) | Precondition::Exists => {}
        }
        tx.execute("DELETE FROM skill_roles WHERE skill = ?1", params![name])?;
        tx.execute("DELETE FROM skill_versions WHERE skill = ?1", params![name])?;
        tx.execute("DELETE FROM skills WHERE name = ?1", params![name])?;
        let event = crate::audit::Event::SkillRemoved {
            version: before.version,
        };
        crate::audit::append(&tx, &viewer.id, name, &event, now)?;
        tx.commit()?;
        Ok(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(roles: &[&str]) -> Settings {
        Settings {
            description: "File a change request".into(),
            instructions: "# Steps\n\n1. Open the form.\n2. Fill in {change_id}.".into(),
            targets: vec!["dev-ssh".into()],
            inputs: vec!["change_id".into()],
            roles: roles.iter().map(|r| (*r).to_owned()).collect(),
        }
    }

    fn viewer(id: &str, admin: bool, roles: &[&str]) -> Viewer {
        Viewer {
            id: id.into(),
            admin,
            roles: roles.iter().map(|r| (*r).to_owned()).collect(),
        }
    }

    #[test]
    fn input_names_and_lists_are_checked() {
        for good in ["change_id", "s", "a1_b2"] {
            assert!(valid_input(good), "{good}");
        }
        for bad in ["", "1a", "Change", "a-b", "a b", &"a".repeat(33)] {
            assert!(!valid_input(bad), "{bad}");
        }
        let names = |n: &[&str]| n.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let ok = |_: &str| Ok(());
        assert!(check_names(&names(&["a", "b"]), 2, ok).is_ok());
        assert!(check_names(&names(&["a", "b", "c"]), 2, ok).is_err());
        assert!(check_names(&names(&["a", "a"]), 2, ok).is_err());
        // Each reason names the one rule broken: a person reads it under a field.
        assert_eq!(check_text("  ", 10).unwrap_err(), "must not be empty");
        assert_eq!(
            check_text("hello", 4).unwrap_err(),
            "must be at most 4 characters: it has 5"
        );
        assert_eq!(
            check_text("a\0", 4).unwrap_err(),
            "must not contain a NUL character"
        );
        assert!(check_text("hello", 5).is_ok());
        assert!(check_text("two\nlines", 10).is_ok());
        assert_eq!(
            check_line("two\nlines", 10).unwrap_err(),
            "must be one line, with no newline or other control character"
        );
        assert!(check_line("a\tb", 10).is_err());
        assert!(check_line("a\0", 10).is_err());
        assert!(check_line("  ", 10).is_err());
        assert!(check_line("hello", 4).is_err());
        assert!(check_line("Restart a service, safely", 30).is_ok());
    }

    #[test]
    fn skills_are_seen_by_owner_role_and_admin_and_changed_by_owner_and_admin() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let alice = viewer("u-alice", false, &["ops"]);
        let erin = viewer("u-erin", false, &["prod"]);
        let frank = viewer("u-frank", true, &[]);
        // Each may name dev-ssh, as far as the store knows.
        let usable = vec!["dev-ssh".to_owned()];
        let Ok(Put::Created(made)) = store
            .put_skill(
                "deploy",
                &settings(&[]),
                &Precondition::Absent,
                &alice,
                &usable,
                10,
            )
            .unwrap()
        else {
            panic!("not created");
        };
        assert_eq!((made.owner.as_str(), made.version), ("u-alice", 1));
        // A person sets no roles: only an admin shares a skill.
        assert_eq!(
            store
                .put_skill(
                    "other",
                    &settings(&["ops"]),
                    &Precondition::Absent,
                    &alice,
                    &usable,
                    10,
                )
                .unwrap()
                .unwrap_err(),
            Refusal::RolesAdminOnly
        );
        // Erin doesn't see it, and may only learn its name is taken.
        assert!(store.skills(&erin).unwrap().is_empty());
        assert!(store.skill(&erin, "deploy").unwrap().is_none());
        for (precondition, refusal) in [
            (Precondition::Absent, Refusal::Exists),
            (Precondition::Exists, Refusal::NotFound),
            (Precondition::Etag(made.etag()), Refusal::NotFound),
        ] {
            assert_eq!(
                store
                    .put_skill("deploy", &settings(&[]), &precondition, &erin, &usable, 11)
                    .unwrap()
                    .unwrap_err(),
                refusal
            );
        }
        assert_eq!(
            store
                .delete_skill("deploy", &Precondition::Exists, &erin, 11)
                .unwrap()
                .unwrap_err(),
            Refusal::NotFound
        );
        // The admin sees it, and shares it with prod: erin sees it, and may use but not change it.
        assert_eq!(store.skills(&frank).unwrap().len(), 1);
        let Ok(Put::Replaced(shared)) = store
            .put_skill(
                "deploy",
                &settings(&["prod"]),
                &Precondition::Etag(made.etag()),
                &frank,
                &usable,
                12,
            )
            .unwrap()
        else {
            panic!("not shared");
        };
        assert_eq!(
            (shared.owner.as_str(), shared.version, shared.created_at),
            ("u-alice", 2, 10)
        );
        assert_ne!(shared.etag(), made.etag());
        assert_eq!(store.skill(&erin, "deploy").unwrap().unwrap(), shared);
        assert_eq!(
            store
                .put_skill(
                    "deploy",
                    &settings(&["prod"]),
                    &Precondition::Exists,
                    &erin,
                    &usable,
                    13,
                )
                .unwrap()
                .unwrap_err(),
            Refusal::NotYours
        );
        assert_eq!(
            store
                .delete_skill("deploy", &Precondition::Exists, &erin, 13)
                .unwrap()
                .unwrap_err(),
            Refusal::NotYours
        );
        // Alice changes her words, keeping the roles she may not change; the old tag is stale.
        let mut words = settings(&["prod"]);
        words.instructions = "Do it differently.".into();
        assert_eq!(
            store
                .put_skill(
                    "deploy",
                    &words,
                    &Precondition::Etag(made.etag()),
                    &alice,
                    &usable,
                    13,
                )
                .unwrap()
                .unwrap_err(),
            Refusal::Stale
        );
        assert_eq!(
            store
                .put_skill(
                    "deploy",
                    &settings(&[]),
                    &Precondition::Exists,
                    &alice,
                    &usable,
                    13
                )
                .unwrap()
                .unwrap_err(),
            Refusal::RolesAdminOnly
        );
        let Ok(Put::Replaced(changed)) = store
            .put_skill("deploy", &words, &Precondition::Exists, &alice, &usable, 13)
            .unwrap()
        else {
            panic!("not changed");
        };
        assert_eq!(changed.version, 3);
        assert_eq!(changed.settings.instructions, "Do it differently.");
        // She removes it, audited both ways.
        store
            .delete_skill("deploy", &Precondition::Etag(changed.etag()), &alice, 14)
            .unwrap()
            .unwrap();
        assert!(store.skill(&frank, "deploy").unwrap().is_none());
        let entries: Vec<String> = store
            .conn
            .prepare("SELECT entry FROM audit ORDER BY seq")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<crate::db::Result<_>>()
            .unwrap();
        let actions: Vec<String> = entries
            .iter()
            .map(|e| serde_json::from_str::<Value>(e).unwrap())
            .filter(|e| e["subject"] == "deploy")
            .map(|e| e["action"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            actions,
            ["skill.set", "skill.set", "skill.set", "skill.removed"]
        );
    }

    /// Each change keeps what the skill said before it, the newest [`MAX_VERSIONS`], for who may
    /// change it; one of its roles alone keeps nothing, and all go with the skill.
    #[test]
    fn a_skills_earlier_versions_are_kept_for_who_may_change_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let alice = viewer("u-alice", false, &[]);
        let erin = viewer("u-erin", false, &["prod"]);
        let frank = viewer("u-frank", true, &[]);
        let usable = vec!["dev-ssh".to_owned()];
        let put = |store: &mut Store, says: &str, roles: &[&str], who: &Viewer, now| {
            let mut words = settings(roles);
            words.instructions = says.into();
            let first = store.skill(&frank, "deploy").unwrap().is_none();
            let precondition = if first {
                Precondition::Absent
            } else {
                Precondition::Exists
            };
            store
                .put_skill("deploy", &words, &precondition, who, &usable, now)
                .unwrap()
                .unwrap();
        };
        put(&mut store, "One.", &[], &alice, 10);
        assert_eq!(store.skill_versions(&alice, "deploy").unwrap(), Ok(vec![]));
        assert_eq!(
            store.skill_versions(&erin, "deploy").unwrap(),
            Err(Refusal::NotFound)
        );
        put(&mut store, "Two.", &[], &alice, 11);
        // Shared, it says the same: version 3 keeps no version 2.
        put(&mut store, "Two.", &["prod"], &frank, 12);
        let kept = store.skill_versions(&frank, "deploy").unwrap().unwrap();
        let first = settings(&[]);
        assert_eq!(
            kept,
            [Version {
                version: 1,
                description: first.description,
                instructions: "One.".into(),
                targets: first.targets,
                inputs: first.inputs,
                written_at: 10,
            }]
        );
        // Who only uses it reads none of what it said before it was shared.
        assert_eq!(
            store.skill_versions(&erin, "deploy").unwrap(),
            Err(Refusal::NotYours)
        );
        for i in 0..MAX_VERSIONS as i64 + 5 {
            put(&mut store, &format!("Go {i}."), &["prod"], &alice, 20 + i);
        }
        let kept = store.skill_versions(&alice, "deploy").unwrap().unwrap();
        assert_eq!(kept.len(), MAX_VERSIONS);
        let now = store.skill(&alice, "deploy").unwrap().unwrap().version;
        assert_eq!(kept[0].version, now - 1);
        assert_eq!(kept[MAX_VERSIONS - 1].version, now - MAX_VERSIONS as u64);
        // Removed, and made again by its name, it has none of them.
        store
            .delete_skill("deploy", &Precondition::Exists, &alice, 60)
            .unwrap()
            .unwrap();
        put(&mut store, "Anew.", &[], &alice, 61);
        assert_eq!(store.skill_versions(&alice, "deploy").unwrap(), Ok(vec![]));
    }

    /// A target a write adds must be one the writer may name: a mistyped name isn't saved. One
    /// the skill already names stays, whoever writes (an admin sharing it who may not use it,
    /// its owner once the target is gone).
    #[test]
    fn a_write_adds_only_targets_its_writer_may_use() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let alice = viewer("u-alice", false, &["ops"]);
        let frank = viewer("u-frank", true, &[]);
        let hers = vec!["dev-ssh".to_owned(), "dev-vnc".to_owned()];
        let mut typo = settings(&[]);
        typo.targets = vec!["dev-ssh".into(), "nope-target".into(), "dev-vnc".into()];
        assert_eq!(
            store
                .put_skill("deploy", &typo, &Precondition::Absent, &alice, &hers, 10)
                .unwrap()
                .unwrap_err(),
            Refusal::Targets(vec![(1, "nope-target".into())])
        );
        assert!(store.skill(&alice, "deploy").unwrap().is_none());
        store
            .put_skill(
                "deploy",
                &settings(&[]),
                &Precondition::Absent,
                &alice,
                &hers,
                10,
            )
            .unwrap()
            .unwrap();
        // Frank may use no target: he shares it as it is, and may not add one.
        let shared = settings(&["prod"]);
        let Ok(Put::Replaced(now)) = store
            .put_skill("deploy", &shared, &Precondition::Exists, &frank, &[], 11)
            .unwrap()
        else {
            panic!("not shared");
        };
        assert_eq!(now.settings.targets, ["dev-ssh"]);
        let mut more = shared.clone();
        more.targets.push("dev-vnc".into());
        assert_eq!(
            store
                .put_skill("deploy", &more, &Precondition::Exists, &frank, &[], 12)
                .unwrap()
                .unwrap_err(),
            Refusal::Targets(vec![(1, "dev-vnc".into())])
        );
        // Dev-ssh gone from alice's targets, she still changes the skill's words; a target she
        // took out is one she adds again only while it is hers.
        let mut words = shared.clone();
        words.description = "File it".into();
        store
            .put_skill("deploy", &words, &Precondition::Exists, &alice, &[], 13)
            .unwrap()
            .unwrap();
        // A precondition's refusal comes first: nothing of her targets is said of a skill that
        // is there already.
        assert_eq!(
            store
                .put_skill("deploy", &typo, &Precondition::Absent, &alice, &hers, 14)
                .unwrap()
                .unwrap_err(),
            Refusal::Exists
        );
    }
}
