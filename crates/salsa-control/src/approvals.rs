//! Held confirmations (approvals), a row each in `approvals`: what
//! any node of a cluster reads and decides, whichever node the held call is parked on.
//!
//! - **A row** holds what finds and orders an approval in the clear (its id, approver, binding,
//!   status, times and the node the call is parked on) and the rest sealed by the edge (`body`:
//!   the call, its agent's words, an act's screen and binding; `screen`: the screen's image,
//!   while the approval keeps it). The store never sees a held call's words in the clear.
//! - **Statuses** are the edge's (`pending`, `confirmed`, `declined`, `used`, `stale`,
//!   `expired`). A pending or confirmed row past its `expires_ms` is expired, whatever its
//!   `status` says: every read and move here takes the caller's clock (Unix milliseconds).
//! - **A move is a compare-and-set** ([`Store::approval_move`]): from one status to another, so
//!   of two nodes that decide one approval at once, one does, and the other reads what it is now.
//! - **The node** that wrote a row is the connection's ([`Store::on_node`]); its start forgets the
//!   approvals of the calls parked on it ([`Store::approvals_forget_node`]): they were in its memory.
//! - **Kept** until [`KEEP_MS`] past `expires_ms` ([`Store::approvals_tidy`]).
//! - **Who decides** (approver role): the `approver` column is the user the agent acts for, who
//!   decides it; or, for a call a policy holds for an approver (`@hold("approver")`),
//!   [`FOR_APPROVERS`] and that user, whom it waits on and who doesn't decide it: any approver but
//!   them does ([`for_approvers`]).

use anyhow::Result;

use crate::db::{
    Connection, OptionalExtension, Row, TransactionBehavior, params, params_from_iter,
};
use crate::store::Store;

/// How long a row is kept after its `expires_ms`: then forgotten.
pub const KEEP_MS: i64 = 600_000;

/// What starts the `approver` of a call held for an approver (approver role), before the user
/// the agent acts for.
pub const FOR_APPROVERS: &str = "approvers:";

/// The `approver` of a call that `user`'s agent makes, held for an approver who isn't `user`.
pub fn for_approvers(user: &str) -> String {
    format!("{FOR_APPROVERS}{user}")
}

/// One approval's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRow {
    /// Its place in the order approvals were made (the store's).
    pub seq: i64,
    /// `ap-` + 24 lowercase hex.
    pub id: String,
    /// Who confirms it: a user's `u-…` id, or `dev`; or [`for_approvers`] that user's, for an
    /// approver who isn't them.
    pub approver: String,
    /// Its binding: the agent's principal id, the call's run, its handle (`""` for
    /// `session_open`), its tool and its arguments' hash.
    pub principal: String,
    pub run: String,
    pub handle: String,
    pub tool: String,
    pub args: String,
    /// The node the call is parked on: the connection's that wrote it.
    pub node: String,
    /// As written; [`ApprovalRow::status_at`] is what it is.
    pub status: String,
    pub created_ms: i64,
    pub expires_ms: i64,
    pub decided_ms: Option<i64>,
    /// The rest, sealed by the edge.
    pub body: Vec<u8>,
    /// The screen's image, sealed, while it is kept.
    pub screen: Option<Vec<u8>>,
}

impl ApprovalRow {
    /// Its status at `now`: a pending or confirmed one past its `expires_ms` is `expired`.
    pub fn status_at(&self, now: i64) -> &str {
        match self.status.as_str() {
            "pending" | "confirmed" if now >= self.expires_ms => "expired",
            other => other,
        }
    }
}

const COLUMNS: &str = "seq, id, approver, principal, run, handle, tool, args, node, status, \
                       created_ms, expires_ms, decided_ms, body, screen";

fn row_of(r: &Row<'_>) -> crate::db::Result<ApprovalRow> {
    Ok(ApprovalRow {
        seq: r.get(0)?,
        id: r.get(1)?,
        approver: r.get(2)?,
        principal: r.get(3)?,
        run: r.get(4)?,
        handle: r.get(5)?,
        tool: r.get(6)?,
        args: r.get(7)?,
        node: r.get(8)?,
        status: r.get(9)?,
        created_ms: r.get(10)?,
        expires_ms: r.get(11)?,
        decided_ms: r.get(12)?,
        body: r.get(13)?,
        screen: r.get(14)?,
    })
}

/// A move ([`Store::approval_move`]): from a status to another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Move<'a> {
    pub from: &'a str,
    pub to: &'a str,
    /// Only while the approval is live (before its `expires_ms`): every move but a used one's to
    /// `stale`.
    pub live: bool,
}

/// How many approvals `principal` has pending at `now`, on `conn` (a transaction's too).
fn pending_of(conn: &Connection, principal: &str, now: i64) -> Result<usize> {
    let n: i64 = conn.query_row(
        "SELECT count(*) FROM approvals WHERE principal = ?1 AND status = 'pending' \
         AND expires_ms > ?2",
        params![principal, now],
        |r| r.get(0),
    )?;
    Ok(usize::try_from(n).unwrap_or(usize::MAX))
}

impl Store {
    /// Writes `row` (its `seq` and `node` are the store's and the connection's), unless its agent
    /// already has `max_pending` pending at `now`: its `seq`, or `None` then.
    pub fn approval_insert(
        &mut self,
        row: &ApprovalRow,
        max_pending: usize,
        now: i64,
    ) -> Result<Option<i64>> {
        let node = self.node.clone().unwrap_or_default();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if pending_of(&tx, &row.principal, now)? >= max_pending {
            return Ok(None);
        }
        let seq: i64 = tx.query_row(
            "INSERT INTO approvals (id, approver, principal, run, handle, tool, args, node, status, \
               created_ms, expires_ms, decided_ms, body, screen) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14) RETURNING seq",
            params![
                row.id,
                row.approver,
                row.principal,
                row.run,
                row.handle,
                row.tool,
                row.args,
                node,
                row.status,
                row.created_ms,
                row.expires_ms,
                row.decided_ms,
                row.body,
                row.screen,
            ],
            |r| r.get(0),
        )?;
        tx.commit()?;
        Ok(Some(seq))
    }

    /// How many approvals `principal` has pending at `now`.
    pub fn approvals_pending_of(&self, principal: &str, now: i64) -> Result<usize> {
        pending_of(&self.conn, principal, now)
    }

    /// When the first of `principal`'s approvals pending at `now` expires (`expires_ms`): `None`
    /// with none pending.
    pub fn approvals_first_expiry_of(&self, principal: &str, now: i64) -> Result<Option<i64>> {
        Ok(self.conn.query_row(
            "SELECT min(expires_ms) FROM approvals WHERE principal = ?1 AND status = 'pending' \
             AND expires_ms > ?2",
            params![principal, now],
            |r| r.get(0),
        )?)
    }

    /// The approval `id`, whatever its status.
    pub fn approval(&self, id: &str) -> Result<Option<ApprovalRow>> {
        Ok(self
            .conn
            .prepare_cached(&format!("SELECT {COLUMNS} FROM approvals WHERE id = ?1"))?
            .query_row(params![id], row_of)
            .optional()?)
    }

    /// The live approval of the binding: pending, confirmed but unused, or declined, before its
    /// `expires_ms`; the newest, if more than one.
    pub fn approval_find(
        &self,
        principal: &str,
        run: &str,
        handle: &str,
        tool: &str,
        args: &str,
        now: i64,
    ) -> Result<Option<ApprovalRow>> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM approvals WHERE principal = ?1 AND run = ?2 AND handle = ?3 \
                 AND tool = ?4 AND args = ?5 AND status IN ('pending', 'confirmed', 'declined') \
                 AND expires_ms > ?6 ORDER BY seq DESC LIMIT 1"
            ))?
            .query_row(params![principal, run, handle, tool, args, now], row_of)
            .optional()?)
    }

    /// The handles of the agents' sessions with a call held for its confirmation at `now`
    /// (the live sessions that need a person), on any node: a `session_open`'s
    /// approval names no session, and isn't among them.
    pub fn approvals_pending_handles(&self, now: i64) -> Result<Vec<String>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT DISTINCT handle FROM approvals WHERE status = 'pending' \
                 AND expires_ms > ?1 AND handle <> '' ORDER BY handle",
            )?
            .query_map(params![now], |r| r.get(0))?
            .collect::<crate::db::Result<_>>()?)
    }

    /// The approvers with confirmations waiting at `now`, on any node (an admin's operations
    /// page): each one's id, how many, and when the oldest was made; by approver. Those held for
    /// an approver count as [`FOR_APPROVERS`]'s, whoever's agent made them.
    pub fn approvals_waiting(&self, now: i64) -> Result<Vec<(String, i64, i64)>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT who, COUNT(*), MIN(created_ms) FROM (\
                   SELECT CASE WHEN approver LIKE 'approvers:%' THEN 'approvers:' ELSE approver END \
                     AS who, created_ms FROM approvals \
                   WHERE status = 'pending' AND expires_ms > ?1) AS waiting \
                 GROUP BY who ORDER BY who",
            )?
            .query_map(params![now], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<crate::db::Result<_>>()?)
    }

    /// The pending approvals at `now` that wait on `person`, newest first: those they confirm,
    /// those of their agents held for an approver, and, when they `approve` (approver role), every
    /// one held for an approver.
    pub fn approvals_pending(
        &self,
        person: &str,
        approves: bool,
        now: i64,
    ) -> Result<Vec<ApprovalRow>> {
        let mut statement = self.conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM approvals WHERE (approver = ?1 OR approver = ?2 \
               OR (?3 = 1 AND approver LIKE 'approvers:%')) \
             AND status = 'pending' AND expires_ms > ?4 ORDER BY seq DESC"
        ))?;
        let rows = statement
            .query_map(
                params![person, for_approvers(person), i64::from(approves), now],
                row_of,
            )?
            .collect::<crate::db::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Moves the approval `id` from `m.from` to `m.to` at `now`, if it is at `m.from` (and live,
    /// when `m.live`): whether it was. A decision (to `confirmed` or `declined`) sets
    /// `decided_ms`; a move to a status that keeps no screen (any but `pending` and `confirmed`)
    /// drops its image.
    pub fn approval_move(&self, id: &str, m: Move<'_>, now: i64) -> Result<bool> {
        let decided = matches!(m.to, "confirmed" | "declined").then_some(now);
        let keeps = matches!(m.to, "pending" | "confirmed");
        let moved = self.conn.execute(
            "UPDATE approvals SET status = ?3, \
               decided_ms = CASE WHEN ?4 = 1 THEN ?5 ELSE decided_ms END, \
               screen = CASE WHEN ?6 = 1 THEN screen ELSE NULL END \
             WHERE id = ?1 AND status = ?2 AND (?7 = 0 OR expires_ms > ?5)",
            params![
                id,
                m.from,
                m.to,
                i64::from(decided.is_some()),
                now,
                i64::from(keeps),
                i64::from(m.live),
            ],
        )?;
        Ok(moved == 1)
    }

    /// Expires every live pending or confirmed approval of `principal` at `now` (an agent
    /// withdrawn): their ids.
    pub fn approvals_withdraw(&mut self, principal: &str, now: i64) -> Result<Vec<String>> {
        const LIVE: &str =
            "principal = ?1 AND status IN ('pending', 'confirmed') AND expires_ms > ?2";
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ids = tx
            .prepare(&format!("SELECT id FROM approvals WHERE {LIVE}"))?
            .query_map(params![principal, now], |r| r.get::<_, String>(0))?
            .collect::<crate::db::Result<Vec<_>>>()?;
        if !ids.is_empty() {
            tx.execute(
                &format!("UPDATE approvals SET status = 'expired', screen = NULL WHERE {LIVE}"),
                params![principal, now],
            )?;
        }
        tx.commit()?;
        Ok(ids)
    }

    /// Forgets every approval of this connection's node (its start: the calls were in its memory,
    /// and a restart forgets them): their ids.
    pub fn approvals_forget_node(&mut self) -> Result<Vec<String>> {
        let node = self.node.clone().unwrap_or_default();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ids = Self::approvals_forget_in(&tx, &node)?;
        tx.commit()?;
        Ok(ids)
    }

    /// Forgets every approval of the node `node`, which another node gave up,
    /// through `tx`, as its own start would: their ids.
    pub(crate) fn approvals_forget_in(
        tx: &crate::db::Connection,
        node: &str,
    ) -> Result<Vec<String>> {
        let ids = tx
            .prepare("SELECT id FROM approvals WHERE node = ?1")?
            .query_map(params![node], |r| r.get::<_, String>(0))?
            .collect::<crate::db::Result<Vec<_>>>()?;
        tx.execute("DELETE FROM approvals WHERE node = ?1", params![node])?;
        Ok(ids)
    }

    /// Of `ids`, those no longer pending at `now`: decided, used, expired or gone. What a node
    /// with calls parked on them looks for, to wake them.
    pub fn approvals_not_pending(&self, ids: &[String], now: i64) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for chunk in ids.chunks(500) {
            let marks = (2..chunk.len() + 2)
                .map(|i| format!("?{i}"))
                .collect::<Vec<_>>()
                .join(", ");
            let mut args: Vec<crate::db::Value> = vec![crate::db::Value::Integer(now)];
            args.extend(chunk.iter().map(|id| crate::db::Value::Text(id.clone())));
            let pending = self
                .conn
                .prepare(&format!(
                    "SELECT id FROM approvals WHERE id IN ({marks}) AND status = 'pending' \
                     AND expires_ms > ?1"
                ))?
                .query_map(params_from_iter(args), |r| r.get::<_, String>(0))?
                .collect::<crate::db::Result<Vec<_>>>()?;
            out.extend(chunk.iter().filter(|id| !pending.contains(id)).cloned());
        }
        Ok(out)
    }

    /// Forgets the approvals [`KEEP_MS`] past their `expires_ms` at `now`, and drops the image of
    /// each that keeps none any more.
    pub fn approvals_tidy(&self, now: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM approvals WHERE expires_ms <= ?1",
            params![now - KEEP_MS],
        )?;
        self.conn.execute(
            "UPDATE approvals SET screen = NULL WHERE screen IS NOT NULL \
             AND (status NOT IN ('pending', 'confirmed') OR expires_ms <= ?1)",
            params![now],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_793_880_000_000;

    fn row(id: &str, principal: &str, args: &str) -> ApprovalRow {
        ApprovalRow {
            seq: 0,
            id: id.into(),
            approver: "u-0123456789abcdef01234567".into(),
            principal: principal.into(),
            run: String::new(),
            handle: "sh-000000000000000000000000".into(),
            tool: "shell_run".into(),
            args: args.into(),
            node: String::new(),
            status: "pending".into(),
            created_ms: NOW,
            expires_ms: NOW + 300_000,
            decided_ms: None,
            body: b"sealed".to_vec(),
            screen: Some(b"png".to_vec()),
        }
    }

    const CT: &str = "ct-0123456789abcdef01234567/for:u-0123456789abcdef01234567";

    fn to(from: &'static str, to: &'static str) -> Move<'static> {
        Move {
            from,
            to,
            live: true,
        }
    }

    /// The approvers waited on: each one's pending count and oldest, whichever node made them;
    /// neither a decided nor an expired one counts.
    #[test]
    fn the_confirmations_waiting_are_counted_by_approver() {
        let dir = tempfile::tempdir().unwrap();
        let mut one = Store::open(dir.path()).unwrap().on_node("n1".into());
        let mut two = Store::open(dir.path()).unwrap().on_node("n2".into());
        let bob = "u-bbbbbbbbbbbbbbbbbbbbbbbb";
        let made = |id: &str, args: &str, approver: &str, created: i64| ApprovalRow {
            approver: approver.into(),
            created_ms: created,
            expires_ms: created + 300_000,
            ..row(id, CT, args)
        };
        one.approval_insert(&made("ap-a", "a", bob, NOW), 16, NOW)
            .unwrap();
        two.approval_insert(&made("ap-b", "b", bob, NOW - 1000), 16, NOW)
            .unwrap();
        let alice = "u-0123456789abcdef01234567";
        one.approval_insert(&made("ap-c", "c", alice, NOW), 16, NOW)
            .unwrap();
        one.approval_insert(&made("ap-d", "d", alice, NOW - 400_000), 16, NOW)
            .unwrap();
        one.approval_insert(&made("ap-e", "e", alice, NOW), 16, NOW)
            .unwrap();
        assert!(
            one.approval_move("ap-e", to("pending", "declined"), NOW)
                .unwrap()
        );
        assert_eq!(
            two.approvals_waiting(NOW).unwrap(),
            [(alice.into(), 1, NOW), (bob.into(), 2, NOW - 1000)],
            "ap-d has expired and ap-e is decided"
        );
        assert!(two.approvals_waiting(NOW + 300_000).unwrap().is_empty());
    }

    /// Approver role: a call held for an approver is listed for the user whose agent made it, and
    /// for every approver; not for anyone else, nor for an approver what another user confirms.
    /// The operations page counts them as the approvers'.
    #[test]
    fn a_call_held_for_an_approver_waits_on_its_user_and_every_approver() {
        let dir = tempfile::tempdir().unwrap();
        let mut one = Store::open(dir.path()).unwrap().on_node("n1".into());
        let two = Store::open(dir.path()).unwrap().on_node("n2".into());
        let (alice, bob, carol) = ("u-a", "u-b", "u-c");
        let made = |id: &str, approver: String| ApprovalRow {
            approver,
            ..row(id, &format!("ct-x/for:{alice}"), id)
        };
        one.approval_insert(&made("ap-own", alice.into()), 16, NOW)
            .unwrap();
        one.approval_insert(&made("ap-held", for_approvers(alice)), 16, NOW)
            .unwrap();
        one.approval_insert(&made("ap-bobs", for_approvers(bob)), 16, NOW)
            .unwrap();
        let listed = |person: &str, approves: bool| {
            two.approvals_pending(person, approves, NOW)
                .unwrap()
                .into_iter()
                .map(|r| r.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(listed(alice, false), ["ap-held", "ap-own"]);
        assert_eq!(listed(alice, true), ["ap-bobs", "ap-held", "ap-own"]);
        assert_eq!(listed(bob, false), ["ap-bobs"]);
        assert_eq!(listed(carol, true), ["ap-bobs", "ap-held"]);
        assert!(listed(carol, false).is_empty());
        assert_eq!(
            two.approvals_waiting(NOW).unwrap(),
            [(FOR_APPROVERS.into(), 2, NOW), (alice.into(), 1, NOW)]
        );
    }

    /// Two nodes on one store: what one writes, the other finds, decides and lists; of two
    /// decisions at once, one moves it; a node's start forgets only what is parked on it.
    #[test]
    fn approvals_are_shared_by_the_nodes_of_one_store() {
        let dir = tempfile::tempdir().unwrap();
        let mut one = Store::open(dir.path()).unwrap().on_node("n1".into());
        let mut two = Store::open(dir.path()).unwrap().on_node("n2".into());

        let a = one
            .approval_insert(&row("ap-a", CT, "a"), 16, NOW)
            .unwrap()
            .unwrap();
        let b = two
            .approval_insert(&row("ap-b", CT, "b"), 16, NOW)
            .unwrap()
            .unwrap();
        assert!(b > a, "made later, ordered later");
        let got = two.approval("ap-a").unwrap().unwrap();
        assert_eq!(
            (got.node.as_str(), got.seq, got.status_at(NOW)),
            ("n1", a, "pending")
        );
        assert_eq!(got.body, b"sealed");
        let found = two
            .approval_find(CT, "", "sh-000000000000000000000000", "shell_run", "a", NOW)
            .unwrap()
            .unwrap();
        assert_eq!(found.id, "ap-a");
        assert!(
            two.approval_find(CT, "", "sh-000000000000000000000000", "fs_write", "a", NOW)
                .unwrap()
                .is_none()
        );
        let listed: Vec<String> = one
            .approvals_pending("u-0123456789abcdef01234567", false, NOW)
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(listed, ["ap-b", "ap-a"], "newest first");

        // One decision of two: the second finds it decided.
        assert!(
            one.approval_move("ap-a", to("pending", "confirmed"), NOW + 5)
                .unwrap()
        );
        assert!(
            !two.approval_move("ap-a", to("pending", "declined"), NOW + 5)
                .unwrap()
        );
        let decided = two.approval("ap-a").unwrap().unwrap();
        assert_eq!(
            (decided.status.as_str(), decided.decided_ms),
            ("confirmed", Some(NOW + 5))
        );
        assert!(decided.screen.is_some(), "kept while confirmed");
        assert_eq!(
            one.approvals_not_pending(&["ap-a".into(), "ap-b".into(), "ap-gone".into()], NOW)
                .unwrap(),
            ["ap-a", "ap-gone"]
        );
        // Used once.
        assert!(
            two.approval_move("ap-a", to("confirmed", "used"), NOW + 6)
                .unwrap()
        );
        assert!(
            !one.approval_move("ap-a", to("confirmed", "used"), NOW + 6)
                .unwrap()
        );
        let used = one.approval("ap-a").unwrap().unwrap();
        assert_eq!((used.status.as_str(), used.screen), ("used", None));
        assert!(
            one.approval_move(
                "ap-a",
                Move {
                    from: "used",
                    to: "stale",
                    live: false
                },
                NOW + 600_000
            )
            .unwrap()
        );

        // Expired: no move but stale's, and found no more.
        assert_eq!(
            one.approval("ap-b")
                .unwrap()
                .unwrap()
                .status_at(NOW + 300_000),
            "expired"
        );
        assert!(
            !one.approval_move("ap-b", to("pending", "confirmed"), NOW + 300_000)
                .unwrap()
        );
        assert!(
            one.approval_find(
                CT,
                "",
                "sh-000000000000000000000000",
                "shell_run",
                "b",
                NOW + 300_000
            )
            .unwrap()
            .is_none()
        );

        // Withdrawn: every live one of the agent's, wherever it is parked.
        two.approval_insert(&row("ap-d", CT, "d"), 16, NOW)
            .unwrap()
            .unwrap();
        let mut withdrawn = one.approvals_withdraw(CT, NOW + 10).unwrap();
        withdrawn.sort();
        assert_eq!(withdrawn, ["ap-b", "ap-d"]);
        assert!(one.approval("ap-d").unwrap().unwrap().screen.is_none());

        // A start of node 1 forgets node 1's alone, whatever their status.
        one.approval_insert(&row("ap-c", CT, "c"), 16, NOW)
            .unwrap()
            .unwrap();
        let mut forgotten = one.approvals_forget_node().unwrap();
        forgotten.sort();
        assert_eq!(forgotten, ["ap-a", "ap-c"]);
        assert!(two.approval("ap-c").unwrap().is_none());
        assert_eq!(two.approval("ap-d").unwrap().unwrap().status, "expired");
        assert_eq!(two.approval("ap-b").unwrap().unwrap().node, "n2");
    }

    /// The cap counts the agent's pending ones, on every node; the tidy forgets what is past its
    /// keep and drops the images of what keeps none.
    #[test]
    fn the_cap_holds_across_nodes_and_the_tidy_forgets() {
        let dir = tempfile::tempdir().unwrap();
        let mut one = Store::open(dir.path()).unwrap().on_node("n1".into());
        let mut two = Store::open(dir.path()).unwrap().on_node("n2".into());
        for i in 0..3 {
            let store = if i % 2 == 0 { &mut one } else { &mut two };
            assert!(
                store
                    .approval_insert(&row(&format!("ap-{i}"), CT, &i.to_string()), 3, NOW)
                    .unwrap()
                    .is_some()
            );
        }
        assert_eq!(two.approvals_pending_of(CT, NOW).unwrap(), 3);
        assert_eq!(
            one.approval_insert(&row("ap-3", CT, "3"), 3, NOW).unwrap(),
            None
        );
        assert!(
            one.approval_insert(&row("ap-x", "dev", "3"), 3, NOW)
                .unwrap()
                .is_some()
        );
        one.approval_move("ap-0", to("pending", "declined"), NOW)
            .unwrap();
        assert!(
            one.approval_insert(&row("ap-3", CT, "3"), 3, NOW)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            one.approvals_pending_of(CT, NOW + 300_000).unwrap(),
            0,
            "expired"
        );

        one.approvals_tidy(NOW + 1).unwrap();
        assert!(
            one.approval("ap-0").unwrap().unwrap().screen.is_none(),
            "declined"
        );
        assert!(
            one.approval("ap-1").unwrap().unwrap().screen.is_some(),
            "pending"
        );
        one.approvals_tidy(NOW + 300_000).unwrap();
        assert!(
            one.approval("ap-1").unwrap().unwrap().screen.is_none(),
            "expired"
        );
        one.approvals_tidy(NOW + 300_000 + KEEP_MS - 1).unwrap();
        assert!(one.approval("ap-1").unwrap().is_some());
        one.approvals_tidy(NOW + 300_000 + KEEP_MS).unwrap();
        assert!(one.approval("ap-1").unwrap().is_none());
    }
}
