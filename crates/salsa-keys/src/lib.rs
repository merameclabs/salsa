//! `salsa keys`: the keys compartment's v0. It alone holds Salsa's SSH user
//! CA. The edge, the dialer, the supervisor and the adapters never read the CA's key: the edge asks
//! this process for certificates over a socketpair, and it builds every one from one template
//! ([`template`]).
//!
//! The supervisor starts it first, as `salsa keys --parent P --state-dir DIR`, with fd 3 its end
//! of the channel (the edge's fd 5). At start, in order:
//! 1. it dies with the supervisor, and holds only fd 3 ([`salsa_ipc::inherit`]);
//! 2. it opens the store ([`store::FileKeyStore`]), creating the CA when it is missing;
//! 3. it opens the vault ([`vault::FileSecretStore`]), creating `keys/vault/`, and reads
//!    every secret once: a file the vault refuses stops it, as a bad CA file does;
//! 4. it opens the recording key ([`recording::RecordingKey`]), creating
//!    `keys/recording.key` when it is missing: a bad key file stops it too;
//! 5. it opens the anchor key ([`anchor::AnchorKey`]), creating `keys/anchor.key` when it
//!    is missing: a bad key file stops it too; and the instance key ([`instance::InstanceKey`]),
//!    creating `keys/instance.key` when it is missing (a joined node's was written
//!    at its join), which seals the vault's files for the other nodes ([`sync`]); and the node key
//!    ([`node::NodeKey`]), creating `keys/node.key` when it is missing (each
//!    node's own: a join token never carries it), which signs the node's hellos;
//! 6. it applies its sandbox ([`sandbox`]), which may read only beneath `keys/vault/`, and logs
//!    `sandbox applied process=keys`;
//! 7. it logs `keys ready`, with the CA's fingerprint, whether it made the CA, how many secrets
//!    the vault holds, the recording key's id, the anchor key's id, the instance key's id, the node
//!    key's id, and Landlock's state;
//! 8. it serves the channel ([`service::serve`]) until the edge closes it, then exits 0.
//!
//! A failure before step 8 prints `salsa keys: MESSAGE` and exits 1, and so does an IPC error.
//!
//! It links no network, TLS, SSH protocol, terminal, TOML or SQLite crate (`keys.deps`).

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

pub mod anchor;
pub mod client_build;
pub mod instance;
pub mod join;
mod keyfile;
pub mod node;
pub mod push;
pub mod recording;
pub mod sandbox;
pub mod service;
pub mod store;
pub mod sync;
pub mod template;
pub mod vault;

pub use anchor::AnchorKey;
pub use instance::InstanceKey;
pub use node::NodeKey;
pub use recording::RecordingKey;
pub use service::serve;
pub use store::{FileKeyStore, KeyStore};
pub use vault::{FileSecretStore, SecretStore};

/// The channel to the edge.
const CHANNEL_FD: i32 = 3;

/// `salsa keys`'s arguments.
#[derive(Debug, Clone)]
pub struct Options {
    /// The supervisor's pid.
    pub parent: u32,
    /// salsa serve's state directory: the CA is in its `keys/`.
    pub state_dir: PathBuf,
    /// The directory of the Salsa client's builds that came with this salsa, which it signs.
    pub shipped_clients: Option<PathBuf>,
}

/// A keys service in this process, for an edge that runs in-process as tests run it: the CA, the
/// vault, the recording key and the anchor key in `state_dir`'s `keys/`, served on a new socket pair in a task of
/// its own. Returns the edge's end.
pub fn in_process(state_dir: &std::path::Path) -> Result<salsa_ipc::IpcSocket, String> {
    let (store, _) = FileKeyStore::open(state_dir)?;
    let (instance, _) = InstanceKey::open_or_create(state_dir)?;
    let vault = FileSecretStore::open(state_dir)?.with_instance(Arc::new(instance));
    let (recording, _) = RecordingKey::open_or_create(state_dir)?;
    let (anchor, _) = AnchorKey::open_or_create(state_dir)?;
    let (node, _) = NodeKey::open_or_create(state_dir)?;
    let (edge, ours) = salsa_ipc::IpcSocket::pair().map_err(|e| e.to_string())?;
    let ours = salsa_ipc::IpcSocket::from_owned(ours).map_err(|e| e.to_string())?;
    tokio::spawn(async move {
        let served = serve(
            ours,
            Arc::new(store),
            Arc::new(vault),
            Arc::new(recording),
            Arc::new(anchor),
            Arc::new(node),
        );
        if let Err(e) = served.await {
            tracing::warn!("the in-process keys service: {e}");
        }
    });
    Ok(edge)
}

/// Runs the keys process. `init_logging` sets up logging, once fd 3 is claimed.
pub fn main(options: Options, init_logging: impl FnOnce()) -> ExitCode {
    use salsa_ipc::inherit;
    let failed = |message: String| {
        eprintln!("salsa keys: {message}");
        ExitCode::FAILURE
    };
    if let Err(e) = inherit::start(options.parent, &[CHANNEL_FD]) {
        return failed(e);
    }
    let channel = match inherit::claim(&[CHANNEL_FD]) {
        Ok(mut fds) => fds.remove(0),
        Err(e) => return failed(format!("taking the inherited fd: {e}")),
    };
    init_logging();
    let (store, created) = match FileKeyStore::open(&options.state_dir) {
        Ok(opened) => opened,
        Err(e) => return failed(e),
    };
    let vault = match FileSecretStore::open(&options.state_dir) {
        Ok(vault) => vault,
        Err(e) => return failed(e),
    };
    let secrets = match vault.list() {
        Ok(listed) => listed.len(),
        Err(e) => return failed(e),
    };
    let recording = match RecordingKey::open_or_create(&options.state_dir) {
        Ok((key, _)) => key,
        Err(e) => return failed(e),
    };
    let anchor = match AnchorKey::open_or_create(&options.state_dir) {
        Ok((key, _)) => key,
        Err(e) => return failed(e),
    };
    let instance = match InstanceKey::open_or_create(&options.state_dir) {
        Ok((key, _)) => Arc::new(key),
        Err(e) => return failed(e),
    };
    let node = match NodeKey::open_or_create(&options.state_dir) {
        Ok((key, _)) => key,
        Err(e) => return failed(e),
    };
    let instance_id = instance.id().to_owned();
    let builds = options
        .shipped_clients
        .as_deref()
        .map(client_build::shipped);
    let vault = vault
        .with_instance(instance)
        .with_builds(builds.unwrap_or_default());
    // Before the sandbox: the runtime opens nothing on the filesystem, but it is the process's
    // last setup.
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => return failed(format!("starting the runtime: {e}")),
    };
    let applied = match sandbox::profile(&options.state_dir).and_then(|p| p.apply()) {
        Ok(applied) => applied,
        Err(e) => {
            tracing::error!("the sandbox: {e}");
            return failed(format!("the sandbox: {e}"));
        }
    };
    applied.log(None);
    let ssh_user_ca = store.fingerprint();
    let recording_kek = recording.kek().to_owned();
    let anchor_kid = anchor.kid().to_owned();
    let node_kid = node.kid().to_owned();
    if applied.landlock_full {
        tracing::info!(
            %ssh_user_ca,
            created,
            secrets,
            %recording_kek,
            %anchor_kid,
            instance = %instance_id,
            node = %node_kid,
            landlock = "full",
            "keys ready"
        );
    } else {
        tracing::warn!(
            %ssh_user_ca,
            created,
            secrets,
            %recording_kek,
            %anchor_kid,
            instance = %instance_id,
            node = %node_kid,
            landlock = "partial",
            landlock_abi = applied.landlock_abi,
            "keys ready"
        );
    }
    let served = runtime.block_on(async move {
        let socket = salsa_ipc::IpcSocket::from_owned(channel)?;
        serve(
            socket,
            Arc::new(store),
            Arc::new(vault),
            Arc::new(recording),
            Arc::new(anchor),
            Arc::new(node),
        )
        .await
    });
    match served {
        Ok(()) => {
            tracing::debug!("the edge closed the keys channel");
            ExitCode::SUCCESS
        }
        Err(e) => {
            tracing::error!("the keys channel: {e}");
            ExitCode::FAILURE
        }
    }
}
