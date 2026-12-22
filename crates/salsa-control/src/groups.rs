//! Targets in folders: a tree of folders, as Guacamole's connection groups are,
//! with roles granted on a folder that every target in it and in its subfolders inherits.
//!
//! - **A folder is its path:** segments joined by `/` (`floor-3/east`), each a name as a target's
//!   is, at most [`MAX_DEPTH`] deep. Every folder but a top one has its parent as a row too: a
//!   folder named anywhere (a target put in it, a grant made on it) is made with its parents.
//! - **A target is in at most one folder** (`target_group_members`), and a folder's roles
//!   (`target_group_roles`) let their holders use it as the target's own roles do. Whether a
//!   principal may use a target is still one SQL condition ([`granted_sql`] beside the target's
//!   roles in `inventory.rs`'s `roles_may_use`), so a page of targets is still a page of rows, and
//!   the access sweep ([`crate::inventory`]'s `usable_target`) ends the sessions of a target moved
//!   out of a folder as it does those of a removed role.
//! - **Moving a folder** (a rename is a move) moves its subfolders, its targets and its grants
//!   with it. **Removing one** that holds targets or folders is refused with what it holds, unless
//!   asked to remove them too: its subfolders go, and every target in it or in them is put in the
//!   removed folder's parent (none, at the top). A target is never removed with a folder.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use salsa_ipc::keys::Precondition;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::Principal;
use crate::db::{OptionalExtension, Value, params};
use crate::inventory::Added;
use crate::store::Store;

/// The deepest a folder is: `a/b/c/d/e/f/g/h`.
pub const MAX_DEPTH: usize = 8;

/// The longest path: [`MAX_DEPTH`] names of the longest, and the `/`s between them.
pub const MAX_PATH: usize = MAX_DEPTH * (crate::validate::MAX_NAME + 1) - 1;

/// A folder's path: 1 to [`MAX_DEPTH`] names joined by `/`, each `^[a-z0-9][a-z0-9-]{0,62}$`.
pub fn check_path(label: &str, path: &str) -> Result<(), String> {
    let segments: Vec<&str> = path.split('/').collect();
    if segments.len() > MAX_DEPTH {
        return Err(format!(
            "{label} {path:?} is {} folders deep; a folder is at most {MAX_DEPTH} deep",
            segments.len()
        ));
    }
    if segments.iter().any(|s| !crate::validate::valid_name(s)) {
        return Err(format!(
            "{label} {path:?} must be folder names joined by /, each matching \
             ^[a-z0-9][a-z0-9-]{{0,62}}$"
        ));
    }
    Ok(())
}

/// The path of `path`'s parent: `""` for a top folder.
pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

/// The last name of `path`: `east` of `floor-3/east`.
pub fn name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// How many folders deep `path` is: 1 for a top folder.
pub fn depth(path: &str) -> usize {
    path.split('/').count()
}

/// `path` and each folder above it, the top one first: none for `""`.
pub fn and_above(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/')
        .map(|(i, _)| &path[..i])
        .chain((!path.is_empty()).then_some(path))
}

/// The SQL condition that the path `path` (a column or a parameter) is the folder `folder` or
/// one of its subfolders.
///
/// A folder `G`'s subfolders are the paths between `G/` and `G0` in byte order (`0` follows `/`),
/// which an index on the paths reads as a range.
pub(crate) fn at_or_under(path: &str, folder: &str) -> String {
    format!("({path} = {folder} OR ({path} > {folder} || '/' AND {path} < {folder} || '0'))")
}

/// The SQL condition that target `t` is in a folder, or under one, that has one of the roles
/// `roles` (a statement that gives roles) selects.
pub(crate) fn granted_sql(roles: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM target_group_members gm JOIN target_group_roles gr ON {} \
         WHERE gm.target = t.name AND gr.role IN ({roles}))",
        at_or_under("gm.path", "gr.path")
    )
}

/// Makes the folder `path` and each of its parents that isn't there yet.
pub(crate) fn make(conn: &crate::db::Connection, path: &str, now: i64) -> Result<()> {
    let mut at = 0;
    loop {
        let end = path[at..].find('/').map_or(path.len(), |i| at + i);
        let folder = &path[..end];
        conn.execute(
            "INSERT OR IGNORE INTO target_groups (path, parent, created_at) VALUES (?1, ?2, ?3)",
            params![folder, parent(folder), now],
        )?;
        if end == path.len() {
            return Ok(());
        }
        at = end + 1;
    }
}

/// Puts `target` in the folder `group` (made if it isn't there), or in none.
pub(crate) fn set_member(
    conn: &crate::db::Connection,
    target: &str,
    group: Option<&str>,
    now: i64,
) -> Result<()> {
    conn.execute(
        "DELETE FROM target_group_members WHERE target = ?1",
        params![target],
    )?;
    if let Some(group) = group {
        make(conn, group, now)?;
        conn.execute(
            "INSERT INTO target_group_members (target, path) VALUES (?1, ?2)",
            params![target, group],
        )?;
    }
    Ok(())
}

/// A folder as the admin API shows it: its path, its roles (sorted), and how many targets and
/// folders it holds itself (not its subfolders').
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminGroup {
    pub path: String,
    pub roles: Vec<String>,
    pub targets: u64,
    pub groups: u64,
}

impl AdminGroup {
    /// Its last name.
    pub fn name(&self) -> &str {
        name(&self.path)
    }

    /// Its strong tag: `"` + the first 32 hex digits of SHA-256 over its
    /// path and roles' compact JSON + `"`. What it holds isn't in it: a target put in a folder
    /// doesn't make an edit of the folder's roles stale.
    pub fn etag(&self) -> String {
        let doc = json!({"path": self.path, "roles": self.roles});
        let digest = Sha256::digest(doc.to_string().as_bytes());
        format!("\"{}\"", &salsa_ipc::hex(&digest)[..32])
    }
}

/// Why a folder's write, move or removal was refused.
#[derive(Debug)]
pub enum GroupRefusal {
    /// `If-None-Match: *`, and the folder is there; or a move's destination is.
    Exists,
    /// No such folder.
    NotFound,
    /// `If-Match` with a tag that isn't the folder's.
    Stale,
    /// A move into the folder itself or one of its subfolders.
    IntoItself,
    /// A move that would make a subfolder deeper than [`MAX_DEPTH`]: how deep.
    TooDeep(usize),
    /// A removal of a folder that holds targets or folders (at any depth), not asked to remove
    /// them too.
    NotEmpty(Holds),
    Store(anyhow::Error),
}

/// What a folder holds, at any depth. Its words (`N targets and M folders`) are in the refusal of
/// a folder's removal, which the app reads to say them (web/app/src/folders.ts's `holdsOf`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Holds {
    pub targets: u64,
    pub groups: u64,
}

impl std::fmt::Display for Holds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let n = |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        write!(
            f,
            "{} and {}",
            n(self.targets, "target", "targets"),
            n(self.groups, "folder", "folders")
        )
    }
}

impl From<crate::db::Error> for GroupRefusal {
    fn from(e: crate::db::Error) -> Self {
        Self::Store(e.into())
    }
}

impl From<anyhow::Error> for GroupRefusal {
    fn from(e: anyhow::Error) -> Self {
        Self::Store(e)
    }
}

/// The columns of an [`AdminGroup`] of folder `g`.
const ADMIN_COLUMNS: &str = "g.path, \
    (SELECT json_group_array(role) FROM \
      (SELECT role FROM target_group_roles WHERE path = g.path ORDER BY role)), \
    (SELECT count(*) FROM target_group_members m WHERE m.path = g.path), \
    (SELECT count(*) FROM target_groups c WHERE c.parent = g.path)";

fn admin_group_of(row: &crate::db::Row<'_>) -> crate::db::Result<(String, String, i64, i64)> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
}

fn admin_groups(rows: Vec<(String, String, i64, i64)>) -> Result<Vec<AdminGroup>> {
    rows.into_iter()
        .map(|(path, roles, targets, groups)| {
            Ok(AdminGroup {
                path,
                roles: serde_json::from_str(&roles)?,
                targets: targets.max(0) as u64,
                groups: groups.max(0) as u64,
            })
        })
        .collect()
}

fn read_group(conn: &crate::db::Connection, path: &str) -> Result<Option<AdminGroup>> {
    let row = conn
        .prepare_cached(&format!(
            "SELECT {ADMIN_COLUMNS} FROM target_groups g WHERE g.path = ?1"
        ))?
        .query_row(params![path], admin_group_of)
        .optional()?;
    Ok(admin_groups(row.into_iter().collect())?.pop())
}

/// What the folder `path` holds at any depth: the targets in it and under it, and its subfolders.
fn holds(conn: &crate::db::Connection, path: &str) -> Result<Holds> {
    let count = |sql: &str| -> Result<u64> {
        let n: i64 = conn.query_row(sql, params![path], |r| r.get(0))?;
        Ok(n.max(0) as u64)
    };
    Ok(Holds {
        targets: count(&format!(
            "SELECT count(*) FROM target_group_members WHERE {}",
            at_or_under("path", "?1")
        ))?,
        groups: count(
            "SELECT count(*) FROM target_groups WHERE path > ?1 || '/' AND path < ?1 || '0'",
        )?,
    })
}

/// Checks `precondition` against the folder `path`: whether it exists.
fn admit(
    conn: &crate::db::Connection,
    path: &str,
    precondition: &Precondition,
) -> Result<Option<AdminGroup>, GroupRefusal> {
    let current = read_group(conn, path)?;
    match (precondition, &current) {
        (Precondition::Absent, Some(_)) => Err(GroupRefusal::Exists),
        (Precondition::Absent, None) => Ok(None),
        (_, None) => Err(GroupRefusal::NotFound),
        (Precondition::Exists, Some(_)) => Ok(current),
        (Precondition::Etag(tag), Some(group)) if group.etag() != *tag => Err(GroupRefusal::Stale),
        (Precondition::Etag(_), Some(_)) => Ok(current),
    }
}

impl Store {
    /// The folders whose parent is `parent` (`""` for the top ones), by path in byte order, after
    /// `after`, at most `limit`: the admin's list.
    pub fn admin_groups_page(
        &self,
        parent: &str,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<AdminGroup>> {
        let rows = self
            .conn
            .prepare_cached(&format!(
                "SELECT {ADMIN_COLUMNS} FROM target_groups g \
                 WHERE g.parent = ?1 AND (CAST(?2 AS TEXT) IS NULL OR g.path > ?2) \
                 ORDER BY g.path LIMIT ?3"
            ))?
            .query_map(
                params![parent, after, limit.min(i64::MAX as usize) as i64],
                admin_group_of,
            )?
            .collect::<crate::db::Result<Vec<_>>>()?;
        admin_groups(rows)
    }

    /// Every folder, by path, with the roles granted on it.
    pub fn group_roles(&self) -> Result<BTreeMap<String, BTreeSet<String>>> {
        let mut out = BTreeMap::new();
        let mut todo = vec![String::new()];
        while let Some(parent) = todo.pop() {
            for g in self.admin_groups_page(&parent, None, usize::MAX)? {
                todo.push(g.path.clone());
                out.insert(g.path, g.roles.into_iter().collect());
            }
        }
        Ok(out)
    }

    /// The folder `path`, if it is there.
    pub fn admin_group(&self, path: &str) -> Result<Option<AdminGroup>> {
        read_group(&self.conn, path)
    }

    /// Makes the folder `path` (and its parents) or sets its roles, if `precondition` holds:
    /// `If-None-Match: *` makes it, `If-Match` sets the roles of the one there. Audited as
    /// `actor` (`target_group.set`). Its sessions' openers who lose the roles lose its targets
    /// at the access sweep.
    pub fn put_group_if(
        &mut self,
        path: &str,
        roles: &[String],
        precondition: &Precondition,
        actor: &str,
        now: i64,
    ) -> Result<(Added, AdminGroup), GroupRefusal> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let existed = admit(&tx, path, precondition)?.is_some();
        make(&tx, path, now)?;
        tx.execute(
            "DELETE FROM target_group_roles WHERE path = ?1",
            params![path],
        )?;
        let mut roles = roles.to_vec();
        roles.sort();
        roles.dedup();
        for role in &roles {
            tx.execute(
                "INSERT INTO target_group_roles (path, role) VALUES (?1, ?2)",
                params![path, role],
            )?;
        }
        let event = crate::audit::Event::TargetGroupSet {
            replaced: existed,
            roles: roles.clone(),
        };
        crate::audit::append(&tx, actor, path, &event, now)?;
        let written = read_group(&tx, path)?
            .ok_or_else(|| anyhow::anyhow!("the folder {path} wasn't written"))?;
        tx.commit()?;
        let added = if existed {
            Added::Replaced
        } else {
            Added::Added
        };
        Ok((added, written))
    }

    /// Moves the folder `path` to `to` (a rename, or under another parent, which is made if it
    /// isn't there), with its subfolders, its targets and its grants. Audited as `actor`
    /// (`target_group.moved`).
    pub fn move_group(
        &mut self,
        path: &str,
        to: &str,
        actor: &str,
        now: i64,
    ) -> Result<AdminGroup, GroupRefusal> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        if read_group(&tx, path)?.is_none() {
            return Err(GroupRefusal::NotFound);
        }
        if to == path || to.starts_with(&format!("{path}/")) {
            return Err(GroupRefusal::IntoItself);
        }
        if read_group(&tx, to)?.is_some() {
            return Err(GroupRefusal::Exists);
        }
        let moved: Vec<String> = tx
            .prepare_cached(&format!(
                "SELECT path FROM target_groups WHERE {} ORDER BY path",
                at_or_under("path", "?1")
            ))?
            .query_map(params![path], |r| r.get(0))?
            .collect::<crate::db::Result<_>>()?;
        let deepest = moved.iter().map(|p| depth(p)).max().unwrap_or(1);
        let new_depth = deepest - depth(path) + depth(to);
        if new_depth > MAX_DEPTH {
            return Err(GroupRefusal::TooDeep(new_depth));
        }
        if !parent(to).is_empty() {
            make(&tx, parent(to), now)?;
        }
        for old in &moved {
            let new = format!("{to}{}", &old[path.len()..]);
            // Members and grants follow by their keys' ON UPDATE CASCADE.
            tx.execute(
                "UPDATE target_groups SET path = ?2, parent = ?3 WHERE path = ?1",
                params![old, new, parent(&new)],
            )?;
        }
        let event = crate::audit::Event::TargetGroupMoved { to: to.to_owned() };
        crate::audit::append(&tx, actor, path, &event, now)?;
        let written =
            read_group(&tx, to)?.ok_or_else(|| anyhow::anyhow!("the folder {to} wasn't moved"))?;
        tx.commit()?;
        Ok(written)
    }

    /// Removes the folder `path` if `precondition` holds. One that holds targets or folders is
    /// refused with what it holds ([`GroupRefusal::NotEmpty`]) unless `contents`: then its
    /// subfolders go too, and the targets in it or in them are put in its parent (in none, for a
    /// top folder). What it held, audited as `actor` (`target_group.removed`).
    pub fn delete_group_if(
        &mut self,
        path: &str,
        precondition: &Precondition,
        contents: bool,
        actor: &str,
        now: i64,
    ) -> Result<Holds, GroupRefusal> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        admit(&tx, path, precondition)?;
        let held = holds(&tx, path)?;
        if held != Holds::default() && !contents {
            return Err(GroupRefusal::NotEmpty(held));
        }
        let under = at_or_under("path", "?1");
        let up = parent(path);
        if up.is_empty() {
            tx.execute(
                &format!("DELETE FROM target_group_members WHERE {under}"),
                params![path],
            )?;
        } else {
            tx.execute(
                &format!("UPDATE target_group_members SET path = ?2 WHERE {under}"),
                params![path, up],
            )?;
        }
        tx.execute(
            &format!("DELETE FROM target_groups WHERE {under}"),
            params![path],
        )?;
        let event = crate::audit::Event::TargetGroupRemoved {
            targets: held.targets,
            groups: held.groups,
        };
        crate::audit::append(&tx, actor, path, &event, now)?;
        tx.commit()?;
        Ok(held)
    }

    /// The folders whose parent is `parent` (`""` for the top ones) that hold a target
    /// `principal` may use, in them or under them, by path in byte order, after `after`, at most
    /// `limit`: what a person browses.
    pub fn usable_groups_page(
        &self,
        principal: &Principal,
        parent: &str,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<String>> {
        let (condition, mut args) = crate::inventory::usable_condition(principal);
        let mut arg = |v: Value| {
            args.push(v);
            args.len()
        };
        let parent_arg = arg(parent.into());
        let after_arg = arg(after.map_or(Value::Null, Value::from));
        let limit_arg = arg(Value::Integer(limit.min(i64::MAX as usize) as i64));
        let sql = format!(
            "SELECT g.path FROM target_groups g \
             WHERE g.parent = ?{parent_arg} \
               AND (CAST(?{after_arg} AS TEXT) IS NULL OR g.path > ?{after_arg}) \
               AND EXISTS (SELECT 1 FROM target_group_members u JOIN targets t ON t.name = u.target \
                 WHERE {} AND {condition}) \
             ORDER BY g.path LIMIT ?{limit_arg}",
            at_or_under("u.path", "g.path")
        );
        Ok(self
            .conn
            .prepare_cached(&sql)?
            .query_map(crate::db::params_from_iter(args), |r| r.get(0))?
            .collect::<crate::db::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests;
