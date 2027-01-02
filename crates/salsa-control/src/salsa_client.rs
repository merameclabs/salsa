//! The Salsa client: a computer with no inbound port becomes a vnc target.
//!
//! - **A client target** is a vnc target with a row in `clients` ([`crate::inventory::Target`]'s
//!   `client`). It has no address: the program on the computer, `salsa-client`, dials out to the
//!   edge and keeps a link open, and the dialer asks the edge for each session's stream.
//! - **Enrolment:** an admin asks for a code ([`Store::client_code`]): first run's kind of code
//!   (100 bits), shown once, valid for [`CODE_TTL_S`]; the store keeps its SHA-256 alone. A new
//!   code replaces the last one. The client sends it once ([`Store::enrol_client`]) with the
//!   computer's host name, and gets the target's name and a token, which it keeps; the store
//!   keeps the token's SHA-256 alone. Enrolling again (a new code) replaces the token: the
//!   computer enrolled before is shut out.
//! - **The token** is the client's credential for its link and its streams
//!   ([`Store::client_by_token`]). It goes with the target: removing the target, or making it
//!   one with an address, deletes the row, and the edge then closes the client's link.
//! - **Its link** is held by one node, which `client_links` names
//!   ([`Store::client_linked`]): a session on any node asks that node for the client's streams.
//! - **The clients' events** (`client_events`), numbered, which every node reads in order about
//!   each second ([`Store::client_events_after`]), so that a link learns what ended it without
//!   asking the store itself: a link made on a node (`linked`, which ends an older link of the
//!   same target on any node), a target removed or no longer a client's (`removed`), and an
//!   enrolment (`enrolled`, which shuts out the computer that held the old token). Every writer
//!   writes its event in the transaction of its change: the edge, the CLIs, another node.

use crate::db::{Connection, OptionalExtension, params};
use anyhow::Result;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::audit::Event;
use crate::first_run::{Code, digest_of};
use crate::store::Store;

/// How long an enrolment code is valid, in seconds: an hour.
pub const CODE_TTL_S: i64 = 3600;
/// The prefix of a client's token.
pub const TOKEN_PREFIX: &str = "sct_";
/// The random bytes of a token.
const TOKEN_BYTES: usize = 32;
/// The longest host name a client may give, in bytes.
pub const HOSTNAME_MAX: usize = 253;

/// A code just made: shown once.
pub struct NewCode {
    pub code: Code,
    pub expires_at: i64,
}

/// What an enrolment gives the client: its target's name and its token, shown once.
pub struct Enrolled {
    pub target: String,
    pub token: Zeroizing<String>,
}

/// Where a client target's enrolment stands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClientState {
    /// The end of a code not yet used: `None` for none, or one that has ended.
    pub code_expires_at: Option<i64>,
    /// The computer that enrolled: its host name and when.
    pub enrolled: Option<(String, i64)>,
    /// The node that holds its client's link, when that node is up.
    pub linked: Option<String>,
    /// The enrolment key that enrolled it, if a key did.
    pub key: Option<String>,
    /// Whether it waits for an admin to admit it (a key's admission): nobody opens it until then.
    pub waiting: bool,
    /// Its client's version and build (its program's SHA-256), as its link last said them:
    /// none from a client whose link didn't say them, or one not linked since.
    pub build: Option<(String, String)>,
}

/// How long a client's event is kept, in seconds: every node reads them about each second.
pub const EVENTS_KEPT_S: i64 = 3600;

/// What a client's event says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientEventKind {
    /// A link made, on `node`: an older link of the target, on any node, ends.
    Linked,
    /// The target was removed, or is no longer a client's: its link and its streams end.
    Removed,
    /// The target was enrolled again: the computer that held its old token is shut out.
    Enrolled,
}

impl ClientEventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Linked => "linked",
            Self::Removed => "removed",
            Self::Enrolled => "enrolled",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "linked" => Self::Linked,
            "removed" => Self::Removed,
            "enrolled" => Self::Enrolled,
            _ => return None,
        })
    }
}

/// One of the clients' events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientEvent {
    pub seq: i64,
    pub target: String,
    pub kind: ClientEventKind,
    /// The node that wrote it (`""` for a CLI).
    pub node: String,
    /// A `linked` event's link.
    pub link: String,
}

/// Writes an event in `conn`'s transaction, and prunes those older than [`EVENTS_KEPT_S`] (never
/// the newest, so that SQLite never gives a number twice): its number.
pub(crate) fn client_event(
    conn: &Connection,
    target: &str,
    kind: ClientEventKind,
    node: &str,
    link: &str,
    now: i64,
) -> Result<i64> {
    let seq: i64 = conn.query_row(
        "INSERT INTO client_events (target, kind, node, link, at) VALUES (?1, ?2, ?3, ?4, ?5) \
         RETURNING seq",
        params![target, kind.as_str(), node, link, now],
        |r| r.get(0),
    )?;
    conn.execute(
        "DELETE FROM client_events WHERE at < ?1 AND seq < ?2",
        params![now - EVENTS_KEPT_S, seq],
    )?;
    Ok(seq)
}

/// Whether `target` is a client target.
fn is_client(conn: &Connection, target: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM clients WHERE target = ?1)",
        params![target],
        |r| r.get(0),
    )?)
}

/// The target `target`, a client's, is about to be removed or made one with an address, in
/// `conn`'s transaction: its `removed` event, which ends its link wherever it is. Nothing for a
/// target that isn't a client's.
pub(crate) fn client_removed(conn: &Connection, target: &str, node: &str, now: i64) -> Result<()> {
    if is_client(conn, target)? {
        client_event(conn, target, ClientEventKind::Removed, node, "", now)?;
    }
    Ok(())
}

/// The SHA-256 of a token as the client sends it.
pub fn token_digest(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

/// A host name as a client gives it, checked: 1 to [`HOSTNAME_MAX`] bytes of letters, digits, `.`,
/// `-` and `_`.
pub fn check_hostname(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > HOSTNAME_MAX {
        return Err(format!("a host name is 1 to {HOSTNAME_MAX} bytes"));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err("a host name is letters, digits, '.', '-' and '_'".into());
    }
    Ok(())
}

pub(crate) fn new_token() -> Zeroizing<String> {
    let mut bytes = Zeroizing::new([0u8; TOKEN_BYTES]);
    getrandom::fill(bytes.as_mut()).expect("the OS random number generator works");
    Zeroizing::new(format!(
        "{TOKEN_PREFIX}{}",
        URL_SAFE_NO_PAD.encode(bytes.as_ref())
    ))
}

impl Store {
    /// A new enrolment code for the client target `target`, replacing any code it had, audited as
    /// `actor` (`client.code`, with the code's end; never the code). `None`: no such client
    /// target.
    pub fn client_code(&mut self, target: &str, actor: &str, now: i64) -> Result<Option<NewCode>> {
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let code = Code::generate();
        let expires_at = now + CODE_TTL_S;
        let changed = tx.execute(
            "UPDATE clients SET code_sha256 = ?2, code_expires_at = ?3 WHERE target = ?1",
            params![target, code.digest().to_vec(), expires_at],
        )?;
        if changed == 0 {
            return Ok(None);
        }
        let event = Event::ClientCode { expires_at };
        crate::audit::append(&tx, actor, target, &event, now)?;
        tx.commit()?;
        Ok(Some(NewCode { code, expires_at }))
    }

    /// Enrols the computer `hostname` with the code `typed`: its target's name and a new token,
    /// which replaces any token the target had; the code is used up. Audited as the target
    /// (`client.enrolled`, with the host name). `None`: no live code is `typed`.
    pub fn enrol_client(
        &mut self,
        typed: &str,
        hostname: &str,
        now: i64,
    ) -> Result<Option<Enrolled>> {
        let Some(digest) = digest_of(typed) else {
            return Ok(None);
        };
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        let target: Option<String> = tx
            .query_row(
                "SELECT target FROM clients WHERE code_sha256 = ?1 AND code_expires_at > ?2",
                params![digest.to_vec(), now],
                |r| r.get(0),
            )
            .optional()?;
        let Some(target) = target else {
            return Ok(None);
        };
        let token = new_token();
        let node = self.node.clone().unwrap_or_default();
        client_event(&tx, &target, ClientEventKind::Enrolled, &node, "", now)?;
        tx.execute(
            "UPDATE clients SET code_sha256 = NULL, code_expires_at = 0, token_sha256 = ?2, \
               hostname = ?3, enrolled_at = ?4 WHERE target = ?1",
            params![target, token_digest(&token).to_vec(), hostname, now],
        )?;
        let event = Event::ClientEnrolled {
            hostname: hostname.to_owned(),
            by_key: None,
        };
        crate::audit::append(&tx, &format!("client:{target}"), &target, &event, now)?;
        tx.commit()?;
        Ok(Some(Enrolled { target, token }))
    }

    /// The client target whose client holds `token`, if any: its link and its streams' check.
    pub fn client_by_token(&self, token: &str) -> Result<Option<String>> {
        if !token.starts_with(TOKEN_PREFIX) {
            return Ok(None);
        }
        Ok(self
            .conn
            .prepare_cached("SELECT target FROM clients WHERE token_sha256 = ?1")?
            .query_row(params![token_digest(token).to_vec()], |r| r.get(0))
            .optional()?)
    }

    /// Where the client target `target`'s enrolment stands at `now`; `None`: not a client target.
    pub fn client_state(&self, target: &str, now: i64) -> Result<Option<ClientState>> {
        Ok(self
            .client_states_where("c.target = ?2", vec![target.into()], now)?
            .remove(target))
    }

    /// Where the client targets among `names` stand at `now`, by target (a page of the admin's
    /// list of targets): one read, of at most as many rows.
    pub fn client_states_of(
        &self,
        names: &[String],
        now: i64,
    ) -> Result<std::collections::HashMap<String, ClientState>> {
        if names.is_empty() {
            return Ok(Default::default());
        }
        let marks: Vec<String> = (2..names.len() + 2).map(|i| format!("?{i}")).collect();
        let condition = format!("c.target IN ({})", marks.join(", "));
        let args = names.iter().map(|n| n.as_str().into()).collect();
        self.client_states_where(&condition, args, now)
    }

    /// The client states of the clients `c` that `condition` holds for, which reads `args` from
    /// `?2` on.
    fn client_states_where(
        &self,
        condition: &str,
        args: Vec<crate::db::Value>,
        now: i64,
    ) -> Result<std::collections::HashMap<String, ClientState>> {
        let clock = self.store_clock_ms()?;
        let since = clock - crate::nodes::GONE_AFTER.as_millis() as i64;
        let mut statement = self.conn.prepare_cached(&format!(
            "SELECT c.target, c.code_expires_at, c.token_sha256 IS NOT NULL, c.hostname, \
               c.enrolled_at, n.name, e.key, COALESCE(e.waiting, 0), b.version, b.build \
             FROM clients c \
             LEFT JOIN client_links l ON l.target = c.target \
             LEFT JOIN client_builds b ON b.target = c.target \
             LEFT JOIN client_key_enrolments e ON e.target = c.target \
             LEFT JOIN nodes n ON n.name = l.node AND n.stopped_at = 0 AND n.seen_at >= ?1 \
             WHERE {condition}"
        ))?;
        let all = std::iter::once(crate::db::Value::Integer(since)).chain(args);
        let rows = statement.query_map(crate::db::params_from_iter(all), |r| {
            let (code_end, enrolled, hostname, at): (i64, bool, String, i64) =
                (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?);
            Ok((
                r.get::<_, String>(0)?,
                ClientState {
                    code_expires_at: (code_end > now).then_some(code_end),
                    enrolled: enrolled.then_some((hostname, at)),
                    linked: r.get(5)?,
                    key: r.get(6)?,
                    waiting: r.get::<_, i64>(7)? != 0,
                    build: match (r.get(8)?, r.get(9)?) {
                        (Some(version), Some(build)) => Some((version, build)),
                        _ => None,
                    },
                },
            ))
        })?;
        Ok(rows.collect::<crate::db::Result<_>>()?)
    }

    /// The link `link` of the client target `target` is made on this connection's node, at
    /// `now`: its row (in place of any other node's) and its `linked` event's number, which ends an
    /// older link wherever it is, with what its client `said` of its build, and of its `files`
    /// (`on`, `off`, or empty for an older client, which says nothing), in the same transaction.
    /// `None`: the target is no client's now.
    pub fn client_linked(
        &mut self,
        target: &str,
        link: &str,
        said: Option<&crate::client_updates::ClientSaid>,
        files: &str,
        now: i64,
    ) -> Result<Option<i64>> {
        let node = self.node.clone().unwrap_or_default();
        let tx = self
            .conn
            .transaction_with_behavior(crate::db::TransactionBehavior::Immediate)?;
        if !is_client(&tx, target)? {
            return Ok(None);
        }
        let seq = client_event(&tx, target, ClientEventKind::Linked, &node, link, now)?;
        tx.execute(
            "INSERT INTO client_links (target, node, link, seq, since) VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT (target) DO UPDATE SET node = excluded.node, link = excluded.link, \
               seq = excluded.seq, since = excluded.since",
            params![target, node, link, seq, now],
        )?;
        tx.execute(
            "INSERT INTO client_link_files (target, link, files) VALUES (?1, ?2, ?3) \
             ON CONFLICT (target) DO UPDATE SET link = excluded.link, files = excluded.files",
            params![target, link, files],
        )?;
        if let Some(said) = said {
            crate::client_updates::record(&tx, target, said, now)?;
        }
        tx.commit()?;
        Ok(Some(seq))
    }

    /// The link `link` of `target` ended: its row goes, if it is still that link's. Whether it
    /// went.
    pub fn client_unlinked(&mut self, target: &str, link: &str) -> Result<bool> {
        Ok(self.conn.execute(
            "DELETE FROM client_links WHERE target = ?1 AND link = ?2",
            params![target, link],
        )? > 0)
    }

    /// The node that holds `target`'s client's link, if any, and whether it is up.
    pub fn client_link_node(&self, target: &str) -> Result<Option<(String, bool)>> {
        let clock = self.store_clock_ms()?;
        let since = clock - crate::nodes::GONE_AFTER.as_millis() as i64;
        Ok(self
            .conn
            .prepare_cached(
                "SELECT l.node, n.name IS NOT NULL FROM client_links l \
                 LEFT JOIN nodes n ON n.name = l.node AND n.stopped_at = 0 AND n.seen_at >= ?2 \
                 WHERE l.target = ?1",
            )?
            .query_row(params![target, since], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?)
    }

    /// What `target`'s client said of its files as it linked ([`Store::client_linked`]), if a node
    /// that is up holds its link. Empty: nothing, as an older client, or one linked by a node too
    /// old to ask.
    pub fn client_files(&self, target: &str) -> Result<Option<String>> {
        let since = self.store_clock_ms()? - crate::nodes::GONE_AFTER.as_millis() as i64;
        Ok(self
            .conn
            .prepare_cached(
                "SELECT COALESCE(f.files, '') FROM client_links l \
                 LEFT JOIN client_link_files f ON f.target = l.target AND f.link = l.link \
                 JOIN nodes n ON n.name = l.node AND n.stopped_at = 0 AND n.seen_at >= ?2 \
                 WHERE l.target = ?1",
            )?
            .query_row(params![target, since], |r| r.get(0))
            .optional()?)
    }

    /// The clients' events after `seq`, oldest first: each node's read about each second.
    pub fn client_events_after(&self, seq: i64) -> Result<Vec<ClientEvent>> {
        let rows = self
            .conn
            .prepare_cached(
                "SELECT seq, target, kind, node, link FROM client_events WHERE seq > ?1 \
                 ORDER BY seq",
            )?
            .query_map(params![seq], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })?
            .collect::<crate::db::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(seq, target, kind, node, link)| {
                Some(ClientEvent {
                    seq,
                    target,
                    kind: ClientEventKind::parse(&kind)?,
                    node,
                    link,
                })
            })
            .collect())
    }

    /// The newest client event's number, 0 when there is none: where a node starts reading.
    pub fn client_events_last(&self) -> Result<i64> {
        Ok(self
            .conn
            .prepare_cached("SELECT coalesce(max(seq), 0) FROM client_events")?
            .query_row([], |r| r.get(0))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::{TargetInput, TargetKind};

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        (dir, store)
    }

    fn add(store: &mut Store, input: TargetInput) {
        let entry = input.check().unwrap();
        store.add_target(&entry, true, 1).unwrap();
    }

    #[test]
    fn a_client_target_has_no_address_and_is_vnc_alone() {
        let input = vnc_client("box");
        let entry = input.clone().check().unwrap();
        assert!(entry.target.client);
        assert_eq!(
            (entry.target.ssh.host.as_str(), entry.target.ssh.port),
            ("", 0)
        );
        // An address beside it is refused, and so is another kind.
        let mut with_host = input.clone();
        with_host.host = Some("10.0.0.1".into());
        assert!(with_host.check().unwrap_err().contains("has no address"));
        let mut ssh = input;
        ssh.kind = TargetKind::Ssh;
        assert_eq!(ssh.check().unwrap_err(), crate::inventory::CLIENT_VNC_ONLY);
    }

    fn vnc_client(name: &str) -> TargetInput {
        let mut input = TargetInput {
            client: true,
            client_of: None,
            ..crate::inventory::tests::input(name)
        };
        input.kind = TargetKind::Vnc;
        input.host = None;
        input.port = None;
        input.user = String::new();
        input.host_key_sha256 = None;
        input
    }

    /// An enrolment code is good once with several nodes too. Two computers type the same code
    /// at the same moment, each on a connection of its own as a node's is: one is enrolled, with
    /// the token that finds the target, and the other is told the code is no code. SQLite lets
    /// one writer in at a time; on Postgres the seam's writer lock does.
    #[test]
    fn a_code_typed_on_two_connections_at_once_enrols_one() {
        let (dir, mut store) = store();
        let state = dir.path();
        add(&mut store, vnc_client("box"));
        for round in 0..25 {
            let shown = store
                .client_code("box", "u-admin", 10)
                .unwrap()
                .unwrap()
                .code
                .display();
            let start = std::sync::Barrier::new(2);
            let outcomes: Vec<Option<Enrolled>> = std::thread::scope(|scope| {
                let typing: Vec<_> = ["pc-a", "pc-b"]
                    .into_iter()
                    .map(|hostname| {
                        let (start, shown) = (&start, shown.as_str());
                        scope.spawn(move || {
                            let mut store = Store::open(state).unwrap();
                            start.wait();
                            store.enrol_client(shown, hostname, 20).unwrap()
                        })
                    })
                    .collect();
                typing.into_iter().map(|t| t.join().unwrap()).collect()
            });
            let enrolled: Vec<&Enrolled> = outcomes.iter().flatten().collect();
            assert_eq!(enrolled.len(), 1, "round {round}");
            assert_eq!(
                store
                    .client_by_token(&enrolled[0].token)
                    .unwrap()
                    .as_deref(),
                Some("box"),
                "round {round}"
            );
            let entries = store.audit_entries(2).unwrap();
            assert_eq!(
                entries
                    .iter()
                    .map(|e| e.action.as_str())
                    .collect::<Vec<_>>(),
                ["client.code", "client.enrolled"],
                "round {round}: one enrolment"
            );
        }
        assert!(store.audit_verify().unwrap().is_ok());
    }

    #[test]
    fn a_code_enrols_once_and_its_token_finds_the_target() {
        let (_dir, mut store) = store();
        add(&mut store, vnc_client("box"));
        assert!(store.target("box").unwrap().unwrap().client);
        assert!(store.target_address("box").unwrap().unwrap().client);
        // No code for a target that isn't a client's.
        let mut plain = vnc_client("plain");
        plain.client = false;
        plain.host = Some("10.0.0.2".into());
        plain.port = Some(5900);
        add(&mut store, plain);
        assert!(store.client_code("plain", "u-admin", 10).unwrap().is_none());
        assert!(store.client_state("plain", 10).unwrap().is_none());

        let code = store.client_code("box", "u-admin", 10).unwrap().unwrap();
        assert_eq!(code.expires_at, 10 + CODE_TTL_S);
        let state = store.client_state("box", 11).unwrap().unwrap();
        assert_eq!(state.code_expires_at, Some(10 + CODE_TTL_S));
        assert_eq!(state.enrolled, None);
        // A wrong code, and the right one after its end, enrol nothing.
        assert!(
            store
                .enrol_client("AAAA-AAAA-AAAA-AAAA-AAAA", "pc", 12)
                .unwrap()
                .is_none()
        );
        let shown = code.code.display();
        assert!(
            store
                .enrol_client(&shown, "pc", 10 + CODE_TTL_S)
                .unwrap()
                .is_none()
        );
        let enrolled = store
            .enrol_client(&shown.to_lowercase(), "pc", 20)
            .unwrap()
            .unwrap();
        assert_eq!(enrolled.target, "box");
        assert!(enrolled.token.starts_with(TOKEN_PREFIX));
        // Used up.
        assert!(store.enrol_client(&shown, "pc", 21).unwrap().is_none());
        assert_eq!(
            store.client_by_token(&enrolled.token).unwrap().as_deref(),
            Some("box")
        );
        assert_eq!(store.client_by_token("sct_nothing").unwrap(), None);
        let state = store.client_state("box", 22).unwrap().unwrap();
        assert_eq!(
            state,
            ClientState {
                code_expires_at: None,
                enrolled: Some(("pc".into(), 20)),
                linked: None,
                key: None,
                waiting: false,
                build: None,
            }
        );
        // The list's read agrees, and names client targets alone.
        let all = store
            .client_states_of(&["box".into(), "plain".into(), "nothing".into()], 22)
            .unwrap();
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all.get("box"), Some(&state));

        // An edit keeps the enrolment; a new enrolment replaces the token.
        add(&mut store, vnc_client("box"));
        assert_eq!(
            store.client_by_token(&enrolled.token).unwrap().as_deref(),
            Some("box")
        );
        let again = store.client_code("box", "u-admin", 30).unwrap().unwrap();
        let second = store
            .enrol_client(&again.code.display(), "pc2", 31)
            .unwrap()
            .unwrap();
        assert_eq!(store.client_by_token(&enrolled.token).unwrap(), None);
        assert_eq!(
            store.client_by_token(&second.token).unwrap().as_deref(),
            Some("box")
        );

        // An address instead ends the client; so does removing the target.
        let mut addressed = vnc_client("box");
        addressed.client = false;
        addressed.host = Some("10.0.0.3".into());
        addressed.port = Some(5900);
        add(&mut store, addressed);
        assert_eq!(store.client_by_token(&second.token).unwrap(), None);
        assert!(!store.target("box").unwrap().unwrap().client);
        add(&mut store, vnc_client("box"));
        let third = store.client_code("box", "u-admin", 40).unwrap().unwrap();
        let third = store
            .enrol_client(&third.code.display(), "pc3", 41)
            .unwrap()
            .unwrap();
        assert!(store.remove_target("box").unwrap());
        assert_eq!(store.client_by_token(&third.token).unwrap(), None);

        // The audit log holds the code's end and the host name, never a code or a token.
        let log = store
            .conn
            .prepare("SELECT entry FROM audit ORDER BY seq")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<crate::db::Result<Vec<_>>>()
            .unwrap()
            .join("\n");
        assert!(log.contains("\"client.code\""), "{log}");
        assert!(log.contains("\"client.enrolled\""), "{log}");
        assert!(log.contains("\"pc3\""), "{log}");
        assert!(!log.contains(TOKEN_PREFIX), "{log}");
        assert!(!log.contains(shown.as_str()), "{log}");
    }

    /// A link's row says its node, a newer link (on any node) takes the row,
    /// and every change that ends a link is an event every node reads in order: a link made, an
    /// enrolment, an address given, a removal (by the CLI and the admin API alike).
    #[test]
    fn a_client_s_link_is_one_node_s_and_its_ends_are_events_in_order() {
        let (dir, store) = store();
        let mut n1 = store.on_node("n1".into());
        let mut n2 = Store::open(dir.path()).unwrap().on_node("n2".into());
        let mut cli = Store::open(dir.path()).unwrap();
        add(&mut n1, vnc_client("box"));
        let start = n1.client_events_last().unwrap();
        let kinds = |s: &Store, after: i64| -> Vec<(ClientEventKind, String, String)> {
            s.client_events_after(after)
                .unwrap()
                .into_iter()
                .map(|e| (e.kind, e.node, e.link))
                .collect()
        };

        // A link on n1, then one on n2 takes the row; n1's end then leaves n2's row.
        let first = n1
            .client_linked("box", "l-1", None, "", 100)
            .unwrap()
            .unwrap();
        assert!(first > start);
        assert_eq!(
            n2.client_link_node("box").unwrap().map(|(n, _)| n),
            Some("n1".into())
        );
        let second = n2
            .client_linked("box", "l-2", None, "on", 101)
            .unwrap()
            .unwrap();
        assert!(second > first);
        assert!(!n1.client_unlinked("box", "l-1").unwrap());
        assert_eq!(
            n1.client_link_node("box").unwrap().map(|(n, _)| n),
            Some("n2".into())
        );
        assert_eq!(
            kinds(&cli, start),
            [
                (ClientEventKind::Linked, "n1".into(), "l-1".into()),
                (ClientEventKind::Linked, "n2".into(), "l-2".into()),
            ]
        );
        // No node row: the link's node isn't up, so the target's state names none.
        assert_eq!(n1.client_state("box", 101).unwrap().unwrap().linked, None);
        // Nor says anything of its files, until that node is up.
        assert_eq!(n1.client_files("box").unwrap(), None);
        assert!(n2.client_unlinked("box", "l-2").unwrap());
        assert_eq!(n1.client_link_node("box").unwrap(), None);

        // A new code alone is no event and leaves the link: only an enrolment with it ends the
        // link (the operator's guide says so, and an operator may make one to shut a computer out).
        n1.client_linked("box", "l-c", None, "", 109)
            .unwrap()
            .unwrap();
        let before_code = cli.client_events_last().unwrap();
        let code = n1.client_code("box", "u-admin", 110).unwrap().unwrap();
        assert_eq!(cli.client_events_last().unwrap(), before_code);
        assert_eq!(
            cli.client_link_node("box").unwrap().map(|(n, _)| n),
            Some("n1".into())
        );
        assert!(n1.client_unlinked("box", "l-c").unwrap());
        // An enrolment through n2 is an event; so is an address given, and a removal by the CLI.
        n2.enrol_client(&code.code.display(), "pc", 111)
            .unwrap()
            .unwrap();
        let after = before_code;
        assert_eq!(
            kinds(&cli, after),
            [(ClientEventKind::Enrolled, "n2".into(), String::new())]
        );
        n1.client_linked("box", "l-3", None, "", 112)
            .unwrap()
            .unwrap();
        let mut addressed = vnc_client("box");
        addressed.client = false;
        addressed.host = Some("10.0.0.3".into());
        addressed.port = Some(5900);
        add(&mut cli, addressed);
        let events = cli.client_events_after(after).unwrap();
        assert_eq!(
            events.last().map(|e| (e.kind, e.target.as_str())),
            Some((ClientEventKind::Removed, "box"))
        );
        // Its row went with its enrolment, and a link to it now is refused.
        assert_eq!(n1.client_link_node("box").unwrap(), None);
        assert_eq!(n1.client_linked("box", "l-4", None, "", 113).unwrap(), None);
        // Editing a target that is no client's writes nothing.
        let last = cli.client_events_last().unwrap();
        add(&mut cli, {
            let mut plain = vnc_client("box");
            plain.client = false;
            plain.host = Some("10.0.0.4".into());
            plain.port = Some(5900);
            plain
        });
        assert_eq!(cli.client_events_last().unwrap(), last);
        add(&mut cli, vnc_client("box"));
        assert!(cli.remove_target("box").unwrap());
        assert_eq!(
            kinds(&cli, last),
            [(ClientEventKind::Removed, String::new(), String::new())]
        );

        // Old events are pruned as new ones are written, the newest always kept.
        add(&mut cli, vnc_client("old"));
        let newest = n1
            .client_linked(
                "old",
                "l-5",
                None,
                "",
                crate::store::now() + EVENTS_KEPT_S + 1,
            )
            .unwrap()
            .unwrap();
        let kept = cli.client_events_after(0).unwrap();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(kept[0].seq, newest);
        assert_eq!(cli.client_events_last().unwrap(), newest);
    }

    #[test]
    fn host_names_are_checked() {
        assert!(check_hostname("lab-box.example").is_ok());
        assert!(check_hostname("").is_err());
        assert!(check_hostname("a b").is_err());
        assert!(check_hostname(&"a".repeat(254)).is_err());
    }
}
