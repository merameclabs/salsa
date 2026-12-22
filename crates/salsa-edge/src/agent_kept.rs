//! Edge-restart survival for an agent's ssh session (`docs/design/reliability-and-scale.md` §1):
//! its handle, its adapter and the jobs it streams outlive the edge that runs it, as a person's
//! terminal does (`hub::kept`).
//!
//! - **Kept:** once its adapter has opened, the task of an agent's ssh session on a target of the
//!   inventory asks the supervisor to keep it ([`Task::keep`]): its adapter's ends, and a
//!   [`Record`] of what the registry needs to run it again: its handle, the principal that opened
//!   it and its run, its `open_key` and idle TTL, its tty jobs, its adapter's running and queued
//!   counts, and the epoch of the IPC ids its edge gives out. It asks again whenever that
//!   changes, and after a resume, for the new adapter. A suspended session has no adapter, so
//!   nothing of it is kept: it ends with its edge. A desktop, and a session on an agent's sandbox
//!   target (those targets go with their edge), aren't kept either.
//! - **Adopted:** an edge started in a dead one's place takes it on ([`Agents::adopt`]) before it
//!   serves: the same handle in the registry, bound to the same principal and run, on the same
//!   adapter (its SSH connection, its jobs' streams and screens, its recording), with its target
//!   read again, which its principal must still be able to use. Its place in the store is
//!   written once the node has started ([`Agents::place_adopted`]). Its next call answers as on
//!   the edge before; its jobs never stopped. A request the dead edge sent is answered to no one:
//!   the new edge's IPC ids are of the next epoch ([`first_id`]), so no answer to the old edge is
//!   taken for one to the new.
//! - **Its lease** is kept with it ([`crate::lease::Kept`]), and taken on as it was: a person's
//!   take-over goes on, and the agent is refused until they hand it back. A change of it is kept
//!   before it is answered or its watchers hear of it ([`super::Agent::kept`]: the record, then
//!   the supervisor's `Synced`), so what a person was told is what the next edge takes on. Their page resumes their
//!   slot of the job's watch session (kept as a person's terminal is, `hub::kept`); one that
//!   doesn't within `--session-linger` releases it, as a holder whose tab closed does. The
//!   alternative, the lease the agent's again at the restart, was passed over: the agent would
//!   type into a terminal a person was in the middle of, and read what the take-over withheld.
//! - **What isn't kept:** MCP's steps and execute-once memory (a call retried after the restart
//!   is a new call).

use std::collections::VecDeque;
use std::time::Duration;

use salsa_control::Principal;
use salsa_ipc::keys::CertKind;
use serde::{Deserialize, Serialize};

use super::{Agents, Begun, Task, TtyJob};
use crate::certs::CertPlan;
use crate::session::Session;
use crate::supervisor::Adoption;

/// The version of [`Record`] this edge writes and reads.
pub(crate) const RECORD_VERSION: u32 = 1;
/// What a [`Record`]'s `kind` says: an agent's session, not a person's terminal.
const KIND: &str = "agent";
/// The bits of an IPC id under its epoch: an edge gives out 2⁴⁰ ids before it reaches the next
/// epoch's.
const EPOCH_SHIFT: u32 = 40;

/// The first IPC id of an edge that is the `epoch`th to run a session's adapter: past every id
/// the edges before it gave out.
pub(crate) fn first_id(epoch: u64) -> u64 {
    epoch << EPOCH_SHIFT
}

/// What the supervisor keeps of an agent's ssh session for the next edge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Record {
    pub(crate) version: u32,
    /// `agent` ([`is_agent`]).
    pub(crate) kind: String,
    pub(crate) handle: String,
    /// The principal that opened it: its owner, whose rights are checked again.
    pub(crate) opener: Principal,
    pub(crate) run: String,
    /// Its target's name.
    pub(crate) target: String,
    pub(crate) open_key: Option<String>,
    pub(crate) idle_ttl_ms: u64,
    /// When it opened, in seconds since the epoch.
    pub(crate) created: i64,
    /// Its tty jobs, oldest first.
    pub(crate) tty_jobs: Vec<TtyJob>,
    /// Its adapter's running and queued jobs, as it last said.
    pub(crate) running: u32,
    pub(crate) queued: u32,
    /// How many edges ran its adapter before the one that kept it ([`first_id`]).
    pub(crate) epoch: u64,
    /// Its lease, as the adopting edge takes it on ([`crate::lease::Lease::restore`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) lease: Option<crate::lease::Kept>,
}

impl Record {
    pub(crate) fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a record encodes")
    }

    /// The record `bytes` hold, if it is an agent session's of this version.
    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, String> {
        let record: Self =
            serde_json::from_slice(bytes).map_err(|e| format!("an unreadable record: {e}"))?;
        if record.version != RECORD_VERSION || record.kind != KIND {
            return Err(format!(
                "a record of version {} and kind {:?}",
                record.version, record.kind
            ));
        }
        Ok(record)
    }
}

/// Whether a kept record is an agent session's, rather than a person's terminal's.
pub(crate) fn is_agent(bytes: &[u8]) -> bool {
    #[derive(Deserialize)]
    struct Kind {
        kind: Option<String>,
    }
    serde_json::from_slice::<Kind>(bytes).is_ok_and(|k| k.kind.as_deref() == Some(KIND))
}

impl Task {
    /// The record of this session, if it is kept: an ssh session on a target of the inventory.
    fn record(&self) -> Option<Record> {
        if !self.target.owner().is_empty() {
            return None;
        }
        let agent = self.agent.upgrade()?;
        let tty_jobs = agent
            .tty_jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect();
        Some(Record {
            version: RECORD_VERSION,
            kind: KIND.to_owned(),
            handle: agent.handle.clone(),
            opener: self.opener.clone(),
            run: agent.run.clone(),
            target: self.target.name.clone(),
            open_key: agent.open_key.clone(),
            idle_ttl_ms: self.idle_ttl.as_millis() as u64,
            created: agent.created,
            tty_jobs,
            running: self.running.load(std::sync::atomic::Ordering::SeqCst),
            queued: self.queued,
            epoch: self.epoch,
            lease: Some(agent.lease.kept()),
        })
    }

    /// Asks the supervisor to keep this session for the next edge with its record as it is now,
    /// unless that is what it last kept.
    pub(super) fn keep(&mut self) {
        let Some(record) = self.record() else {
            return;
        };
        let bytes = record.encode();
        if self.kept.as_deref() == Some(&bytes[..]) {
            return;
        }
        if bytes.len() > salsa_ipc::control::MAX_KEPT_RECORD {
            tracing::warn!(
                bytes = bytes.len(),
                "the session's record is too large to keep"
            );
            return;
        }
        if self.session.keep(bytes.clone()) {
            self.life
                .keeps
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
        self.kept = Some(bytes);
    }
}

impl Agents {
    /// Runs an agent's ssh session a dead edge kept again (the module's "Adopted"): its handle
    /// in the registry, on its adapter. The session's id; the error says why it wasn't, and the
    /// caller ends it.
    pub(crate) async fn adopt(
        self: &std::sync::Arc<Self>,
        adoption: Adoption,
    ) -> Result<String, String> {
        let record = Record::decode(&adoption.record)?;
        let db = self.db.clone().ok_or("no store")?;
        let (who, name) = (record.opener.clone(), record.target.clone());
        let target = db
            .run(move |s| s.usable_target(&who, &name))
            .await
            .map_err(|e| format!("reading the inventory failed: {e:#}"))?
            .filter(|t| t.kind == crate::config::TargetKind::Ssh && t.owner().is_empty())
            .ok_or_else(|| {
                format!(
                    "its principal may no longer use ssh target {:?}",
                    record.target
                )
            })?;
        let plan = CertPlan {
            keys: self.keys.clone(),
            target: target.name.clone(),
            target_owner: String::new(),
            user: target.ssh.user.clone(),
            kind: CertKind::Agent,
            principal: record.opener.id().to_owned(),
            ttl_s: self.config.cert_ttl_s,
        };
        let index = self.recording_plan().index;
        let session = Session::adopt(&self.supervisor, adoption, plan, index)?;
        let id = session.id.clone();
        // Its end is audited here, as if it had opened here.
        self.audit.adopted(
            &id,
            record.opener.id(),
            "agent",
            &target.name,
            Some(&record.handle),
            None,
        );
        let lease = record.lease;
        let (agent, task) = self.begin(Begun {
            handle: record.handle,
            opener: record.opener,
            run: record.run,
            target,
            open_key: record.open_key,
            idle_ttl: Duration::from_millis(record.idle_ttl_ms),
            created: record.created,
            session,
            tty_jobs: VecDeque::from(record.tty_jobs),
            running: record.running,
            queued: record.queued,
            // Past every IPC id the edges before gave out.
            epoch: record.epoch + 1,
        });
        if let Some(lease) = lease {
            agent.lease.restore(lease, self.linger);
        }
        tracing::info!(
            handle = %agent.handle,
            target = %agent.target,
            session = %id,
            principal = %agent.principal,
            run = %agent.run,
            "agent session adopted"
        );
        self.run_task(&agent, task);
        Ok(id)
    }

    /// Places every session in the store: at a start that adopted sessions, once the node has
    /// started, which forgot every place it held before.
    pub(crate) async fn place_adopted(&self) {
        for agent in self.all() {
            self.place(&agent).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A record round-trips; one of another version or kind, or that isn't one, is refused; and
    /// only an agent's is taken for one.
    #[test]
    fn agent_records_round_trip_and_a_terminal_s_is_told_apart() {
        let record = Record {
            version: RECORD_VERSION,
            kind: KIND.to_owned(),
            handle: "sh-000000000000000000000001".into(),
            opener: Principal::User("u-1".into()),
            run: "ru".into(),
            target: "dev-ssh".into(),
            open_key: Some("k".into()),
            idle_ttl_ms: 600_000,
            created: 7,
            tty_jobs: vec![TtyJob {
                job: "j-1".into(),
                command: "top".into(),
                cols: 80,
                rows: 24,
                created: 8,
                ended: false,
            }],
            running: 2,
            queued: 1,
            epoch: 3,
            lease: None,
        };
        let bytes = record.encode();
        assert_eq!(Record::decode(&bytes).unwrap(), record);
        assert!(is_agent(&bytes));
        let other = Record {
            version: RECORD_VERSION + 1,
            ..record.clone()
        };
        assert!(Record::decode(&other.encode()).is_err());
        let terminal = crate::hub::kept::Record {
            version: crate::hub::kept::RECORD_VERSION,
            owner: "u-1".into(),
            embed_user: None,
            target: "dev-ssh".into(),
            ssh_user: "dev".into(),
            started: 7,
            slots: Vec::new(),
            next_number: 1,
            modes: salsa_ipc::Modes::default(),
            // A watch session's, which names an agent session's handle, is no agent's either.
            watch: Some(crate::hub::kept::KeptWatch {
                handle: "sh-1".into(),
                job: "j-1".into(),
                controller: "v-0".into(),
            }),
            desktop: None,
        }
        .encode();
        assert!(!is_agent(&terminal));
        assert!(Record::decode(&terminal).is_err());
        assert!(!is_agent(b"{"));
    }
}
