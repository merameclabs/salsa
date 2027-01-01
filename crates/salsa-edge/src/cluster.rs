//! This edge as a node of its instance (`docs/design/reliability-and-scale.md`,
//! "Several nodes", point 1). A single `salsa serve` is a cluster of one and runs this same code.
//!
//! - **Its name** outlives its restarts: `<state>/node`, made at its first start (this machine's
//!   name and four random hex digits) unless `[node] name` chooses it, with the state directory's
//!   own id beside it ([`Identity`]).
//! - **Its store:** `[store] path` or `[store] url` (Postgres), or
//!   `salsa.db` in the state directory. The state directory's `store-path` says which, for the
//!   CLIs given it ([`salsa_control::store::set_store_location`]).
//! - **Its row** in the store's `nodes`: written at its start, before it tidies anything
//!   ([`start`]), then every [`BEAT`] ([`beat`]). A start that the store refuses (a live node of
//!   its name from another state directory; on SQLite, a live node on another machine) ends the
//!   edge's start with the reason.
//! - **What it tidies at its start** is its own: the sessions it had open, its runs, its agents'
//!   sandbox targets (and those of no node: written before the store knew its nodes). Its store
//!   connections are its node's ([`salsa_control::Store::on_node`]), which is how the store knows
//!   whose each is.
//!
//! - **The instance's keys**: its keys process holds the instance key, which every
//!   node of the instance has (a joined node's came with its join token). At its start the node
//!   checks that the store's instance is its key's ([`vault_start`]), puts there each vault file
//!   the store doesn't have yet, and takes every one the store has; then, about each second, it
//!   puts what its own writes changed and takes what the others put ([`vault_sync`]). The edge
//!   carries sealed bytes alone: the keys process seals and opens them.
//!
//! - **Its key**: its keys process holds the node key, and its start writes
//!   the public key in the store's `node_keys` ([`start`]). `POST /cluster/hello` ([`hello`]) takes
//!   another node's signed hello, checked against that node's key in the store
//!   ([`salsa_control::trust`]), and answers with this node's, signed by its keys process: what
//!   the relay authenticates nodes by.
//! - **Removed** (`salsa node remove`): a node whose row is gone at its beat because an admin
//!   removed it says so and stops ([`Trust::removed`]): `salsa serve` exits
//!   [`salsa_ipc::EXIT_REMOVED`], and
//!   the supervisor starts no edge in its place. A removed node's start is refused before it
//!   writes anything ([`vault_start`]), naming `--join`.
//!
//! What it reads of the machine (its name, the kernel's boot id) it reads before its sandbox.

use std::path::Path;

use anyhow::{Context, Result};
use base64::Engine as _;
pub use salsa_config::store::{absolute, store_location};
use salsa_control::instance::VaultLock;
use salsa_control::nodes::{BEAT, Beat, GivenUp, NodeUrl, Room, Starting, skewed};
use salsa_control::store::Location;
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::config::{NodeSettings, node_name_ok};

/// The file in the state directory that keeps the node's name and the directory's id.
pub const NODE_FILE: &str = "node";

/// What this node knows of its trust: whether an admin removed it, and the hellos it took; and
/// of its standing in the cluster: when it last reached the store, and
/// whether the others gave it up.
#[derive(Debug, Default)]
pub struct Trust {
    /// Cancelled once this node finds that it was removed: the edge stops.
    pub(crate) removed: tokio_util::sync::CancellationToken,
    /// The nonces of the hellos taken lately.
    nonces: std::sync::Mutex<salsa_control::trust::Nonces>,
    /// When this node's newest beat that the store wrote began, on `CLOCK_BOOTTIME`: `None` until
    /// its beats run ([`beat`]). What its runs are driven by ([`Trust::driving`]).
    beat: tokio::sync::watch::Sender<Option<std::time::Duration>>,
    /// Cancelled once this node finds that the others gave it up: its edge
    /// stops, writing nothing of what they took, and the supervisor starts another.
    pub(crate) given_up: tokio_util::sync::CancellationToken,
    /// Whether an admin drained this node, as its last beat read it: it takes no
    /// new session, run or client link, and what it holds goes on.
    pub(crate) draining: tokio::sync::watch::Sender<bool>,
}

impl Trust {
    /// Whether an admin drained this node, as its last beat read it.
    pub(crate) fn draining(&self) -> bool {
        *self.draining.borrow()
    }

    /// Returns once this node may drive its runs: its last beat that the store
    /// wrote began less than `fence` ago, by its own clock (`CLOCK_BOOTTIME`, which counts a
    /// pause of the process or the machine). A node that hasn't reached the store for as long as
    /// the others take to give it up stops acting on targets, so that a run they take on has one
    /// driver; it goes on at its next beat, or never, if they gave it up. A node whose beats don't
    /// run (a test's) never waits.
    pub(crate) async fn driving(&self, fence: std::time::Duration) {
        let mut beats = self.beat.subscribe();
        let mut said = false;
        loop {
            let Some(at) = *beats.borrow_and_update() else {
                return;
            };
            let since = salsa_ipc::pause::boottime().saturating_sub(at);
            if since < fence {
                return;
            }
            if !said {
                said = true;
                tracing::warn!(
                    since_ms = since.as_millis() as u64,
                    "a run waits to act: this node hasn't reached the store for longer than the \
                     others wait before they give it up"
                );
            }
            if beats.changed().await.is_err() {
                return;
            }
        }
    }
}

/// How long a node goes without a beat the store wrote, by the store's clock or its own, before
/// it counts as asleep through it: a pause of the machine, or a store that
/// didn't answer. Its silence then is no one's: the time it counts others silent starts again.
pub const AWAKE_GAP: std::time::Duration = std::time::Duration::from_secs(6);

/// Since when this node has beaten with no gap of [`AWAKE_GAP`]: the time it
/// may count another node silent from.
#[derive(Debug, Default)]
pub(crate) struct Awake {
    /// Its last beat the store wrote: the store's clock (Unix ms), and its own (`CLOCK_BOOTTIME`).
    last: Option<(i64, std::time::Duration)>,
    /// The store's clock at the first beat after its last gap.
    since: i64,
}

impl Awake {
    /// A beat the store wrote at `at_ms` (its clock), begun at `boot` (this node's): since when
    /// this node has been awake.
    pub(crate) fn beat(&mut self, at_ms: i64, boot: std::time::Duration) -> i64 {
        let gap = AWAKE_GAP.as_millis() as i64;
        let asleep = self.last.is_none_or(|(last, last_boot)| {
            at_ms - last > gap || boot.saturating_sub(last_boot) > AWAKE_GAP
        });
        if asleep {
            self.since = at_ms;
        }
        self.last = Some((at_ms, boot));
        self.since
    }
}

/// The edge's end when this node was removed, at its start or at a beat: `salsa edge` exits
/// [`salsa_ipc::EXIT_REMOVED`].
#[derive(Debug)]
pub struct Removed(pub String);

impl std::fmt::Display for Removed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Removed {}

/// Who this node is, and where its store is: made before the sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    /// The state directory's own id: a second directory given the same name isn't this node.
    pub id: String,
    /// The kernel's boot id (`dev:NAME` for `[node] dev_machine`).
    pub machine: String,
    /// Where the other nodes reach it, `HOST:PORT`.
    pub address: String,
    /// Its store: a SQLite file, or a Postgres database.
    pub store: Location,
    /// `[node] dev_clock_offset_s`, in milliseconds: `--dev`'s stand-in for a wrong clock.
    pub clock_offset_ms: i64,
}

impl Identity {
    /// This node's wall clock, Unix milliseconds.
    pub fn clock_ms(&self) -> i64 {
        salsa_control::store::now_ms() as i64 + self.clock_offset_ms
    }
}

/// `<state>/node`'s contents.
#[derive(Debug, Serialize, Deserialize)]
struct NodeFile {
    name: String,
    id: String,
}

/// Makes the state directory (0700) when it is missing, records where its store is, and reads or
/// makes the node's name: before the sandbox, as the edge makes its other files.
pub fn prepare(
    state_dir: &Path,
    listen: std::net::SocketAddr,
    store: Option<&Location>,
    node: &NodeSettings,
) -> Result<Identity> {
    use std::os::unix::fs::DirBuilderExt;
    if !state_dir.is_dir() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(state_dir)
            .with_context(|| format!("creating {}", state_dir.display()))?;
    }
    let store = store.map(absolute).transpose()?;
    salsa_control::store::set_store_location(state_dir, store.as_ref())?;
    let store = salsa_control::store::store_location(state_dir)?;
    let hostname = read_trimmed("/proc/sys/kernel/hostname").unwrap_or_default();
    let (name, id) = name_and_id(state_dir, node.name.as_deref(), &hostname)?;
    let machine = match &node.dev_machine {
        Some(dev) => format!("dev:{dev}"),
        None => read_trimmed("/proc/sys/kernel/random/boot_id")
            .context("reading this machine's boot id")?,
    };
    let address = match &node.address {
        Some(address) => address.clone(),
        None if listen.ip().is_unspecified() && !hostname.is_empty() => {
            format!("{hostname}:{}", listen.port())
        }
        None => listen.to_string(),
    };
    Ok(Identity {
        name,
        id,
        machine,
        address,
        store,
        clock_offset_ms: node.dev_clock_offset_ms,
    })
}

fn read_trimmed(path: &str) -> Result<String> {
    Ok(std::fs::read_to_string(path)
        .with_context(|| format!("reading {path}"))?
        .trim()
        .to_owned())
}

/// The name of the node whose state directory `state_dir` is, as its last start wrote it
/// (`<state>/node`): `None` before its first start, or when the file can't be read.
pub fn node_name(state_dir: &Path) -> Option<String> {
    let bytes = std::fs::read(state_dir.join(NODE_FILE)).ok()?;
    serde_json::from_slice::<NodeFile>(&bytes)
        .ok()
        .map(|n| n.name)
}

/// The node's name and the state directory's id: `<state>/node`'s, made at the first start. A
/// `[node] name` that differs renames the node, the id kept.
fn name_and_id(state_dir: &Path, chosen: Option<&str>, hostname: &str) -> Result<(String, String)> {
    let path = state_dir.join(NODE_FILE);
    let kept: Option<NodeFile> = match std::fs::read(&path) {
        Ok(bytes) => Some(
            serde_json::from_slice(&bytes)
                .with_context(|| format!("reading {}: not the node's name", path.display()))?,
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let id = match &kept {
        Some(kept) => kept.id.clone(),
        None => salsa_ipc::random_id::<16>(""),
    };
    let name = match (chosen, &kept) {
        (Some(chosen), _) => chosen.to_owned(),
        (None, Some(kept)) if node_name_ok(&kept.name) => kept.name.clone(),
        _ => default_name(hostname),
    };
    if kept
        .as_ref()
        .is_none_or(|kept| kept.name != name || kept.id != id)
    {
        let text = serde_json::to_vec(&NodeFile {
            name: name.clone(),
            id: id.clone(),
        })?;
        let new = state_dir.join(format!("{NODE_FILE}.new"));
        std::fs::write(&new, text).with_context(|| format!("writing {}", new.display()))?;
        std::fs::rename(&new, &path).with_context(|| format!("writing {}", path.display()))?;
    }
    Ok((name, id))
}

/// A first start's name: the machine's name, as a node's name may be, and four random hex digits.
fn default_name(hostname: &str) -> String {
    let base: String = hostname
        .split('.')
        .next()
        .unwrap_or("")
        .chars()
        .map(|c| c.to_ascii_lowercase())
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
        .take(50)
        .collect();
    let base = base.trim_matches('-');
    let suffix = salsa_ipc::random_id::<2>("");
    if base.is_empty() {
        format!("node-{suffix}")
    } else {
        format!("{base}-{suffix}")
    }
}

/// Writes the node's row as it starts, before it tidies anything: refused, with the reason, when
/// the store says it may not start. A clock further than 5 s from the store's is logged.
pub(crate) async fn start(state: &AppState) -> Result<()> {
    let me = state.identity.clone();
    let key = node_key(state).await?;
    let kid = key.kid.clone();
    let starting = Starting {
        name: me.name.clone(),
        id: me.id.clone(),
        machine: me.machine.clone(),
        address: me.address.clone(),
        version: state.config.server_version.clone(),
        key,
    };
    let clock = me.clock_ms();
    let started = state
        .db
        .run(move |s| s.node_start(&starting, clock))
        .await
        .context("starting as a node of the store")?;
    let url = own_url(state);
    let (name, id, written) = (me.name.clone(), me.id.clone(), url.clone());
    state
        .db
        .run(move |s| s.node_url_set(&name, &id, written.as_ref()))
        .await
        .context("writing this node's own URL")?;
    tracing::info!(
        node = %me.name,
        address = %me.address,
        url = url.as_ref().map(|u| u.url.as_str()),
        others = ?started.others,
        store = %me.store.label(),
        key = %kid,
        "node started"
    );
    if skewed(started.clock_offset_ms) {
        tracing::warn!(
            node = %me.name,
            offset_ms = started.clock_offset_ms,
            "{}",
            skew_message(started.clock_offset_ms)
        );
    }
    Ok(())
}

/// This node's own public URL as the store keeps it: `[node] url`, and the
/// certificate its QUIC serves now. `None` without one.
fn own_url(state: &AppState) -> Option<NodeUrl> {
    Some(NodeUrl {
        url: state.config.targets.node.url.clone()?,
        webtransport: state.webtransport.as_ref().map(|c| c.sha256()),
    })
}

/// How often a node takes the vault's changes that the other nodes put in the store.
pub const VAULT_POLL: std::time::Duration = std::time::Duration::from_secs(1);

/// The vault at the node's start: refused when the store's instance key isn't this
/// node's; else each vault file the store has no entry for goes there, and every entry the store
/// has comes here. The last entry's `seq`, for [`vault_sync`].
pub(crate) async fn vault_start(state: &AppState) -> Result<i64> {
    // No CLI writes the vault files meanwhile ([`VaultLock`]).
    let _locked = vault_locked(state, state.keys.syncing().await)
        .await
        .context("taking the vault's lock")?;
    // A node an admin removed writes nothing: its state directory never starts again.
    let key = node_key(state).await?;
    let id = state.identity.id.clone();
    if let Some(removed) = state
        .db
        .run(move |s| s.node_removed(&id, &key.kid))
        .await
        .context("reading whether this node was removed")?
    {
        return Err(Removed(removed.refusal()).into());
    }
    let (instance, entries) = state
        .keys
        .vault_export(None)
        .await
        .map_err(|e| anyhow::anyhow!("reading the vault for the other nodes: {e}"))?;
    let node = state.identity.name.clone();
    let now = salsa_control::store::now();
    let mine = instance.clone();
    let (theirs, rows) = state
        .db
        .run(move |s| {
            if let Some(theirs) = s.instance_key(&mine, now)? {
                return Ok((Some(theirs), Vec::new()));
            }
            for entry in &entries {
                s.vault_entry_put(&entry.name, entry.sealed.as_deref(), &node, now, true)?;
            }
            Ok((None, s.vault_entries_since(0)?))
        })
        .await
        .context("putting the vault in the store")?;
    if let Some(theirs) = theirs {
        anyhow::bail!(
            "this node's instance key is {instance}, and the store's instance is {theirs}'s: this \
             state directory's keys/ are another instance's. A node joins this instance on a new \
             state directory, with a token from one of its nodes: salsa node token there, then \
             salsa serve --join TOKEN here"
        );
    }
    let last = rows.last().map_or(0, |r| r.seq);
    let changed = import(state, rows)
        .await
        .map_err(|e| anyhow::anyhow!("taking the vault from the store: {e}"))?;
    tracing::info!(instance = %instance, changed = ?changed, "the vault is the instance's");
    Ok(last)
}

async fn import(
    state: &AppState,
    rows: Vec<salsa_control::instance::VaultRow>,
) -> Result<Vec<String>, String> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let entries = rows
        .into_iter()
        .map(|r| salsa_ipc::keys::VaultEntry {
            name: r.name,
            sealed: r.sealed,
        })
        .collect();
    state.keys.vault_import(entries).await
}

/// Keeps the vault the same as the other nodes' until the edge shuts down: each change this
/// node's writes made goes to the store at once, and every [`VAULT_POLL`], or when
/// [`crate::keys::Keys::caught_up`] asks, the entries put after `last` come here
/// ([`vault_sync_once`]).
pub(crate) fn vault_sync(state: &AppState, mut last: i64) {
    let state = state.clone();
    // A request taken before the loop's first turn waits for its turns too.
    state.keys.sync_runs();
    tokio::spawn(async move {
        // The other nodes' entries come by a commit: where commits are seen as they land the
        // turn is taken then, and every ten periods besides ([`crate::db::Db::looks`]).
        let mut looks = state.db.looks(VAULT_POLL);
        let mut push_put = false;
        loop {
            tokio::select! {
                () = state.shutdown.cancelled() => return,
                () = looks.next() => {}
                () = state.keys.changed_rung() => {}
            }
            state.keys.turn_started();
            last = vault_sync_once(&state, last, &mut push_put).await;
            state.keys.turn_ended();
        }
    });
}

/// The vault's lock ([`VaultLock`]), taken while this edge's writes are held off (`writes`):
/// released when the guard drops.
async fn vault_locked(
    state: &AppState,
    writes: tokio::sync::OwnedRwLockWriteGuard<()>,
) -> Result<VaultLocked> {
    let lock = state.vault_lock.clone();
    let taken = lock.clone();
    tokio::task::spawn_blocking(move || taken.acquire())
        .await
        .context("waiting for the vault's lock")??;
    Ok(VaultLocked {
        lock,
        _writes: writes,
    })
}

/// The vault's lock, held, and this edge's writes held off, until it drops.
struct VaultLocked {
    lock: VaultLock,
    _writes: tokio::sync::OwnedRwLockWriteGuard<()>,
}

impl Drop for VaultLocked {
    fn drop(&mut self) {
        self.lock.release();
    }
}

/// One turn of [`vault_sync`], with this edge's vault writes held off and the vault's lock held,
/// so that no write, of this edge's or of a CLI's, is between its file and the store meanwhile:
/// puts this node's changes in the store, then takes the entries put after `last` into the vault.
/// The `seq` it took up to. A turn whose changes didn't go to the store takes nothing: an older
/// entry of a name would be written over the change.
pub(crate) async fn vault_sync_once(state: &AppState, last: i64, push_put: &mut bool) -> i64 {
    let _locked = match vault_locked(state, state.keys.syncing().await).await {
        Ok(locked) => locked,
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "taking the vault's lock");
            return last;
        }
    };
    let mut names = state.keys.take_changed();
    // The push key goes once: the first node's that the store has is every node's.
    if *push_put {
        names.retain(|n| n != "push");
    }
    if !names.is_empty() {
        match put(state, names.clone()).await {
            Ok(()) => *push_put |= names.iter().any(|n| n == "push"),
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), ?names, "putting the vault's changes in the store");
                // Tried again at the next change or tick.
                for name in names {
                    state.keys.changed_again(name);
                }
                return last;
            }
        }
    }
    let since = last;
    match state.db.run(move |s| s.vault_entries_since(since)).await {
        Ok(rows) => {
            let Some(seq) = rows.last().map(|r| r.seq) else {
                return last;
            };
            match import(state, rows).await {
                Ok(_) => seq,
                Err(e) => {
                    tracing::warn!(error = %e, "taking the other nodes' vault changes");
                    last
                }
            }
        }
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "reading the vault's changes");
            last
        }
    }
}

/// Puts the vault entries `names` in the store, as this node's keys process seals them now.
async fn put(state: &AppState, names: Vec<String>) -> Result<()> {
    let (_, entries) = state
        .keys
        .vault_export(Some(names))
        .await
        .map_err(anyhow::Error::msg)?;
    let node = state.identity.name.clone();
    let now = salsa_control::store::now();
    state
        .db
        .run(move |s| {
            for e in &entries {
                s.vault_entry_put(&e.name, e.sealed.as_deref(), &node, now, e.name == "push")?;
            }
            Ok(())
        })
        .await
}

/// The node stops cleanly: its row says so, and it is gone at once (not 15 s after its last beat).
pub(crate) async fn stopped(state: &AppState) {
    let (name, id) = (state.identity.name.clone(), state.identity.id.clone());
    if let Err(e) = state.db.run(move |s| s.node_stopped(&name, &id)).await {
        tracing::warn!("the node's row couldn't say it stopped: {e:#}");
    }
}

/// What a node whose clock is `offset_ms` from the store's is told.
pub(crate) fn skew_message(offset_ms: i64) -> String {
    let (how, by) = if offset_ms >= 0 {
        ("ahead of", offset_ms)
    } else {
        ("behind", -offset_ms)
    };
    format!(
        "this node's clock is {:.1} s {how} the store's, more than 5 s: a ticket one node makes \
         lives a minute by another's clock, so set this machine's clock right (NTP)",
        by as f64 / 1000.0
    )
}

/// The node key's public key, from the keys process.
async fn node_key(state: &AppState) -> Result<salsa_control::nodes::PublicKey> {
    state
        .keys
        .node_key()
        .await
        .map_err(|e| anyhow::anyhow!("the keys process's node key: {e}"))
}

/// Why this node's row is gone at a beat: an admin's removal, which stops the node, or not.
async fn lost(state: &AppState) {
    let id = state.identity.id.clone();
    let Ok(key) = node_key(state).await else {
        return;
    };
    match state.db.run(move |s| s.node_removed(&id, &key.kid)).await {
        Ok(Some(removed)) => {
            let why = removed.stopping();
            tracing::error!(node = %state.identity.name, "{why}");
            eprintln!("salsa serve: {why}");
            state.trust.removed.cancel();
        }
        Ok(None) => {}
        Err(e) => tracing::warn!("reading whether this node was removed: {e:#}"),
    }
}

/// How many beats apart a node forgets the agents' call buckets that are full again:
/// about once a minute.
const TIDY_BUCKETS_EVERY: u32 = 30;

/// Writes the node's row every [`BEAT`] until the edge shuts down: seen now, its clock, and what
/// it holds and has room for; and at once when its frame budget's room changes,
/// so that a full node hands a desktop to the one the store says has the most room left. A row gone
/// because an admin removed the node stops it.
///
/// Each beat also reads whether another node is up: while one is, an agent's limits are counted in
/// the store ([`crate::limits`]).
///
/// After each beat the store wrote, the node gives up each other node that has
/// been silent for `[node]`'s [`lost_after`](crate::config::NodeSettings::lost_after) of the time
/// it was awake itself ([`Awake`]), and tidies what that node held ([`give_up`]); so all the
/// nodes paused together give no one up. That, and forgetting the buckets, wait for the store's
/// writer lock, so they run beside the beats, one round at a time, and no beat waits for them. A beat refused because the others gave this node up
/// stops its edge ([`given_up`]).
pub(crate) fn beat(state: &AppState) {
    let state = state.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(BEAT);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut lost = false;
        let mut beats = 0u32;
        let mut awake = Awake::default();
        let lost_after = state.config.targets.node.lost_after();
        // What the store has of this node's own URL: its start wrote it, and a beat writes it
        // again once QUIC's certificate is replaced.
        let mut url = own_url(&state);
        // The nodes' own URLs the pages' policy names, as last read.
        let mut urls: Vec<String> = Vec::new();
        // The last beat's upkeep, which may still be under way.
        let mut upkeep: Option<tokio::task::JoinHandle<()>> = None;
        // A minute's tidying is due, until a round of upkeep takes it on.
        let mut tidy = false;
        loop {
            tokio::select! {
                () = state.shutdown.cancelled() => return,
                _ = tick.tick() => {}
                () = state.budget.changed() => {}
            }
            beats = beats.wrapping_add(1);
            tidy |= beats.is_multiple_of(TIDY_BUCKETS_EVERY);
            let me = state.identity.clone();
            let room = room(&state);
            let clock = me.clock_ms();
            let (name, id) = (me.name.clone(), me.id.clone());
            let begun = salsa_ipc::pause::boottime();
            let carried = state.salsa_clients.carried();
            let now_url = own_url(&state);
            let new_url = (now_url != url).then(|| now_url.clone());
            // What a beat writes no reader of this node waits for: its commit wakes none of
            // them ([`crate::db::Db::run_unread`]).
            let beat = state
                .db
                .run_unread(move |s| {
                    let written = s.node_beat(&name, &id, clock, room)?;
                    if let Some(new_url) = new_url
                        && written.written()
                    {
                        s.node_url_set(&name, &id, new_url.as_ref())?;
                    }
                    let others = s.others_up_count()?;
                    let draining = written.written() && s.node_drain_beat(&name, carried)?;
                    let urls = s.node_urls()?;
                    anyhow::Ok((written, others, draining, urls))
                })
                .await;
            if let Ok((written, others, draining, now_urls)) = &beat {
                state.limits.set_others_up(*others);
                if written.written() {
                    drained(&state, *draining);
                    url = now_url;
                }
                if *now_urls != urls {
                    let csp = crate::http::csp(now_urls);
                    match axum::http::HeaderValue::from_str(&csp) {
                        Ok(csp) => *state.csp.write().expect("not poisoned") = csp,
                        Err(e) => tracing::warn!(error = %e, "the nodes' URLs make no policy"),
                    }
                    urls.clone_from(now_urls);
                }
            }
            match beat.map(|(written, others, ..)| (written, others)) {
                Ok((Beat::Written(at), others)) => {
                    lost = false;
                    state.trust.beat.send_replace(Some(begun));
                    let since = awake.beat(at, begun);
                    if upkeep.as_ref().is_none_or(|u| u.is_finished()) {
                        let state = state.clone();
                        let tidy = std::mem::take(&mut tidy) && others > 0;
                        upkeep = Some(tokio::spawn(async move {
                            if tidy && let Err(e) = state.db.run(|s| s.tidy_call_buckets()).await {
                                tracing::warn!("forgetting the agents' full buckets: {e:#}");
                            }
                            give_up_silent(&state, at, since, lost_after).await;
                        }));
                    }
                }
                Ok((Beat::GivenUp, _)) => {
                    given_up(&state);
                    return;
                }
                Ok((Beat::Gone, _)) if !lost => {
                    lost = true;
                    self::lost(&state).await;
                    if state.trust.removed.is_cancelled() {
                        return;
                    }
                    tracing::warn!(
                        node = %me.name,
                        "this node's row in the store is gone or another node's: it is listed as \
                         gone until it starts again"
                    );
                }
                Ok((Beat::Gone, _)) => {}
                Err(e) => tracing::warn!(node = %me.name, "the node's beat: {e:#}"),
            }
        }
    });
}

/// What a beat read of this node's drain: drained, it takes nothing new, its idle
/// client links are told to link elsewhere, and the client streams it carries for other nodes'
/// sessions are asked to move ([`crate::salsa_client::Clients::drain`]), at each beat until none
/// is left. Undrained, it serves again.
fn drained(state: &AppState, draining: bool) {
    let was = state.trust.draining.send_replace(draining);
    if draining != was {
        if draining {
            tracing::warn!(
                node = %state.identity.name,
                "this node is drained: it takes no new session, run or Salsa client link, and \
                 what it holds goes on"
            );
        } else {
            tracing::info!(node = %state.identity.name, "this node serves again: undrained");
        }
    }
    if draining {
        state.salsa_clients.drain();
    }
}

/// Gives up each other node silent since before `at_ms - lost_after` by the store's clock, when
/// this node has been awake since before then too (`since_ms`), and tidies what it held.
pub(crate) async fn give_up_silent(
    state: &AppState,
    at_ms: i64,
    since_ms: i64,
    lost_after: std::time::Duration,
) {
    let before = at_ms - lost_after.as_millis() as i64;
    if since_ms >= before {
        return;
    }
    let silent = match state.db.run(move |s| s.silent_nodes(before)).await {
        Ok(silent) => silent,
        Err(e) => {
            tracing::warn!("reading the nodes that went silent: {e:#}");
            return;
        }
    };
    for (node, started_at) in silent {
        let now = salsa_control::store::now();
        let name = node.clone();
        match state
            .db
            .run(move |s| s.node_give_up(&name, started_at, before, now))
            .await
        {
            Ok(Some(given)) => give_up(state, given, at_ms - before).await,
            // Another node gave it up first, or it beat again.
            Ok(None) => {}
            Err(e) => tracing::warn!(%node, "giving up a silent node: {e:#}"),
        }
    }
}

/// What this node does once it gave up `given`, the store's part done: it
/// removes the node's agents' sandbox targets, and drives its runs.
async fn give_up(state: &AppState, given: GivenUp, silent_ms: i64) {
    tracing::warn!(
        node = %given.node,
        silent_ms,
        sessions = given.sessions.len(),
        runs = given.runs.len(),
        agents = given.agents.len(),
        approvals = given.approvals.len(),
        embed_sessions = given.embed_sessions,
        "gave up a node that stopped answering: its sessions are closed in the audit log \
         (node_lost), and this node drives its runs"
    );
    for s in &given.sessions {
        tracing::info!(node = %given.node, session = %s.session, kind = %s.kind, "audit: closed a session of a node given up");
    }
    match crate::sandboxes::remove_on(state, &given.node).await {
        Ok(0) => {}
        Ok(n) => {
            tracing::info!(node = %given.node, count = n, "removed the sandbox targets of a node given up")
        }
        Err(e) => {
            tracing::warn!(node = %given.node, "removing the sandbox targets of a node given up: {e:#}")
        }
    }
    crate::runs::take_over(state, &given.runs).await;
}

/// The others gave this node up: what it held is theirs now. It stops: what
/// its sessions' ends would write the node that gave it up wrote, so its audit forgets them, and
/// its edge exits with an error for the supervisor to start another, which takes back nothing.
pub(crate) fn given_up(state: &AppState) {
    let why = format!(
        "the other nodes gave this node, {}, up: it didn't reach the store for {} s. Its sessions \
         were closed in the audit log (node_lost) and its runs are driven by another node; its \
         edge stops, and another starts in its place, which takes back nothing",
        state.identity.name,
        state.config.targets.node.lost_after().as_secs()
    );
    tracing::error!("{why}");
    state.audit.forget_open();
    state.trust.given_up.cancel();
}

/// A node as the API's `AdminNode` and `salsa node list --json` give it.
pub fn node_json(n: &salsa_control::nodes::Node) -> serde_json::Value {
    use salsa_control::store::rfc3339;
    serde_json::json!({
        "name": n.name,
        "address": n.address,
        "version": n.version,
        "schema_version": n.schema_version,
        "started_at": rfc3339(n.started_at_ms / 1000),
        "seen_at": rfc3339(n.seen_at_ms / 1000),
        "seen_ago_ms": n.seen_ago_ms,
        "state": n.state().as_str(),
        "draining": n.drain.is_some(),
        "drained_by": n.drain.as_ref().map(|d| d.by.as_str()),
        "drained_at": n.drain.as_ref().map(|d| rfc3339(d.since_ms / 1000)),
        "runs": n.runs,
        "client_links": n.links,
        "carried_streams": n.drain.as_ref().and_then(|d| d.carried),
        "holding": n.holding(),
        "clock_offset_ms": n.clock_offset_ms,
        "clock_skewed": n.skewed(),
        "sessions": n.sessions,
        "room": {"desktops": n.desktops, "encode_units": n.encode_units},
        "key": n.key.as_ref().map(|k| serde_json::json!({
            "id": k.kid,
            "public_key": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&k.public_key),
        })),
    })
}

/// `POST /cluster/hello`'s body: another node's hello, and its signature (base64url).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HelloBody {
    from: String,
    to: String,
    at_ms: i64,
    nonce: String,
    signature: String,
    /// The TLS connection it is bound to; one that is marks the connection as its
    /// node's, for the relay's requests that follow on it.
    #[serde(default)]
    binding: Option<String>,
}

/// The largest body `POST /cluster/hello` reads.
const MAX_HELLO_BODY: usize = 4096;

/// `POST /cluster/hello`: another node's hello, checked against its key in
/// the store. Taken: 200, with this node's hello back to it (the same nonce, signed by this
/// node's keys process). Refused: 403 `{"error", "reason"}`, the reason for a person; a body
/// that isn't one, 400.
///
/// A hello bound to a TLS connection is taken only on that connection, and marks
/// it as its node's: the relay's requests that follow on it are admitted ([`crate::relay`]).
/// The answer is bound the same way.
pub(crate) async fn hello(
    axum::extract::State(state): axum::extract::State<AppState>,
    link: Option<axum::Extension<crate::relay::Link>>,
    body: axum::body::Bytes,
) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    let refuse = |status: StatusCode, error: &str, reason: String| {
        (
            status,
            axum::Json(serde_json::json!({"error": error, "reason": reason})),
        )
            .into_response()
    };
    if body.len() > MAX_HELLO_BODY {
        return refuse(
            StatusCode::PAYLOAD_TOO_LARGE,
            "malformed",
            format!("a hello is at most {MAX_HELLO_BODY} bytes"),
        );
    }
    let body: HelloBody = match serde_json::from_slice(&body) {
        Ok(body) => body,
        Err(e) => {
            return refuse(
                StatusCode::BAD_REQUEST,
                "malformed",
                format!("not a hello: {e}"),
            );
        }
    };
    let Ok(signature) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&body.signature)
    else {
        return refuse(
            StatusCode::BAD_REQUEST,
            "malformed",
            "the signature isn't base64url".into(),
        );
    };
    let theirs = salsa_ipc::keys::NodeHello {
        from: body.from,
        to: body.to,
        at_ms: body.at_ms,
        nonce: body.nonce,
        binding: body.binding,
    };
    if let Some(binding) = &theirs.binding
        && !link.as_ref().is_some_and(|l| l.binds(binding))
    {
        tracing::warn!(from = ?theirs.from, "a node's hello bound to another connection, refused");
        return refuse(
            StatusCode::FORBIDDEN,
            "not_bound",
            "the hello is bound to another TLS connection than the one it came on".into(),
        );
    }
    let me = state.identity.name.clone();
    let now = state.identity.clock_ms();
    let checked = {
        let (hello, me) = (theirs.clone(), me.clone());
        state
            .db
            .run(move |s| s.check_hello(&hello, &signature, &me, now))
            .await
    };
    let taken = match checked {
        Ok(checked) => checked.and_then(|()| {
            state
                .trust
                .nonces
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take(&theirs.nonce, now)
        }),
        Err(e) => {
            tracing::warn!("checking a hello: {e:#}");
            return refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                "store_failed",
                "the store didn't answer".into(),
            );
        }
    };
    if let Err(refused) = taken {
        // `from` is anyone's, unchecked when malformed: escaped (`?`), so it writes no log line.
        tracing::warn!(from = ?theirs.from, code = refused.code, reason = %refused.reason, "a node's hello refused");
        return refuse(StatusCode::FORBIDDEN, refused.code, refused.reason);
    }
    if theirs.binding.is_some()
        && let Some(axum::Extension(link)) = &link
        && !link.mark(&theirs.from)
    {
        return refuse(
            StatusCode::FORBIDDEN,
            "another_node",
            "another node's hello marked this connection first".into(),
        );
    }
    let ours = salsa_ipc::keys::NodeHello {
        from: me,
        to: theirs.from.clone(),
        at_ms: state.identity.clock_ms(),
        nonce: theirs.nonce.clone(),
        binding: theirs.binding.clone(),
    };
    let signature = match state.keys.sign_hello(&ours).await {
        Ok(signature) => signature,
        Err(e) => {
            tracing::warn!("signing this node's hello: {e}");
            return refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                "keys_failed",
                "the keys process didn't sign this node's hello".into(),
            );
        }
    };
    tracing::info!(from = %theirs.from, "a node's hello taken");
    axum::Json(crate::relay::hello_json(&ours, &signature)).into_response()
}

/// `GET /admin/nodes`: the instance's nodes, by name, paged.
pub(crate) async fn list(
    state: &AppState,
    uri: &axum::http::Uri,
) -> Result<axum::response::Response, crate::api::ApiError> {
    use crate::app_api::{self, paging, query_params};
    use axum::response::IntoResponse;
    let mut errors = Vec::new();
    let params = query_params(uri, "admin_node_list", &["limit", "cursor"], &mut errors);
    let get = |name: &str| {
        params
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    };
    let (limit, after) = paging(get, None, None, &mut errors);
    if !errors.is_empty() {
        return Err(crate::api::ApiError::fields(errors));
    }
    let nodes = state
        .db
        .run(|s| s.nodes())
        .await
        .map_err(crate::api::ApiError::store_failed)?;
    let items = nodes.into_iter().map(|n| (n.name.clone(), n)).collect();
    let answer = app_api::page(
        items,
        after.as_deref(),
        limit,
        |last| app_api::cursor(last, None, None),
        |_, n| node_json(&n),
    );
    Ok(axum::Json(answer).into_response())
}

/// The largest body `POST /admin/nodes/{name}/drain` reads.
const MAX_DRAIN_BODY: usize = 1024;

/// `POST /admin/nodes/{name}/drain`, `{"last": bool}`: the node takes no new
/// session, run or client link from its next beat, and what it holds goes on. 200, the node. The
/// last node serving is drained only with `"last": true` (409 `precondition_failed` otherwise).
/// The store keeps who drained it (`drained_by`).
pub(crate) async fn drain(
    state: &AppState,
    raw: &str,
    actor: String,
    uri: &axum::http::Uri,
    headers: &axum::http::HeaderMap,
    body: axum::body::Body,
) -> Result<axum::response::Response, crate::api::ApiError> {
    use crate::api::{ApiError, Code};
    use crate::app_api::{body_error, no_query, unknown_members};
    use salsa_control::nodes::DrainRefused;
    let name = crate::admin_api::name_or_404(raw, node_name_ok, "node")?;
    no_query(uri, "admin_node_drain")?;
    let doc = crate::admin_api::json_body_within(headers, body, MAX_DRAIN_BODY).await?;
    let serde_json::Value::Object(fields) = &doc else {
        return Err(ApiError::fields(vec![body_error(
            "",
            "must be an object: {\"last\"}",
        )]));
    };
    let mut errors = unknown_members(fields, &["last"], "NodeDrain");
    let last = match fields.get("last") {
        None => false,
        Some(serde_json::Value::Bool(b)) => *b,
        Some(_) => {
            errors.push(body_error("/last", "must be true or false"));
            false
        }
    };
    if !errors.is_empty() {
        return Err(ApiError::fields(errors));
    }
    let (node, by) = (name.clone(), actor.clone());
    let drained = state
        .db
        .run(move |s| s.node_drain(&node, &by, last))
        .await
        .map_err(ApiError::store_failed)?;
    match drained {
        Ok(was_serving) => {
            if was_serving {
                tracing::info!(node = %name, by = %actor, "admin: node drained");
            }
            node_answer(state, &name).await
        }
        Err(DrainRefused::NoSuchNode) => Err(no_such_node(&name)),
        Err(DrainRefused::Last) => Err(ApiError::new(
            Code::PreconditionFailed,
            format!(
                "{name} is the last node serving: drained, it is the only one that opens what \
                 reaches it. Send {{\"last\": true}} to drain it all the same"
            ),
        )),
    }
}

/// `POST /admin/nodes/{name}/undrain`: the node serves again from its next beat.
/// 200, the node.
pub(crate) async fn undrain(
    state: &AppState,
    raw: &str,
    actor: String,
    uri: &axum::http::Uri,
) -> Result<axum::response::Response, crate::api::ApiError> {
    use crate::api::ApiError;
    let name = crate::admin_api::name_or_404(raw, node_name_ok, "node")?;
    crate::app_api::no_query(uri, "admin_node_undrain")?;
    let node = name.clone();
    let undrained = state
        .db
        .run(move |s| s.node_undrain(&node))
        .await
        .map_err(ApiError::store_failed)?;
    match undrained {
        Ok(was) => {
            if was {
                tracing::info!(node = %name, by = %actor, "admin: node undrained");
            }
            node_answer(state, &name).await
        }
        Err(_) => Err(no_such_node(&name)),
    }
}

fn no_such_node(name: &str) -> crate::api::ApiError {
    crate::api::ApiError::new(crate::api::Code::NotFound, format!("no node {name}"))
}

/// 200 with the node `name` as `AdminNode` gives it, as the store says now.
async fn node_answer(
    state: &AppState,
    name: &str,
) -> Result<axum::response::Response, crate::api::ApiError> {
    use axum::response::IntoResponse;
    let wanted = name.to_owned();
    let node = state
        .db
        .run(move |s| s.node(&wanted))
        .await
        .map_err(crate::api::ApiError::store_failed)?
        .ok_or_else(|| no_such_node(name))?;
    Ok(axum::Json(node_json(&node)).into_response())
}

/// The sessions this node holds, and what its `[budget]` has left.
fn room(state: &AppState) -> Room {
    let people = state
        .sessions
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .len();
    let agents = state.agents.all().len();
    let (desktops, encode_units) = state.budget.room();
    Room {
        sessions: (people + agents) as u32,
        desktops,
        encode_units,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_node_s_name_outlives_its_restarts_and_the_config_chooses_it() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let listen: std::net::SocketAddr = "127.0.0.1:8443".parse().unwrap();
        let first = prepare(&state, listen, None, &NodeSettings::default()).unwrap();
        assert!(node_name_ok(&first.name), "{}", first.name);
        assert_eq!(first.address, "127.0.0.1:8443");
        assert_eq!(first.store, Location::File(state.join("salsa.db")));
        assert!(!first.machine.is_empty());
        let again = prepare(&state, listen, None, &NodeSettings::default()).unwrap();
        assert_eq!((&again.name, &again.id), (&first.name, &first.id));
        let chosen = NodeSettings {
            name: Some("a".into()),
            address: Some("10.0.0.5:9443".into()),
            url: None,
            dev_machine: Some("other".into()),
            dev_clock_offset_ms: 7000,
            dev_lost_after: None,
        };
        let shared = dir.path().join("shared/instance.db");
        let renamed = prepare(
            &state,
            listen,
            Some(&Location::File(shared.clone())),
            &chosen,
        )
        .unwrap();
        assert_eq!(renamed.name, "a");
        assert_eq!(renamed.id, first.id);
        assert_eq!(renamed.address, "10.0.0.5:9443");
        assert_eq!(renamed.machine, "dev:other");
        assert_eq!(renamed.store, Location::File(shared.clone()));
        assert_eq!(
            salsa_control::store::store_file(&state).unwrap(),
            shared,
            "the CLIs find it"
        );
        let now = salsa_control::store::now_ms() as i64;
        assert!((renamed.clock_ms() - now - 7000).abs() < 1000);
        // Without [store] path the state directory's own again.
        let back = prepare(&state, listen, None, &NodeSettings::default()).unwrap();
        assert_eq!(back.store, Location::File(state.join("salsa.db")));
        assert_eq!(back.name, "a");
    }

    #[test]
    fn a_default_name_is_the_machine_s_as_a_name_may_be() {
        let name = default_name("Dev_Box.example.com");
        assert!(name.starts_with("devbox-"), "{name}");
        assert!(node_name_ok(&name), "{name}");
        assert!(default_name("").starts_with("node-"));
        assert!(node_name_ok(&default_name(&"x".repeat(300))));
    }

    /// A node counts another silent only for the time it beat itself with no
    /// gap; a gap of either clock (a pause of the machine, a store that didn't answer) starts
    /// that time again. So nodes paused together give no one up when they wake.
    #[test]
    fn a_node_counts_others_silent_only_while_it_is_awake_itself() {
        use std::time::Duration;
        let mut awake = Awake::default();
        let s = |n: u64| Duration::from_secs(n);
        assert_eq!(awake.beat(100_000, s(100)), 100_000, "its first beat");
        assert_eq!(awake.beat(102_000, s(102)), 100_000);
        assert_eq!(
            awake.beat(107_500, s(107)),
            100_000,
            "a slow beat, under the gap"
        );
        // Paused 20 s, all its clocks with it: awake from its next beat.
        assert_eq!(awake.beat(127_500, s(127)), 127_500);
        assert_eq!(awake.beat(129_500, s(129)), 127_500);
        // Its own clock saw a pause the store's didn't (or the other way round): asleep too.
        assert_eq!(awake.beat(131_500, s(140)), 131_500);
        assert_eq!(awake.beat(140_000, s(142)), 140_000);
    }

    /// Runs are driven while the node's last beat the store wrote is fresh,
    /// wait while it is older than the fence, and go on at the next; a node whose beats don't
    /// run never waits.
    #[tokio::test]
    async fn runs_wait_while_the_node_s_last_beat_is_older_than_the_fence() {
        use std::time::Duration;
        let trust = std::sync::Arc::new(Trust::default());
        let fence = Duration::from_secs(10);
        trust.driving(fence).await;
        let now = salsa_ipc::pause::boottime();
        trust.beat.send_replace(Some(now));
        trust.driving(fence).await;
        trust
            .beat
            .send_replace(Some(now.saturating_sub(Duration::from_secs(11))));
        let waiting = {
            let trust = trust.clone();
            tokio::spawn(async move { trust.driving(fence).await })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!waiting.is_finished(), "a stale beat holds the run");
        trust.beat.send_replace(Some(salsa_ipc::pause::boottime()));
        tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .expect("the next beat lets it go on")
            .unwrap();
    }

    /// `salsa secret set` writes the vault's file, then puts its
    /// entry in the store. A sync between the two that took the name's older entry wrote the
    /// older value over the file, and the next session logged in with it. The sync waits for the
    /// CLI's lock, and takes the new entry.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_cli_s_vault_write_is_never_undone_by_the_older_entry() {
        use salsa_ipc::Secret;
        use salsa_keys::SecretStore as _;
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let state_dir = dir.path().join("state");
        let config = crate::EdgeConfig {
            state_dir: state_dir.clone(),
            dev: true,
            ..crate::EdgeConfig::default()
        };
        let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
        let keys = crate::keys::in_process_at(&state_dir).await;
        let state = crate::test_state_with(config, supervisor, keys).await;
        let last = vault_start(&state).await.unwrap();
        let vault = salsa_keys::FileSecretStore::open(&state_dir).unwrap();
        let targets = ["dev-ssh".to_owned()];
        // What the CLI does: the file, then the store's entry.
        let write = |value: &str| {
            vault
                .set_as(
                    "pw",
                    &targets,
                    &Secret::new(value.as_bytes().to_vec()),
                    true,
                    false,
                    1_700_000_000,
                )
                .unwrap();
        };
        let publish = || {
            let key = salsa_keys::InstanceKey::open(&state_dir).unwrap();
            let names = ["secret/pw".to_owned()];
            let entries = salsa_keys::sync::export(vault.dir(), &key, Some(&names)).unwrap();
            let db = state.db.clone();
            async move {
                db.run(move |s| {
                    for e in &entries {
                        s.vault_entry_put(&e.name, e.sealed.as_deref(), "cli", 1, false)?;
                    }
                    Ok(())
                })
                .await
                .unwrap();
            }
        };
        let value = || {
            let bound = vault.bound_to("dev-ssh").unwrap();
            String::from_utf8(bound[0].value.expose().to_vec()).unwrap()
        };
        // The first value is in the store, and the node hasn't taken it yet.
        write("first-value-0001");
        publish().await;
        // The second: the file is written, and its entry not yet in the store.
        let cli = salsa_control::instance::VaultLock::hold(&state_dir).unwrap();
        write("second-value-0002");
        let mut sync = {
            let state = state.clone();
            tokio::spawn(async move { vault_sync_once(&state, last, &mut false).await })
        };
        assert!(
            tokio::time::timeout(Duration::from_millis(300), &mut sync)
                .await
                .is_err(),
            "the sync didn't wait for the CLI's write to reach the store"
        );
        assert_eq!(value(), "second-value-0002");
        publish().await;
        drop(cli);
        let took = tokio::time::timeout(Duration::from_secs(10), sync)
            .await
            .expect("the sync goes on once the CLI is done")
            .unwrap();
        assert!(took > last);
        assert_eq!(value(), "second-value-0002", "the older entry was taken");
    }

    /// The edge's own write, made while the store has an older entry of the name the node hasn't
    /// taken: the sync puts the write in the store before it takes the entries, so the write
    /// stays, here and in the store.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_edge_s_vault_write_is_put_before_the_older_entry_is_taken() {
        use salsa_ipc::Secret;
        use salsa_keys::SecretStore as _;
        let dir = tempfile::tempdir().unwrap();
        let state_dir = dir.path().join("state");
        let config = crate::EdgeConfig {
            state_dir: state_dir.clone(),
            dev: true,
            ..crate::EdgeConfig::default()
        };
        let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
        let keys = crate::keys::in_process_at(&state_dir).await;
        let state = crate::test_state_with(config, supervisor, keys).await;
        let last = vault_start(&state).await.unwrap();
        let vault = salsa_keys::FileSecretStore::open(&state_dir).unwrap();
        let targets = ["dev-ssh".to_owned()];
        let key = salsa_keys::InstanceKey::open(&state_dir).unwrap();
        // Another node's entry, which this node hasn't taken.
        let other = tempfile::tempdir().unwrap();
        let theirs = salsa_keys::FileSecretStore::open(other.path()).unwrap();
        theirs
            .set(
                "pw",
                &targets,
                &Secret::new(b"older-value-0001".to_vec()),
                false,
                1,
            )
            .unwrap();
        let names = ["secret/pw".to_owned()];
        let entries = salsa_keys::sync::export(theirs.dir(), &key, Some(&names)).unwrap();
        state
            .db
            .run(move |s| {
                for e in &entries {
                    s.vault_entry_put(&e.name, e.sealed.as_deref(), "other", 1, false)?;
                }
                Ok(())
            })
            .await
            .unwrap();
        state
            .keys
            .put_secret(
                "pw".into(),
                targets.to_vec(),
                Secret::new(b"newer-value-0002".to_vec()),
                salsa_ipc::keys::Precondition::Absent,
            )
            .await
            .unwrap()
            .unwrap();
        let took = vault_sync_once(&state, last, &mut false).await;
        assert!(took > last);
        let bound = vault.bound_to("dev-ssh").unwrap();
        assert_eq!(bound[0].value.expose(), b"newer-value-0002");
        let rows = state.db.run(|s| s.vault_entries_since(0)).await.unwrap();
        let row = rows.iter().find(|r| r.name == "secret/pw").unwrap();
        let sealed = row.sealed.as_deref().unwrap();
        let plain = key
            .open_sealed(salsa_keys::sync::PURPOSE, "secret/pw", sealed)
            .unwrap();
        assert!(
            plain.windows(16).any(|w| w == b"newer-value-0002"),
            "the store has the older value"
        );
    }

    /// A catch-up asked the moment the node's vault sync is spawned, before its loop took a
    /// first turn (a request at the node's start, or a busy machine's late task), waits for a
    /// turn: the entry another node put in the store is here after it. On one thread, so that
    /// the loop can't have run before the ask.
    #[tokio::test(flavor = "current_thread")]
    async fn a_catch_up_before_the_sync_s_first_turn_waits_for_one() {
        use salsa_ipc::Secret;
        use salsa_keys::SecretStore as _;
        let dir = tempfile::tempdir().unwrap();
        let state_dir = dir.path().join("state");
        let config = crate::EdgeConfig {
            state_dir: state_dir.clone(),
            dev: true,
            ..crate::EdgeConfig::default()
        };
        let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
        let keys = crate::keys::in_process_at(&state_dir).await;
        let state = crate::test_state_with(config, supervisor, keys).await;
        let last = vault_start(&state).await.unwrap();
        // Another node's entry, put in the store after this node's start read it.
        let key = salsa_keys::InstanceKey::open(&state_dir).unwrap();
        let other = tempfile::tempdir().unwrap();
        let theirs = salsa_keys::FileSecretStore::open(other.path()).unwrap();
        let targets = ["dev-ssh".to_owned()];
        theirs
            .set(
                "pw",
                &targets,
                &Secret::new(b"their-value-0001".to_vec()),
                false,
                1,
            )
            .unwrap();
        let names = ["secret/pw".to_owned()];
        let entries = salsa_keys::sync::export(theirs.dir(), &key, Some(&names)).unwrap();
        state
            .db
            .run(move |s| {
                for e in &entries {
                    s.vault_entry_put(&e.name, e.sealed.as_deref(), "other", 1, false)?;
                }
                Ok(())
            })
            .await
            .unwrap();
        vault_sync(&state, last);
        state.keys.caught_up().await;
        let vault = salsa_keys::FileSecretStore::open(&state_dir).unwrap();
        let bound = vault.bound_to("dev-ssh").unwrap();
        assert_eq!(
            bound.first().map(|s| s.value.expose()),
            Some(&b"their-value-0001"[..]),
            "the catch-up didn't wait for the sync's first turn"
        );
        state.shutdown.cancel();
    }

    /// One node puts a password in the vault and hands out what opens it;
    /// a browser opens it through another node at once. The first waits for its write to reach
    /// the store, and the second reads the store when the secret isn't there yet, rather than
    /// refusing until its next poll.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_password_one_node_puts_opens_through_another_at_once() {
        use salsa_ipc::Secret;
        let dir = tempfile::tempdir().unwrap();
        let store = dir
            .path()
            .join("a/state")
            .join(salsa_control::store::DB_FILE);
        let node = |name: &'static str| {
            let state_dir = dir.path().join(name).join("state");
            let store = store.clone();
            async move {
                let mut targets = crate::config::Config::default();
                targets.store.location = Some(salsa_control::store::Location::File(store));
                targets.node.name = Some(name.to_owned());
                let config = crate::EdgeConfig {
                    state_dir: state_dir.clone(),
                    targets,
                    dev: true,
                    ..crate::EdgeConfig::default()
                };
                let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
                let keys = crate::keys::in_process_at(&state_dir).await;
                let state = crate::test_state_with(config, supervisor, keys).await;
                let last = vault_start(&state).await.unwrap();
                vault_sync(&state, last);
                state
            }
        };
        let a = node("a").await;
        // The same instance: b's keys take a's instance key, as a join gives it.
        let b_keys = dir.path().join("b/state/keys");
        std::fs::create_dir_all(&b_keys).unwrap();
        std::fs::copy(
            salsa_keys::instance::path(&dir.path().join("a/state")),
            b_keys.join(salsa_keys::instance::INSTANCE_KEY_FILE),
        )
        .unwrap();
        let b = node("b").await;
        let name = "gj-1a2b3c4d-desk";
        let secret = format!("{name}.password");
        a.keys
            .put_secret(
                secret.clone(),
                vec![name.to_owned()],
                Secret::new(b"desk-pass-0123456789".to_vec()),
                salsa_ipc::keys::Precondition::Absent,
            )
            .await
            .unwrap()
            .unwrap();
        a.keys.caught_up().await;
        let rows = a.db.run(|s| s.vault_entries_since(0)).await.unwrap();
        assert!(
            rows.iter().any(|r| r.name == format!("secret/{secret}")),
            "the store hasn't the password once a node caught up"
        );
        let target = salsa_control::inventory::Target::vnc(
            name.to_owned(),
            "10.0.0.6".into(),
            5901,
            Some(secret.clone()),
            Vec::new(),
        );
        let (_, password) = crate::keys::session_secrets(&b.keys, &target)
            .await
            .expect("the other node reads the store for a secret it misses");
        assert_eq!(password.unwrap().value.expose(), b"desk-pass-0123456789");
        a.shutdown.cancel();
        b.shutdown.cancel();
    }

    /// A secret another node wrote a moment ago is found by an agent's act, a job's sudo and an
    /// open at once, and so is one that couldn't be typed until that node changed it: a node
    /// reads the store before it says no. Names nobody wrote cost one read of the store a
    /// [`crate::keys::MISS_EVERY`], however many ask.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_another_node_just_wrote_is_found_before_a_miss_is_said() {
        use salsa_ipc::Secret;
        let dir = tempfile::tempdir().unwrap();
        let state_dir = dir.path().join("state");
        let config = crate::EdgeConfig {
            state_dir: state_dir.clone(),
            dev: true,
            ..crate::EdgeConfig::default()
        };
        let supervisor = crate::supervisor::in_process("/nonexistent".into()).await;
        let keys = crate::keys::in_process_at(&state_dir).await;
        let state = crate::test_state_with(config, supervisor, keys).await;
        let last = vault_start(&state).await.unwrap();
        vault_sync(&state, last);
        // The other node: a vault of its own under the same instance key, whose entries it puts
        // in the store as its sync does.
        let other = tempfile::tempdir().unwrap();
        let theirs = salsa_keys::FileSecretStore::open(other.path()).unwrap();
        let key = salsa_keys::InstanceKey::open(&state_dir).unwrap();
        let put = |name: &str, typeable: bool, at: i64| {
            let value = match name {
                "short" => "abc".to_owned(),
                _ => format!("value-{name}-{at:04}"),
            };
            let value = Secret::new(value.into_bytes());
            let targets = ["desk".to_owned()];
            theirs
                .set_as(name, &targets, &value, true, typeable, at)
                .unwrap();
            let names = [format!("secret/{name}")];
            let entries = salsa_keys::sync::export(theirs.dir(), &key, Some(&names)).unwrap();
            let db = state.db.clone();
            async move {
                db.run(move |s| {
                    for e in &entries {
                        s.vault_entry_put(&e.name, e.sealed.as_deref(), "other", 1, false)?;
                    }
                    Ok(())
                })
                .await
                .unwrap();
            }
        };

        put("otp", true, 1).await;
        assert_eq!(state.keys.typeable("desk", "otp").await, Ok(Ok(())));
        put("pin", true, 1).await;
        let typed = state.keys.type_secret("desk", "pin").await.unwrap();
        assert_eq!(typed.unwrap().expose(), b"value-pin-0001");
        put("sudo", false, 1).await;
        let with = state.keys.secrets_with("desk", &["sudo"]).await.unwrap();
        assert!(with.iter().any(|s| s.name == "sudo"));
        // Refused for what it was a moment ago: not typeable, then set again so that it is.
        let refused = state.keys.typeable("desk", "sudo").await.unwrap();
        assert!(refused.unwrap_err().contains("isn't typeable"));
        put("sudo", true, 2).await;
        assert_eq!(state.keys.typeable("desk", "sudo").await, Ok(Ok(())));

        // An agent's session masks by the secrets it opens with until it ends, so its open reads
        // the store first. Seen by one too short to mask, which refuses the open.
        let target = crate::lease::tests::target("desk");
        put("short", false, 1).await;
        let refused = state
            .agents
            .connect_ssh("dev", &target)
            .await
            .err()
            .unwrap();
        assert!(refused.message.contains("is shorter than"), "{refused:?}");

        // A guesser: 200 names at once, then 2 more, one after the other.
        let (turns, since) = (state.keys.turns_started(), tokio::time::Instant::now());
        let guesses = (0..200).map(|i| {
            let keys = state.keys.clone();
            tokio::spawn(async move { keys.typeable("desk", &format!("guess-{i}")).await })
        });
        for guess in guesses.collect::<Vec<_>>() {
            let said = guess.await.unwrap().unwrap().unwrap_err();
            assert!(said.starts_with(salsa_ipc::keys::NOT_BOUND), "{said}");
        }
        for i in 0..2 {
            let said = state.keys.typeable("desk", &format!("more-{i}")).await;
            assert!(said.unwrap().is_err());
        }
        // Those asked for, and the sync's own: one each poll at most, and one for the bell.
        let turns = state.keys.turns_started() - turns;
        let most = 2 * (since.elapsed().as_secs() + 2);
        assert!(turns <= most, "{turns} turns, {most} at most");
        state.shutdown.cancel();
    }

    #[test]
    fn a_skewed_clock_says_which_way_and_how_far() {
        let ahead = skew_message(7_200);
        assert!(ahead.contains("7.2 s ahead of the store's"), "{ahead}");
        assert!(skew_message(-6_000).contains("6.0 s behind the store's"));
    }
}
