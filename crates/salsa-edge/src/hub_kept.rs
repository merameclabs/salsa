//! Edge-restart survival (`docs/design/reliability-and-scale.md` §1): a person's terminal
//! session outlives the edge that runs it, and so do a tty job's watch session and a person's
//! desktop.
//!
//! - **Kept:** once its adapter has opened the shell, the hub of a person's terminal session on a
//!   target of the inventory (not an agent's sandbox: those go with the edge) asks the
//!   supervisor to keep it ([`HubTask::keep`]): the edge's ends of its adapter, and a [`Record`]
//!   of what the hub would need to run it again: its owner, its target, its slots (each viewer's
//!   id, role, ticket key and number) and the newest `Modes`. It asks again whenever the record
//!   changes: a slot made or removed, the program's modes. The supervisor reads nothing of it.
//! - **A tty job's watch session** (a person's terminal session that
//!   follows the job's output) on such a target is kept the same way, its record also naming
//!   what it watches ([`KeptWatch`]): the agent session's handle and the job, and its adapter's
//!   controller, a viewer id no connection has.
//! - **Adopted:** when the edge dies, the supervisor starts another (`salsa edge --restarted`),
//!   and offers it every session kept before it is ready. It runs each again ([`adopt`]): a hub
//!   with every slot detached, lingering as after a dropped connection, so that each viewer's
//!   page resumes its slot (`Resume`, from the last diff it applied: the adapter keeps each
//!   viewer's diff sequence). A watch session is adopted after the agents' sessions: it is the
//!   watch slot of its job again, following the adopted session's lease, and its watchers
//!   resume it by the job's watch id (`HANDLE/JOB`) as they joined it. A record it can't read, of
//!   another version, on a sandbox target, or a watch session whose agent's session wasn't
//!   adopted or whose job has ended, is ended: the supervisor kills its adapter, and the start's
//!   audit closes it.
//! - **A person's desktop** on such a target is kept the same way once it opened, if it is `full`
//!   and its display may start again at an `Epoch` (its host makes one when asked): its adapter
//!   alone, and a record that also says what its hub decided and learnt of the host
//!   ([`KeptDesktop`]) and each viewer's egress. Its display processes go with the edge (the
//!   supervisor kills them), and the next edge starts its own as a display restart does, once the
//!   node's resyncs allow (`crate::resync`): each V viewer resumes from its rung's key frame, a rects
//!   viewer from its `Epoch`, and a passthrough primary, whose replay buffer went with the edge, on
//!   V until it may return at an `Epoch`.
//! - **What isn't kept:** a lean desktop, an agent's, and one whose host makes no `Epoch` end
//!   with their edge; their audit entries are closed at the next edge's start
//!   (`unclean_shutdown`). An agent's ssh session is kept by its own task (`agent::kept`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use salsa_ipc::{ClipboardPolicy, GfxProfile};
use tokio::time::Instant;

use salsa_ipc::Modes;
use salsa_proto::control::{Egress, Role};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tracing::Instrument;

use super::{Audited, HUB_QUEUE, Hub, HubTask, Info, Link, Registry, Slot};
use crate::clipboard::Gate;
use crate::epochs::RdpEpochs;
use crate::files::session::{Kind, Whose};
use crate::session::Session;
use crate::supervisor::{Adoption, Supervisor};

/// The version of [`Record`] this edge writes and reads.
pub(crate) const RECORD_VERSION: u32 = 1;

/// What the supervisor keeps of a person's terminal session for the next edge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Record {
    pub(crate) version: u32,
    /// The opener's principal id: the session's owner, and its certificates' principal.
    pub(crate) owner: String,
    /// An embed ticket's user.
    pub(crate) embed_user: Option<String>,
    /// The target's name, and its SSH user.
    pub(crate) target: String,
    pub(crate) ssh_user: String,
    /// When it opened, in seconds since the epoch.
    pub(crate) started: i64,
    pub(crate) slots: Vec<KeptSlot>,
    /// The number the next slot gets.
    pub(crate) next_number: u64,
    /// The newest `Modes` the adapter sent.
    pub(crate) modes: Modes,
    /// A tty job's watch session's: what it watches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) watch: Option<KeptWatch>,
    /// A person's desktop's: what its hub needs beyond a terminal's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) desktop: Option<KeptDesktop>,
}

/// A person's `full` desktop, as [`Record`] keeps it: what its hub decided as it opened, and
/// learnt of its host since. Its display processes aren't kept: the next edge starts its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct KeptDesktop {
    pub(crate) rdp: bool,
    /// Its clipboard gate's policy.
    pub(crate) clipboard: Option<ClipboardPolicy>,
    pub(crate) epochs: RdpEpochs,
    /// An rdp session's GFX profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) profile: Option<GfxProfile>,
    /// Its host draws without the graphics pipeline, or sent what only `salsa frame` draws.
    pub(crate) legacy: bool,
    pub(crate) framed_only: bool,
    /// The recording's audit track and display checkpoints.
    pub(crate) audit_track: bool,
    pub(crate) checkpoints: bool,
}

/// What a tty job's watch session watches, as [`Record`] keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct KeptWatch {
    /// The agent session's handle, and its tty job.
    pub(crate) handle: String,
    pub(crate) job: String,
    /// Its adapter's controller: a viewer id no connection has ([`super::open_watch`]).
    pub(crate) controller: String,
}

/// A viewer slot, as [`Record`] keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct KeptSlot {
    pub(crate) viewer_id: String,
    pub(crate) controller: bool,
    /// The thumbprint of the ticket key it is bound to (`jkt`).
    pub(crate) key: String,
    pub(crate) number: u64,
    /// An admin's unlisted watch (invisible monitoring): still left out of the participant list
    /// once its viewer resumes it on the next edge.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) unlisted: bool,
    /// A desktop viewer's egress, and the one its last `Open`, `Join` or `Resume` asked for
    /// ([`Egress::as_str`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) egress: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) asked: Option<String>,
}

impl Record {
    pub(crate) fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a record encodes")
    }

    /// The record `bytes` hold, if it is one of this version.
    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, String> {
        let record: Self =
            serde_json::from_slice(bytes).map_err(|e| format!("an unreadable record: {e}"))?;
        if record.version != RECORD_VERSION {
            return Err(format!("a record of version {}", record.version));
        }
        Ok(record)
    }
}

impl HubTask {
    /// The record of this hub's session, if it is kept for the next edge: a person's open
    /// terminal session on a target of the inventory, or a `full` desktop there whose display may
    /// start again at an `Epoch` (the next edge starts its own).
    fn record(&self) -> Option<Record> {
        if !self.keepable || !self.session.opened || (self.desktop && !self.restartable()) {
            return None;
        }
        let desktop = self.desktop;
        let mut slots: Vec<KeptSlot> = self
            .slots
            .iter()
            // A live view has no resume.
            .filter(|(_, s)| !s.live)
            .map(|(id, s)| KeptSlot {
                viewer_id: id.clone(),
                controller: s.role == Role::Controller,
                key: s.key.clone(),
                number: s.number,
                unlisted: s.unlisted,
                egress: desktop.then(|| s.egress.as_str().to_owned()),
                asked: desktop.then(|| s.asked.as_str().to_owned()),
            })
            .collect();
        slots.sort_by_key(|s| s.number);
        Some(Record {
            version: RECORD_VERSION,
            owner: self.hub.owner().to_owned(),
            embed_user: self.hub.embed_user().map(str::to_owned),
            target: self.audited.target.clone(),
            ssh_user: self.audited.ssh_user.clone(),
            started: self.hub.info.started,
            slots,
            next_number: self.next_number,
            modes: self.modes,
            watch: self.watch.clone(),
            desktop: desktop.then(|| KeptDesktop {
                rdp: self.hub.rdp,
                clipboard: self.clipboard.as_ref().map(Gate::policy),
                epochs: self.epochs_mode,
                profile: self.profile,
                legacy: self.legacy,
                framed_only: self.framed_only,
                audit_track: self.audit_track,
                checkpoints: self.checkpoints,
            }),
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
        self.session.keep(bytes.clone());
        self.kept = Some(bytes);
    }
}

/// What adopting a session takes from the edge.
pub(crate) struct Adopting {
    pub(crate) supervisor: Supervisor,
    pub(crate) keys: crate::keys::Keys,
    pub(crate) linger: Duration,
    pub(crate) registry: Registry,
    pub(crate) audit: Arc<crate::audit::Audit>,
    pub(crate) files: crate::files::session::Setup,
    /// `[ssh] cert_ttl_s`.
    pub(crate) cert_ttl_s: u32,
    /// The recordings' index, which an adopted session's recording's row is written to as it
    /// ends.
    pub(crate) index: Option<crate::recording::Index>,
    /// The agents' sessions, adopted first: a watch session's is found among them.
    pub(crate) agents: Arc<crate::agent::Agents>,
    /// The frame budget, where an adopted desktop takes its place again.
    pub(crate) budget: Arc<crate::budget::Ledger>,
}

/// Runs a session a dead edge kept again (the module's "Adopted"): its hub, in the registry, with
/// every slot detached and lingering. The error says why it wasn't, and the caller ends it.
pub(crate) async fn adopt(adopting: &Adopting, adoption: Adoption) -> Result<String, String> {
    let record = Record::decode(&adoption.record)?;
    // A watch session's agent session, adopted before it, whose job still runs.
    let agent = match &record.watch {
        Some(watch) => {
            let agent = adopting
                .agents
                .by_handle(&watch.handle)
                .ok_or("its agent's session wasn't adopted")?;
            if !agent
                .tty_jobs()
                .iter()
                .any(|j| j.job == watch.job && !j.ended)
            {
                return Err(format!("its tty job {} has ended", watch.job));
            }
            Some(agent)
        }
        None => None,
    };
    let plan = crate::certs::CertPlan {
        keys: adopting.keys.clone(),
        target: record.target.clone(),
        // Only a target of the inventory's is kept: a sandbox target's goes with its edge.
        target_owner: String::new(),
        user: record.ssh_user.clone(),
        kind: salsa_ipc::keys::CertKind::Terminal,
        principal: record.owner.clone(),
        ttl_s: adopting.cert_ttl_s,
    };
    let mut session = Session::adopt(&adopting.supervisor, adoption, plan, adopting.index.clone())?;
    let id = session.id.clone();
    let desktop = record.desktop.clone();
    // Its end is audited here, as if it had opened here.
    adopting.audit.adopted(
        &id,
        &record.owner,
        if desktop.is_some() {
            "desktop"
        } else {
            "terminal"
        },
        &record.target,
        None,
        record.embed_user.as_deref(),
    );
    let span = tracing::info_span!("hub", session = %id);
    let (tx, rx) = mpsc::channel(HUB_QUEUE);
    let audited = Audited {
        audit: adopting.audit.clone(),
        db: adopting.index.as_ref().map(|i| i.db.clone()),
        target: record.target.clone(),
        ssh_user: record.ssh_user.clone(),
    };
    let rdp = desktop.as_ref().is_some_and(|d| d.rdp);
    let mut handle = Hub::new(tx, record.owner.clone(), rdp, false);
    let mut files = None;
    if record.watch.is_some() {
        // Joined by its job's watch id, and in no registry by its own ([`super::open_watch`]).
        handle.recording = Some(Arc::from(id.as_str()));
    } else {
        handle.opener =
            crate::access::opener_of(&record.owner, record.embed_user.is_some()).map(Arc::new);
        let whose = Whose {
            actor: record.owner.clone(),
            session: id.clone(),
            user: record.embed_user.clone(),
            target: record.target.clone(),
            kind: Kind::of(desktop.is_some(), rdp),
        };
        files = handle.start_files(&mut session, adopting.files.clone(), whose, true);
        handle.embed_user = record.embed_user.clone().map(Arc::from);
        handle.info = Arc::new(Info {
            target: record.target.clone(),
            desktop: desktop.is_some(),
            started: record.started,
            participants: Mutex::default(),
        });
    }
    let gate = desktop
        .as_ref()
        .and_then(|d| d.clipboard)
        .map(crate::clipboard::Gate::new);
    let mut hub = HubTask::new(
        session,
        handle.clone(),
        rx,
        audited,
        desktop.is_some(),
        gate,
    );
    hub.keepable = true;
    hub.file_messages = files;
    if let Some(d) = &desktop {
        hub.epochs_mode = d.epochs;
        hub.epochs = crate::epochs::Epochs::new(Instant::now(), d.epochs);
        hub.profile = d.profile;
        hub.legacy = d.legacy;
        hub.framed_only = d.framed_only;
        hub.audit_track = d.audit_track;
        hub.checkpoints = d.checkpoints;
        match adopting.budget.admit(&record.owner) {
            Ok(place) => hub.set_budget(Some(place)),
            Err(_) => {
                tracing::warn!(session = %id, "an adopted desktop has no place in the frame budget")
            }
        }
    }
    hub.modes = record.modes;
    hub.next_number = record.next_number;
    hub.linger = adopting.linger;
    hub.slots = record
        .slots
        .iter()
        .map(|s| {
            let role = if s.controller {
                Role::Controller
            } else {
                Role::Viewer
            };
            let mut slot = Slot::detached(role, s.key.clone(), s.number, s.unlisted, egress_of(s));
            slot.asked = s
                .asked
                .as_deref()
                .and_then(Egress::parse)
                .unwrap_or(slot.egress);
            (s.viewer_id.clone(), slot)
        })
        .collect::<HashMap<_, _>>();
    // What it keeps is the record it was given, until that changes.
    hub.kept = Some(record.encode());
    let controller = match (&record.watch, &agent) {
        // Its watchers' slots follow the adopted session's lease, as they did.
        (Some(watch), Some(agent)) => {
            hub.watched = Some(super::Watched::new(
                agent.lease.clone(),
                Some(watch.job.clone()),
                adopting.linger,
            ));
            *agent.watch_slot(&watch.job).lock().await = Some(handle.clone());
            agent.lease.add_hub(handle.clone());
            watch.controller.clone()
        }
        _ => {
            hub.registry = adopting.registry.clone();
            adopting
                .registry
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id.clone(), handle);
            record
                .slots
                .iter()
                .find(|s| s.controller)
                .map_or_else(String::new, |s| s.viewer_id.clone())
        }
    };
    hub.watch = record.watch;
    tokio::spawn(
        async move {
            // Each viewer's diffs stop until it resumes; and no one is attached: it lingers.
            for viewer_id in hub.slots.keys().cloned().collect::<Vec<_>>() {
                hub.session
                    .send(salsa_ipc::ToAdapter::Detach { viewer_id })
                    .await;
            }
            hub.update_linger();
            if hub.desktop {
                hub.display_adopted().await;
            }
            hub.run(controller).await;
        }
        .instrument(span),
    );
    Ok(id)
}

/// A kept slot's egress: a desktop viewer's as it was, but a passthrough primary's, whose stream
/// went with the edge, is V until it returns at an `Epoch`; a terminal's, rects (none).
fn egress_of(slot: &KeptSlot) -> Option<Egress> {
    let egress = Egress::parse(slot.egress.as_deref()?)?;
    Some(match egress {
        Egress::Passthrough => Egress::V,
        other => other,
    })
}

impl Slot {
    /// A slot with no connection, as a dropped one leaves it: an adopted session's, until its
    /// viewer resumes it. A desktop's (`egress`) waits for its stream's start, as a resumed one
    /// would.
    pub(super) fn detached(
        role: Role,
        key: String,
        number: u64,
        unlisted: bool,
        egress: Option<Egress>,
    ) -> Self {
        let link = Link {
            events: mpsc::unbounded_channel().0,
            queued: Arc::default(),
            transport: Default::default(),
            audio: None,
            audio_queued: Arc::default(),
            name: Arc::from(""),
            live: false,
            embed: None,
            unlisted,
            owner: false,
            video_received: false,
            exact: false,
            screen: false,
            exact_zstd: false,
            video: salsa_proto::video::VideoCodecs::ALL,
        };
        let mut slot = Self::new(
            role,
            key,
            (0, link),
            egress.is_some(),
            egress.unwrap_or(Egress::Rects),
            number,
        );
        slot.conn = None;
        slot
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A record round-trips, and one of another version, or that isn't one, is refused.
    #[test]
    fn kept_records_round_trip_and_another_version_is_refused() {
        let record = Record {
            version: RECORD_VERSION,
            owner: "u-1".into(),
            embed_user: Some("e".into()),
            target: "dev-ssh".into(),
            ssh_user: "dev".into(),
            started: 7,
            slots: vec![KeptSlot {
                viewer_id: "v-1".into(),
                controller: true,
                key: "jkt".into(),
                number: 1,
                unlisted: false,
                egress: Some("v".into()),
                asked: Some("passthrough".into()),
            }],
            next_number: 2,
            modes: Modes::default(),
            watch: None,
            desktop: Some(KeptDesktop {
                rdp: true,
                clipboard: None,
                epochs: RdpEpochs::Reconnect,
                profile: Some(GfxProfile::default()),
                legacy: false,
                framed_only: false,
                audit_track: true,
                checkpoints: false,
            }),
        };
        assert_eq!(Record::decode(&record.encode()).unwrap(), record);
        let other = Record {
            version: RECORD_VERSION + 1,
            ..record
        };
        assert!(Record::decode(&other.encode()).is_err());
        assert!(Record::decode(b"{").is_err());
    }
}
