//! The participant list: who is attached to a session, sent to each of them
//! as `Watchers` whenever it changes, so that no one watches invisibly but an admin the server
//! allows to (invisible monitoring).
//!
//! - **Numbers:** a hub numbers its slots from 1 in the order it makes them; a slot keeps its
//!   number across resumes.
//! - **The list:** every slot with a connection, by number, with its role (as `Joined.role` and
//!   `Lease` give it) and the name of the principal that made it.
//! - **An unlisted watch** (invisible monitoring): an admin's join that the server allows
//!   (`[admin] unlisted_watch`) and the admin asked for is left out of the list everyone else
//!   gets, and out of Live sessions'; its own list is the others and itself.
//! - **When:** to every attached slot when the list changes, if it has two or more entries or had
//!   just before; and to a slot that attaches, right after its `Joined` or `Resumed` (and `Lease`),
//!   if the list then has two or more. A lone participant never gets one.

use salsa_proto::control::{MAX_WATCHERS_LISTED, Watchers};

use super::*;

/// The most characters of a participant's name.
pub(crate) const MAX_NAME_CHARS: usize = 64;

/// A name as the list shows it: control characters become spaces, and it is cut to
/// [`MAX_NAME_CHARS`]. An empty one (or one of spaces only) is `fallback`'s, cleaned the same way.
pub(crate) fn clean_name(name: &str, fallback: &str) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(MAX_NAME_CHARS)
            .collect()
    };
    let name = clean(name);
    if name.trim().is_empty() {
        let fallback = clean(fallback);
        if fallback.trim().is_empty() {
            return "?".into();
        }
        return fallback;
    }
    name
}

/// The name a principal is listed by: in login mode a user's `name`, else their `email`, else
/// their id (`user` is the store's row, if it has one); `dev` in `--dev`; any other principal's
/// id.
pub(crate) fn name_of(
    principal: &salsa_control::Principal,
    user: Option<salsa_control::users::User>,
) -> String {
    use salsa_control::Principal;
    let id = principal.id();
    let raw = match (principal, user) {
        (Principal::Dev, _) => "dev".to_owned(),
        (Principal::User(_), Some(u)) => u
            .name
            .filter(|n| !n.trim().is_empty())
            .or(u.email.filter(|e| !e.trim().is_empty()))
            .unwrap_or(u.id),
        _ => id.to_owned(),
    };
    clean_name(&raw, id)
}

/// What a live view is listed by: `NAME (live view)`, NAME its principal's
/// listed name cut so that the whole is at most [`MAX_NAME_CHARS`].
pub(crate) fn live_view_name(name: &str) -> String {
    const SUFFIX: &str = " (live view)";
    let keep = MAX_NAME_CHARS - SUFFIX.chars().count();
    let mut out: String = name.chars().take(keep).collect();
    out.push_str(SUFFIX);
    out
}

/// One participant: its number, role and name.
pub(super) type Listed = (u64, Role, String);

/// The `Watchers` for the participant numbered `you`: the whole list when it fits, else `you` and
/// the lowest other numbers, [`MAX_WATCHERS_LISTED`] in all; `count` is every participant.
pub(crate) fn watchers_for(list: &[Listed], you: u64) -> Watchers {
    let mut shown: Vec<&Listed> = list
        .iter()
        .filter(|(n, _, _)| *n != you)
        .take(MAX_WATCHERS_LISTED - 1)
        .collect();
    shown.extend(list.iter().filter(|(n, _, _)| *n == you));
    shown.sort_by_key(|(n, _, _)| *n);
    Watchers {
        count: list.len() as u64,
        numbers: shown.iter().map(|(n, _, _)| *n).collect(),
        names: shown.iter().map(|(_, _, name)| name.clone()).collect(),
        roles: shown.iter().map(|(_, role, _)| *role).collect(),
        you,
    }
}

impl HubTask {
    /// The role slot `id` has now: a watcher's follows the lease.
    fn listed_role(&self, id: &str, slot: &Slot) -> Role {
        match &self.watched {
            Some(w) => w.lease.role_of(id),
            None => slot.role,
        }
    }

    /// Sends the participant list where it is due: to every attached slot if it
    /// changed and has, or had, two or more entries; and to `attaching`, a slot that just
    /// attached, if it has two or more. A connection that has gone away is left to its own
    /// detach. An admin's unlisted watch (invisible monitoring) is in no one's list but its own:
    /// it sees the listed participants and itself.
    pub(super) fn announce_watchers(&mut self, attaching: Option<&str>) {
        let mut attached: Vec<(u64, &String, &Slot)> = self
            .slots
            .iter()
            .filter(|(_, s)| s.conn.is_some())
            .map(|(id, s)| (s.number, id, s))
            .collect();
        attached.sort_by_key(|(n, _, _)| *n);
        // The name each is listed by: its principal's, from its link.
        let entry = |n: u64, id: &str, s: &Slot| -> Option<Listed> {
            let (_, link) = s.conn.as_ref()?;
            Some((n, self.listed_role(id, s), link.name.to_string()))
        };
        let list: Vec<Listed> = attached
            .iter()
            .filter(|(_, _, s)| !s.unlisted)
            .filter_map(|(n, id, s)| entry(*n, id, s))
            .collect();
        let before = self.listed.len();
        let changed = list != self.listed;
        let broadcast = changed && (list.len() >= 2 || before >= 2);
        for (number, id, slot) in &attached {
            let attaches = attaching == Some(id.as_str());
            let (seen, to_it) = if slot.unlisted {
                let mut seen = list.clone();
                seen.extend(entry(*number, id, slot));
                seen.sort_by_key(|(n, _, _)| *n);
                let to_it =
                    (changed && (seen.len() >= 2 || before >= 1)) || (attaches && seen.len() >= 2);
                (std::borrow::Cow::Owned(seen), to_it)
            } else {
                let to_it = broadcast || (attaches && list.len() >= 2);
                (std::borrow::Cow::Borrowed(&list), to_it)
            };
            if !to_it {
                continue;
            }
            if let Some((_, link)) = &slot.conn {
                let _ = link
                    .events
                    .send(ConnEvent::Watchers(Box::new(watchers_for(&seen, *number))));
            }
        }
        if changed {
            let shown = list.iter().map(|(_, r, n)| (*r, n.clone())).collect();
            self.hub.info.set_participants(shown);
        }
        self.listed = list;
        // The slots changed, or a session opened: what is kept for the next edge follows.
        self.keep();
    }
}
