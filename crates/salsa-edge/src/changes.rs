//! Who has something new to see: a person's `waiting_get` that waits is woken
//! by a change of theirs on this node, so that it reads their rows again then, and else at most
//! once a second (another node's changes reach it so).
//!
//! - **Whose:** a person's id, as the Inbox's caller has it (`u-…`, `sp-…` for an embedder, or
//!   `dev`): an approval's approver, a run's owner, and the user an agent acts for
//!   ([`person_of`]).
//! - **What:** an approval made or moved here, a run kept here, an agent session here that opened,
//!   changed (its lease, its request for a person, its tty jobs, its suspend) or ended. A change
//!   this node doesn't say (an approval that expires by time, another node's) is read at the
//!   next look.
//! - **The cost:** a change of someone no poll waits for costs a lookup; nothing scans.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::sync::watch;

/// The changes of the people whose polls wait here, and what those polls read.
#[derive(Debug, Default)]
pub(crate) struct Changes {
    /// Each waiting person's changes: a count that goes up at each.
    people: Mutex<HashMap<String, watch::Sender<u64>>>,
    /// How many times `waiting_get` read what waits, and the rows those reads gave: what a test
    /// counts.
    looks: AtomicU64,
    rows: AtomicU64,
}

impl Changes {
    /// Something of `person`'s changed here: their polls that wait read again.
    pub(crate) fn changed(&self, person: &str) {
        let mut people = self.people.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tx) = people.get(person) {
            if tx.receiver_count() == 0 {
                people.remove(person);
            } else {
                tx.send_modify(|n| *n = n.wrapping_add(1));
            }
        }
    }

    /// `person`'s changes from now on.
    pub(crate) fn follow(&self, person: &str) -> watch::Receiver<u64> {
        let mut people = self.people.lock().unwrap_or_else(|e| e.into_inner());
        people.retain(|_, tx| tx.receiver_count() > 0);
        people
            .entry(person.to_owned())
            .or_insert_with(|| watch::channel(0).0)
            .subscribe()
    }

    /// A look of `waiting_get`'s, which read `rows` rows.
    pub(crate) fn looked(&self, rows: usize) {
        self.looks.fetch_add(1, Ordering::Relaxed);
        self.rows.fetch_add(rows as u64, Ordering::Relaxed);
    }

    /// How many looks `waiting_get` made, and the rows they read, so far.
    #[cfg(test)]
    pub(crate) fn read(&self) -> (u64, u64) {
        (
            self.looks.load(Ordering::Relaxed),
            self.rows.load(Ordering::Relaxed),
        )
    }
}

/// The person an agent whose principal id is `agent` acts for, whose Inbox lists its sessions
/// (`agents_api::has_page`): `--dev`'s agent's is `dev`, and a hosted client's, a connector
/// token's or a run's the user (or embedder, or `dev`) after its `/for:`. A user or a service
/// principal acting for itself has none.
pub(crate) fn person_of(agent: &str) -> Option<&str> {
    if agent == "dev" {
        return Some("dev");
    }
    agent.split_once("/for:").map(|(_, person)| person)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_s_person_is_the_one_it_acts_for() {
        assert_eq!(person_of("dev"), Some("dev"));
        assert_eq!(person_of("ct-1/for:u-alice"), Some("u-alice"));
        assert_eq!(person_of("mc-1/for:u-alice"), Some("u-alice"));
        assert_eq!(person_of("ru-1/for:sp-x"), Some("sp-x"));
        assert_eq!(person_of("ru-1/for:dev"), Some("dev"));
        assert_eq!(person_of("u-alice"), None);
        assert_eq!(person_of("sp-x"), None);
    }

    #[tokio::test]
    async fn a_change_wakes_its_person_s_polls_alone() {
        let changes = Changes::default();
        let mut alice = changes.follow("u-alice");
        let bob = changes.follow("u-bob");
        changes.changed("u-alice");
        changes.changed("u-carol");
        assert!(alice.has_changed().unwrap());
        assert!(!bob.has_changed().unwrap());
        alice.borrow_and_update();
        drop(bob);
        // A person no poll follows any more is forgotten at their next change.
        changes.changed("u-bob");
        assert!(!changes.people.lock().unwrap().contains_key("u-bob"));
        assert!(!alice.has_changed().unwrap());
    }
}
