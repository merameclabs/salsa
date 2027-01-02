//! The Salsa edge: the HTTPS and WSS front door. It serves the web client, answers health checks,
//! lists targets and runs SWP connections. It holds no target credentials and parses only SWP:
//! each session's adapter process does the rest (`session`). It runs as `salsa edge`, a child of
//! the supervisor (`salsa serve`), which starts every adapter for it (`supervisor`). It asks the
//! keys process for each session's certificates (`keys`, `certs`), and never holds a private key.
//! It anchors recordings and the audit log every 5 s (`anchor`).

use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use salsa_control::store::Store;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

pub(crate) mod access;
#[cfg(test)]
mod acme_tests;
pub(crate) mod admin_api;
pub(crate) mod admin_clients_api;
pub(crate) mod admin_field_templates;
pub(crate) mod admin_secrets;
pub(crate) mod agent;
pub(crate) mod agents_api;
pub(crate) mod api;
pub(crate) mod app_api;
pub(crate) mod approvals;
#[cfg(test)]
mod approve_tests;
pub(crate) mod audit_api;
pub(crate) mod auth;
#[cfg(test)]
mod binding_tests;
#[cfg(test)]
mod budget_tests;
pub(crate) mod calls;
pub(crate) mod changes;
pub(crate) mod chat;
pub(crate) mod chat_api;
#[cfg(test)]
mod clean_start_tests;
pub(crate) mod client_keys_api;
mod client_updates;
pub mod cluster;
#[cfg(test)]
mod config_tests;
pub(crate) mod consent_api;
pub(crate) mod container;
pub(crate) mod desktop;
#[cfg(test)]
mod desktop_mcp_tests;
mod disk;
pub(crate) mod duty;
pub(crate) mod embed;
#[cfg(test)]
mod embed_tests;
#[cfg(test)]
mod ephemeral_tests;
pub(crate) mod field_templates;
pub(crate) mod files;
pub(crate) mod files_via;
pub(crate) mod first_run;
#[cfg(test)]
mod grace_tests;
pub(crate) mod groups_api;
pub(crate) mod guacamole_json;
#[cfg(test)]
mod hand_over_tests;
pub(crate) mod host_fetch;
pub mod http;
#[cfg(test)]
mod http2_tests;
pub(crate) mod hub;
pub(crate) mod invites_api;
pub(crate) mod kills;
pub(crate) mod kills_api;
#[cfg(test)]
mod kills_tests;
pub(crate) mod lease;
pub(crate) mod limits;
#[cfg(test)]
mod link_trip_tests;
pub(crate) mod live_api;
#[cfg(test)]
mod live_tests;
pub(crate) mod mail;
pub(crate) mod mail_api;
pub(crate) mod marks;
#[cfg(test)]
mod marks_tests;
pub mod mcp;
pub(crate) mod me_agents_api;
pub(crate) mod me_approvals_api;
mod node;
pub(crate) mod notices;
pub(crate) mod notify;
pub mod oauth;
pub(crate) mod operations_api;
pub(crate) mod passkeys;
pub(crate) mod passkeys_api;
pub(crate) mod placement;
pub(crate) mod policy;
pub(crate) mod policy_api;
#[cfg(test)]
mod policy_tests;
pub(crate) mod pre_auth;
pub(crate) mod prefs_api;
pub(crate) mod principals_api;
pub(crate) mod providers_api;
pub(crate) mod push;
pub(crate) mod push_api;
pub(crate) mod quic;
pub(crate) mod recording;
pub(crate) mod recordings_api;
pub(crate) mod records;
pub(crate) mod relay;
#[cfg(test)]
mod relay_tests;
pub mod runner;
pub(crate) mod runs;
pub(crate) mod runs_api;
pub(crate) mod salsa_client;
pub mod sandbox;
pub(crate) mod sandboxes;
#[cfg(test)]
mod secret_type_tests;
#[cfg(test)]
mod session_tests;
pub(crate) mod settings_api;
pub(crate) mod settle;
pub(crate) mod skills_api;
pub(crate) mod skills_draft;
pub(crate) mod speech_api;
pub(crate) mod step_up;
pub mod swp;
pub(crate) mod target_test;
pub(crate) mod teams;
pub(crate) mod telemetry;
pub(crate) mod tickets;
pub mod tls;
pub(crate) mod trajectory;
#[cfg(test)]
mod transport_tests;
pub(crate) mod users_api;
pub(crate) mod video;
mod visible;
pub(crate) mod watch;
#[cfg(test)]
mod watch_acts_tests;
pub(crate) mod web_pack;
pub(crate) mod wss;
#[cfg(test)]
mod wss_tests;
pub(crate) mod xwindow;
pub(crate) mod xwindow_over;

pub use admin_api::NOT_AN_ADMIN;
pub use anchor::{anchor_log_path, witnesses_path};
pub use keys::Keys;
pub use quic::WebTransport;
pub use recording::{ANCHOR_KEY_HEADER, spool_dir};
pub use relay::{hello_back, hello_json, link_tls};
pub use salsa_config::config;
pub(crate) use salsa_config::{outage, resync};
pub use salsa_dialer as dialer;
// The modules of the crates below this one, under the names they have here.
#[cfg(test)]
pub(crate) use salsa_ledger::testlog;
pub use salsa_ledger::{acme, clipboard, flight, keys, s3, storage};
pub(crate) use salsa_ledger::{anchor, audit, db, dlp, events, kept, siem, webhooks, witness};
pub(crate) use salsa_session::{
    audio, budget, certs, degraded, dgram, display, epochs, hub_alive, hub_floor, pack, primary,
};
pub use salsa_session::{session, supervisor};
pub use supervisor::Supervisor;
pub use video::audit_push;

/// How long a client may take to send a request's headers.
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
/// How often the edge rotates the ticket and access keys when they are due, and forgets expired
/// `jti`s, assertions and proofs.
const TICKET_TIDY: Duration = Duration::from_secs(10);
/// How long shutdown waits for connections to close, agent desktops' hubs to end (each clears its
/// target of a lease holder's text first), every recorded session's adapter to exit and its row to
/// be written (a person's stopped by `hub::stop_people`), and the audit queue to be written,
/// from SIGTERM. `salsa serve` must exit within 2 s: `salsa_supervisor::STOP_BUDGET` says how the
/// limits inside it nest. It is longer than an adapter's recorder takes for its final segment
/// (1 s, and 0.2 s for the adapter), so that a session's close is audited after it.
pub const SHUTDOWN_GRACE: Duration = Duration::from_millis(1400);

pub(crate) use salsa_ipc::random_id;

/// A web client's files, `(path, bytes)`, sorted by path: `salsa_web::FILES` in the binary.
#[derive(Clone, Copy, Default)]
pub struct WebFiles(pub &'static [(&'static str, &'static [u8])]);

impl WebFiles {
    /// The file at exactly `path`, if the table holds it. There are no path joins: nothing else
    /// is reachable.
    pub fn get(&self, path: &str) -> Option<&'static [u8]> {
        self.0
            .binary_search_by(|(p, _)| (*p).cmp(path))
            .ok()
            .map(|i| self.0[i].1)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Its count and size, never its bytes.
impl std::fmt::Debug for WebFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let bytes: usize = self.0.iter().map(|(_, b)| b.len()).sum();
        write!(f, "WebFiles({} files, {bytes} bytes)", self.0.len())
    }
}

/// The edge's settings.
#[derive(Debug, Clone)]
pub struct EdgeConfig {
    pub listen: SocketAddr,
    /// The state directory: the store, `spool/`, `video/`, `anchors/` and `tls/` (the dev
    /// certificate).
    pub state_dir: PathBuf,
    /// The web client built into the binary (`salsa_web::FILES` in `salsa edge`): `(path,
    /// bytes)`, sorted by path. `/app/` and its deep links serve its `app/index.html`, and
    /// `/app/assets/P` its `app/assets/P`, by an exact lookup; `/` sends the
    /// browser to the app. Empty in a build without the web client.
    pub web_files: WebFiles,
    /// `--web-root`: a Vite build (`app/index.html` and `app/assets/`) served from disk instead of
    /// [`Self::web_files`], for developing the web client.
    pub web_root: Option<PathBuf>,
    /// How long after the WebSocket upgrade the client's `Hello` must arrive.
    pub first_frame_timeout: Duration,
    /// The interval at which the server sends `Ping`.
    pub heartbeat: Duration,
    /// Reported in `Welcome.server_version`.
    pub server_version: String,
    /// The commit this binary was built from (`SALSA_COMMIT` when it was built), served at
    /// `/version` with [`Self::server_version`]. None in a build that wasn't given one.
    pub commit: Option<String>,
    /// The `--config` file, every table of it. In `--dev`, its targets provision the inventory.
    pub targets: config::Config,
    /// The URL browsers use (`--public-url`): login mode only.
    pub public_url: Option<String>,
    /// How long a session with no connected viewers lives (`--session-linger`).
    pub session_linger: Duration,
    /// How long a person who took an agent's session over may send it no input before it goes
    /// back to the agent (`--lease-idle`, watching in depth); zero never.
    pub lease_idle: Duration,
    /// Development mode: no sign-in (the browser is the dev user), and the dev endpoints
    /// (`/api/dev/…`). Without it, login mode.
    pub dev: bool,
    /// Whether the edge serves WebTransport on the UDP socket of its port's number
    /// (`--webtransport`). Off unless asked for.
    pub webtransport: WebTransport,
    /// `--restarted`: the supervisor started this edge in a dead one's place, and offers it the
    /// sessions that one kept before it is ready (edge-restart survival, `hub::kept`).
    pub restarted: bool,
    /// `--container`: plain HTTP on a listener beyond loopback, served to the
    /// container's host alone ([`container::HostPeers`]).
    pub container: bool,
    /// `--acme`: the certificate for the public URL's name comes from this
    /// ACME server, in place of `[tls]`'s files.
    pub acme: Option<acme::Settings>,
}

impl Default for EdgeConfig {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([127, 0, 0, 1], 8443)),
            state_dir: PathBuf::from("salsa-state"),
            web_files: WebFiles::default(),
            web_root: None,
            first_frame_timeout: Duration::from_secs(5),
            heartbeat: Duration::from_secs(1),
            server_version: env!("CARGO_PKG_VERSION").to_owned(),
            commit: None,
            targets: config::Config::default(),
            public_url: None,
            session_linger: Duration::from_secs(60),
            lease_idle: DEFAULT_LEASE_IDLE,
            dev: false,
            webtransport: WebTransport::Off,
            restarted: false,
            container: false,
            acme: None,
        }
    }
}

/// `--lease-idle`'s default: ten minutes with none of the holder's input.
pub const DEFAULT_LEASE_IDLE: Duration = Duration::from_secs(600);

/// State shared by every request handler and connection.
#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) config: Arc<EdgeConfig>,
    /// Cancelled when the server starts shutting down.
    pub(crate) shutdown: CancellationToken,
    /// Cancelled when the HTTP connections are asked to finish what they carry and close: at a
    /// shutdown, and at a hand-over to another edge. A long-poll then answers at once with what
    /// there is, so that its client asks again, of the edge that serves next.
    pub(crate) finishing: CancellationToken,
    /// Tracks open HTTP and SWP connections, so shutdown can wait for them to close.
    pub(crate) tracker: TaskTracker,
    /// The SWP connections alone, from their first frame to their close: a hand-over waits for
    /// each to have told its viewer to move.
    pub(crate) swp: TaskTracker,
    /// Cancelled once a hand-over to another edge has stopped taking connections: each SWP
    /// connection then tells its viewer to move (`MOVED`).
    pub(crate) moving: CancellationToken,
    /// Running sessions, which outlive their connections.
    pub(crate) sessions: hub::Registry,
    /// Agent sessions (`/api/v1`).
    pub(crate) agents: Arc<agent::Agents>,
    /// The open SWP connections a person's sign-in launched, which a sign-out or its expiry
    /// detaches (`access::sweep_logins`).
    pub(crate) logins: Arc<access::Logins>,
    /// What the access sweep has read of the running sessions' access (`access::sweep_once`).
    pub(crate) swept: Arc<std::sync::Mutex<access::Swept>>,
    /// The access keys, and the assertions and proofs seen.
    pub(crate) oauth: Arc<salsa_control::oauth::Oauth>,
    /// `--dev`'s dev principal's public key, once its files are written; `None` in login mode,
    /// where the store's service principals are the only ones.
    pub(crate) dev_principal: Option<salsa_control::ticket::Jwk>,
    /// Starts and kills adapters.
    pub(crate) supervisor: Supervisor,
    /// Signs sessions' certificates.
    pub(crate) keys: Keys,
    /// The store: the inventory, and in login mode users and sessions.
    pub(crate) db: db::Db,
    /// The anchor log: what playback checks recordings against.
    pub(crate) anchors: Arc<anchor::Anchors>,
    /// Where anchors go off the node.
    pub(crate) witnesses: Arc<witness::Witnesses>,
    /// Where the audit log goes off the node, to a SIEM; `None` without `[siem]`.
    pub(crate) siem: Option<Arc<siem::Siem>>,
    /// Where each principal's own program is told of its runs (`[[webhook]]`).
    pub(crate) webhooks: Vec<Arc<webhooks::Webhook>>,
    /// Where the metrics go; `None` without `[telemetry]`.
    pub(crate) telemetry: Option<Arc<telemetry::Exporter>>,
    /// Where the recordings go off the node; `None` without `[storage]`.
    pub(crate) storage: Option<Arc<storage::Uploader>>,
    /// Sessions opened and closed, and recordings played, on their way to the audit log.
    pub(crate) audit: Arc<audit::Audit>,
    /// What an embedder's backend follows: sessions, confirmations and
    /// runs' states, by owner.
    pub(crate) events: Arc<events::Events>,
    /// Login mode's settings and OIDC provider; `None` in `--dev`.
    pub(crate) login: Option<Arc<auth::Login>>,
    /// Login mode's MCP authorization server; `None` in `--dev`.
    pub(crate) authz: Option<Arc<oauth::server::Server>>,
    /// This edge's id, ticket signing keys and spent tickets.
    pub(crate) tickets: Arc<salsa_control::ticket::Tickets>,
    /// Launch codes waiting to be redeemed for tickets.
    pub(crate) launches: Arc<salsa_control::ticket::Launches>,
    /// Playback grants: a recording read from another origin.
    pub(crate) grants: Arc<embed::playback::Grants>,
    /// File grants (embed-terminal-files): an embed terminal's files moved from another origin.
    pub(crate) file_grants: Arc<embed::playback::Grants<embed::files::FileGrant>>,
    /// The agent policy the edge last parsed.
    pub(crate) policies: Arc<policy::Policies>,
    /// Held agent calls waiting for their user's confirmation.
    pub(crate) approvals: Arc<approvals::Approvals>,
    /// Whose approvals, runs and agent sessions changed here, for their Inbox's poll.
    pub(crate) changes: Arc<changes::Changes>,
    /// Seals `requestState`, and what the edge holds in the store, under the edge's
    /// sealing key: the instance's, from the keys process, the same on every node.
    pub(crate) sealer: Arc<mcp::state::Sealer>,
    /// The kills in force, and the kill lane.
    pub(crate) kills: Arc<kills::Kills>,
    /// The outage model: what the age of the node's view of the kill log lets it do.
    pub(crate) node: Arc<node::Node>,
    /// This node of the instance: its name, machine, address and store.
    pub(crate) identity: Arc<cluster::Identity>,
    /// The state directory's vault lock, opened before the sandbox: the vault's sync holds it
    /// ([`cluster::vault_sync`]).
    pub(crate) vault_lock: salsa_control::instance::VaultLock,
    /// Whether an admin removed this node, and the hellos it took.
    pub(crate) trust: Arc<cluster::Trust>,
    /// The links to the other nodes, for the sessions they hold.
    pub(crate) relay: Arc<relay::Relay>,
    /// Each agent's calls bucket and budgets.
    pub(crate) limits: Arc<limits::Limits>,
    /// The connections not yet authenticated, by address, and what was refused (pre-auth
    /// hardening).
    pub(crate) pre_auth: Arc<pre_auth::PreAuth>,
    /// The wrong file link codes lately.
    pub(crate) link_guesses: Arc<files::link::Guesses>,
    /// The frame budget: desktops' places and their rungs.
    pub(crate) budget: Arc<budget::Ledger>,
    /// The certificate QUIC serves, whose hash ticket responses offer; `None` when
    /// WebTransport is off.
    pub(crate) webtransport: Option<Arc<quic::Certificates>>,
    /// The URL browsers use: login mode's public URL, or `--dev`'s listening URL once it is bound.
    public: Arc<std::sync::OnceLock<String>>,
    /// The `Content-Security-Policy` of every page ([`http::csp`]): [`http::CSP`], whose
    /// `connect-src` names the cluster's nodes' own URLs too, as the beat last
    /// read them from the store.
    pub(crate) csp: Arc<std::sync::RwLock<axum::http::HeaderValue>>,
    /// The built-in web client's files as zstd, compressed as the edge starts ([`web_pack`]).
    pub(crate) web_packed: Arc<web_pack::Packed>,
    /// The MCP Apps live view's HTML, read as the edge starts; `None` in a
    /// build without it.
    pub(crate) live_view: Option<Arc<str>>,
    /// Agent runs (Agents in the app), and the egress their providers are dialed through.
    pub(crate) runs: Arc<runs::Runs>,
    /// The Teams bot's link codes, token and keys.
    pub(crate) teams: Arc<teams::Teams>,
    /// Slack's and Discord's link codes, and Discord's command.
    pub(crate) chats: Arc<chat::Chats>,
    /// The Salsa clients connected, and their streams on the way.
    pub(crate) salsa_clients: Arc<salsa_client::Clients>,
    /// The certificate the edge serves, once it is loaded: its SHA-256 is what a Salsa client
    /// pins, and a renewal replaces it while serving. Unset on plain HTTP.
    pub(crate) serving_cert: Arc<std::sync::OnceLock<Arc<tls::Served>>>,
    /// `--acme`'s client, once the edge serves: the certificate it gets is what the admin's
    /// Operations page shows in place of [`AppState::serving_cert`]'s.
    pub(crate) acme: Arc<std::sync::OnceLock<Arc<acme::Acme>>>,
    /// When the state directory's disk is full, at its pace ([`disk::watch`]).
    pub(crate) disk: Arc<disk::Forecast>,
}

/// The address a request came from: its connection's peer, which [`serve_http`] gives each
/// request as an extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Peer(pub(crate) SocketAddr);

impl Peer {
    /// A request a test made with no connection.
    pub(crate) const UNKNOWN: Self = Self(SocketAddr::new(
        std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
        0,
    ));

    /// The address the request being served came from, as an audit entry names it:
    /// the connection's peer's IP, which [`serve_http`] sets for
    /// each request's whole handling; `unknown` for a request a test made with no connection.
    pub(crate) fn address() -> String {
        PEER.try_with(|p| p.0.ip().to_string())
            .unwrap_or_else(|_| "unknown".to_owned())
    }

    /// The address the request being served came from, with its port: `None` for a request a
    /// test made with no connection.
    pub(crate) fn current() -> Option<SocketAddr> {
        PEER.try_with(|p| p.0).ok()
    }
}

tokio::task_local! {
    /// The peer of the request being served: [`Peer::address`]'s.
    pub(crate) static PEER: Peer;
}

/// What the edge opens and makes on the filesystem as it starts, before its sandbox:
/// the store, `spool/`, `anchors/` and each witness, and login mode's settings.
pub(crate) struct Files {
    config: Arc<EdgeConfig>,
    db: db::Db,
    anchors: Arc<anchor::Anchors>,
    witnesses: Arc<witness::Witnesses>,
    /// `[siem]`'s exporter, if the config names a SIEM.
    siem: Option<Arc<siem::Siem>>,
    /// `[[webhook]]`s' senders.
    webhooks: Vec<Arc<webhooks::Webhook>>,
    /// `[telemetry]`'s exporter, if the config names a collector.
    telemetry: Option<Arc<telemetry::Exporter>>,
    /// `[storage]`'s uploader, if the config names a bucket.
    storage: Option<Arc<storage::Uploader>>,
    /// `[dlp]`'s webhook, if the config names one.
    dlp: Option<Arc<dlp::Webhook>>,
    login: Option<Arc<auth::Login>>,
    /// This node: its name, its machine, and its store's file.
    identity: Arc<cluster::Identity>,
    vault_lock: salsa_control::instance::VaultLock,
    /// The node's QUIC keys, when the edge serves WebTransport.
    quic: Option<quic::QuicKeys>,
}

impl Files {
    /// Opens the store, creating `salsa.db`, and reads it once, so that its `-wal` and `-shm`
    /// exist and stay while the edge keeps a connection open; opens `vault.lock`; makes `spool/`,
    /// `video/` and `anchors/`, and each file witness's file (0600) that is missing; reads the
    /// node's QUIC secret, made first if missing, when it serves WebTransport; sets up each
    /// witness, and takes up the node's files ([`take_up`]) unless started in another edge's
    /// place. Without `dev`, sets up login mode, which needs a public URL, and `[oidc]` when
    /// people sign in through an identity provider.
    fn open(config: Arc<EdgeConfig>) -> Result<Self> {
        let identity = Arc::new(cluster::prepare(
            &config.state_dir,
            config.listen,
            config.targets.store.location.as_ref(),
            &config.targets.node,
        )?);
        let db = db::Db::open(
            identity.store.clone(),
            identity.name.clone(),
            config.targets.store.connections,
        )?;
        let vault_lock = salsa_control::instance::VaultLock::open(&config.state_dir)?;
        recording::prepare_spool(&config.state_dir)?;
        video::prepare(&config.state_dir)?;
        let anchors = anchor::Anchors::new(&config.state_dir)?;
        for path in sandbox::file_witnesses(&config.targets) {
            witness::create_file(&path);
        }
        let witnesses = witness::Witnesses::new(
            &config.targets.witnesses,
            anchors.clone(),
            &config.server_version,
        )?;
        let siem = config
            .targets
            .siem
            .as_ref()
            .map(|s| {
                siem::Siem::new(
                    s,
                    &config.state_dir,
                    &config.server_version,
                    &identity.name,
                    config.targets.node.lost_after(),
                )
            })
            .transpose()?;
        let telemetry = config
            .targets
            .telemetry
            .as_ref()
            .map(|t| telemetry::Exporter::open(t, &config.server_version, &identity.name))
            .transpose()?;
        let storage = config
            .targets
            .storage
            .as_ref()
            .map(|s| {
                storage::Uploader::new(
                    s,
                    &config.state_dir,
                    &config.server_version,
                    storage::Cadence::default(),
                )
            })
            .transpose()?;
        let webhooks = config
            .targets
            .webhooks
            .iter()
            .map(|w| {
                let lease = config.targets.node.lost_after();
                webhooks::Webhook::open(w, &config.server_version, lease)
            })
            .collect::<Result<Vec<_>>>()?;
        let dlp = config
            .targets
            .dlp
            .as_ref()
            .map(|d| dlp::Webhook::open(d, &config.server_version))
            .transpose()?;
        flight::prepare(&config.state_dir).context("making the flight records' directory")?;
        let login = if config.dev {
            None
        } else {
            let public_url = config
                .public_url
                .as_deref()
                .context("login mode needs a public URL (--public-url)")?;
            let login = auth::Login::new(
                public_url,
                config.targets.oidc.as_ref().map(|oidc| oidc.0.clone()),
                config.targets.session_ttl_s,
                &config.server_version,
            )?
            .on(Arc::new(db.clone()));
            // Salsa's own origin takes no embed ticket, so it can't be listed.
            if let Some(own) = config.targets.embed.as_ref().and_then(|e| {
                e.origins
                    .iter()
                    .find(|o| o.eq_ignore_ascii_case(&login.public_url))
            }) {
                anyhow::bail!(
                    "[embed] origins: {own:?} is Salsa's own public origin; list only the origins \
                     of the sites that embed it"
                );
            }
            Some(Arc::new(login))
        };
        let quic = match config.webtransport {
            WebTransport::Off => None,
            WebTransport::On | WebTransport::Blackhole => {
                Some(quic::QuicKeys::load_or_create(&config.state_dir)?)
            }
        };
        // One started in another's place takes them up once that one has gone (Edge::start).
        if !config.restarted {
            take_up(
                &config.state_dir,
                &anchors,
                &witnesses,
                siem.as_deref(),
                storage.as_deref(),
            )?;
        }
        Ok(Self {
            config,
            db,
            anchors,
            witnesses,
            siem,
            webhooks,
            telemetry,
            storage,
            dlp,
            login,
            identity,
            vault_lock,
            quic,
        })
    }
}

/// Takes up the node's own files, which one edge at a time writes: removes what a server stopped
/// left half made in `spool/` and `video/`, reads the anchor log, finds each witness's cursor, and
/// reads the SIEM's and the upload's state. An edge does so before it serves; one started in
/// another's place (`--restarted`) once its adoptions are offered, when that one has gone. At a
/// planned hand-over the serving edge anchors, delivers and exports until it exits, and an anchor
/// log read before would be forked by the next anchor.
fn take_up(
    state_dir: &Path,
    anchors: &anchor::Anchors,
    witnesses: &witness::Witnesses,
    siem: Option<&siem::Siem>,
    storage: Option<&storage::Uploader>,
) -> Result<()> {
    recording::sweep_spool(&recording::spool_dir(state_dir))?;
    video::sweep(state_dir)?;
    anchors.load()?;
    witnesses.resume()?;
    if let Some(siem) = siem {
        siem.resume()?;
    }
    if let Some(storage) = storage {
        storage.resume();
    }
    Ok(())
}

impl AppState {
    /// The URL browsers use: login mode's `--public-url`, or in
    /// `--dev` the startup line's `url`.
    pub(crate) fn public_url(&self) -> &str {
        match &self.login {
            Some(login) => &login.public_url,
            None => self.public.get().map_or("", String::as_str),
        }
    }

    /// Whether login mode serves plain HTTP (`--public-url http://localhost…`, a loopback
    /// listener alone).
    pub(crate) fn plain_http(&self) -> bool {
        self.login.as_ref().is_some_and(|login| login.plain_http)
    }

    /// The scheme the browser's pages are served on: `http` on plain HTTP, else `https`.
    pub(crate) fn http_scheme(&self) -> &'static str {
        if self.plain_http() { "http" } else { "https" }
    }

    /// What each session's files are given.
    pub(crate) fn files_setup(&self) -> files::session::Setup {
        files::session::Setup {
            audit: self.audit.clone(),
            db: self.db.clone(),
            shutdown: self.shutdown.clone(),
            tracker: self.tracker.clone(),
            limits: self.config.targets.files,
        }
    }

    /// The scheme of the WebSocket URLs browsers are given: `ws` on plain HTTP, else `wss`.
    pub(crate) fn ws_scheme(&self) -> &'static str {
        if self.plain_http() { "ws" } else { "wss" }
    }

    /// Opens the store in the state directory; without `dev`, sets up login mode, which needs
    /// a public URL. Login mode's CIMD fetches go through `egress`:
    /// the dialer's, or a test's. Without one, a CIMD client is refused as
    /// unreachable.
    #[cfg(test)]
    pub(crate) fn new(
        config: Arc<EdgeConfig>,
        supervisor: Supervisor,
        keys: Keys,
        egress: Option<Arc<dyn oauth::cimd::Egress>>,
    ) -> Result<Self> {
        Self::with_clock(
            config,
            supervisor,
            keys,
            Arc::new(salsa_control::oidc::SystemClock),
            egress,
        )
    }

    /// [`AppState::new`], with tickets, launch codes and the authorization server on `clock`.
    #[cfg(test)]
    pub(crate) fn with_clock(
        config: Arc<EdgeConfig>,
        supervisor: Supervisor,
        keys: Keys,
        clock: Arc<dyn salsa_control::oidc::Clock>,
        egress: Option<Arc<dyn oauth::cimd::Egress>>,
    ) -> Result<Self> {
        let files = Files::open(config)?;
        Self::from_files(files, supervisor, keys, clock, egress)
    }

    /// [`AppState::with_clock`], once its files are open.
    fn from_files(
        files: Files,
        supervisor: Supervisor,
        keys: Keys,
        clock: Arc<dyn salsa_control::oidc::Clock>,
        egress: Option<Arc<dyn oauth::cimd::Egress>>,
    ) -> Result<Self> {
        let Files {
            config,
            db,
            anchors,
            witnesses,
            siem,
            webhooks,
            telemetry,
            storage,
            dlp,
            login,
            identity,
            vault_lock,
            quic,
        } = files;
        // What one node begins and another finishes is the store's.
        let shared: Arc<dyn salsa_control::shared::Shared> = Arc::new(db.clone());
        let tickets = Arc::new(salsa_control::ticket::Tickets::on(
            shared.clone(),
            clock.clone(),
            config.dev,
        ));
        // In memory only, on the tickets' clock, with the node's keys.
        let webtransport = quic
            .map(|keys| quic::Certificates::new(clock.clone(), keys))
            .transpose()?;
        tracing::info!(edge = tickets.edge(), "tickets ready");
        let oauth = Arc::new(salsa_control::oauth::Oauth::on(
            shared.clone(),
            clock.clone(),
            tickets.edge(),
            config.dev,
        ));
        let runs = Arc::new(runs::Runs::new(egress.clone(), runs::Spawner::Supervisor));
        let relay = Arc::new(relay::Relay::new(egress.clone())?);
        let authz = match &login {
            None => None,
            Some(login) => {
                let fetcher = egress
                    .map(|egress| {
                        oauth::cimd::Fetcher::new(
                            egress,
                            &config.targets.oauth.extra_roots,
                            &config.server_version,
                        )
                    })
                    .transpose()?;
                Some(Arc::new(oauth::server::Server::new(
                    &login.public_url,
                    config.targets.oauth.cimd,
                    fetcher,
                    oauth.tokens.ring(),
                    shared.clone(),
                    clock.clone(),
                )))
            }
        };
        let shutdown = CancellationToken::new();
        let changes = Arc::new(changes::Changes::default());
        let approvals = Arc::new(
            approvals::Approvals::on(db.clone(), config.targets.confirm_ttl_s)
                .with_changes(changes.clone()),
        );
        let events = Arc::new(events::Events::on(db.clone()));
        let audit = audit::Audit::start(db.clone(), events.clone());
        let kills = Arc::new(kills::Kills::default());
        let limits = Arc::new(limits::Limits::new(config.targets.limits).on(db.clone()));
        let pre_auth = pre_auth::PreAuth::new(config.targets.pre_auth.clone());
        let budget = budget::Ledger::with_resync(config.targets.budget, config.targets.resync);
        let tracker = TaskTracker::new();
        let agents = Arc::new(
            agent::Agents::new(
                supervisor.clone(),
                keys.clone(),
                Arc::new(config.targets.clone()),
                shutdown.clone(),
                audit.clone(),
                recording::spool_dir(&config.state_dir),
                kills.clone(),
            )
            .with_linger(config.session_linger)
            .with_lease_idle(config.lease_idle)
            .with_budget(budget.clone())
            .with_tracker(tracker.clone())
            .with_db(db.clone())
            .with_changes(changes.clone())
            .with_spans(telemetry.as_ref().map(|t| t.spans.clone())),
        );
        let live_view = mcp::apps::load(&config);
        let web_packed = Arc::new(web_pack::Packed::new(config.web_files));
        web_packed.fill_in_background();
        let sealer = db.sealer();
        // What each desktop's clipboard gate is given: the audit's HMAC key and
        // the DLP webhook.
        audit.set_clipboard(clipboard::Checks {
            sealer: Some(sealer.clone()),
            dlp,
        });
        let teams = Arc::new(teams::Teams::on(shared.clone(), sealer.clone()));
        let chats = Arc::new(chat::Chats::on(shared.clone(), sealer.clone()));
        Ok(Self {
            config,
            finishing: shutdown.child_token(),
            shutdown,
            tracker,
            swp: TaskTracker::new(),
            moving: CancellationToken::new(),
            sessions: hub::Registry::default(),
            agents,
            oauth,
            dev_principal: None,
            supervisor,
            keys,
            db,
            anchors,
            witnesses,
            siem,
            webhooks,
            telemetry,
            storage,
            audit,
            events,
            login,
            authz,
            tickets,
            launches: Arc::new(salsa_control::ticket::Launches::on(
                shared.clone(),
                clock.clone(),
            )),
            grants: Arc::new(embed::playback::Grants::on(
                shared.clone(),
                "embed-grant",
                clock.clone(),
            )),
            file_grants: Arc::new(embed::playback::Grants::on(shared, "embed-file", clock)),
            policies: Arc::default(),
            approvals,
            changes,
            sealer,
            kills,
            node: Arc::default(),
            limits,
            pre_auth,
            link_guesses: Arc::default(),
            budget,
            webtransport,
            public: Arc::default(),
            csp: Arc::new(std::sync::RwLock::new(
                axum::http::HeaderValue::from_static(http::CSP),
            )),
            web_packed,
            live_view,
            runs,
            teams,
            chats,
            salsa_clients: Arc::default(),
            logins: Arc::default(),
            swept: Arc::default(),
            serving_cert: Arc::default(),
            acme: Arc::default(),
            disk: Arc::default(),
            identity,
            vault_lock,
            trust: Arc::default(),
            relay,
        })
    }

    /// [`Self::prepare_store_adopting`] at a start that adopted nothing.
    #[cfg(test)]
    async fn prepare_store(&self) -> Result<()> {
        self.prepare_store_adopting(&[]).await
    }

    /// With `dev`, provisions the inventory from the config's targets; without, deletes expired
    /// login sessions, refresh tokens and connector tokens. In both modes, deletes old jobs'
    /// records, and closes the audit entries of the sessions an unclean shutdown left open but
    /// those in `adopted`, which an edge started in a dead one's place runs on (edge-restart
    /// survival).
    async fn prepare_store_adopting(&self, adopted: &[String]) -> Result<()> {
        // The node's row first: a start the store refuses tidies nothing. What
        // follows tidies this node's own rows alone.
        cluster::start(self).await?;
        // Agents' sandbox targets don't survive a restart: gone before the
        // edge serves, in both modes; this node's alone.
        sandboxes::remove_at_start(&self.db, &self.identity.name)
            .await
            .context("removing agents' sandbox targets")?;
        // The calls parked on this node were in its memory: their approvals
        // are forgotten, so that a resumed run's call, held anew, is the one its person answers.
        let forgotten = self
            .approvals
            .forget_own()
            .await
            .context("forgetting this node's held calls")?;
        if forgotten > 0 {
            tracing::info!(
                forgotten,
                "forgot the confirmations of calls this node held before its start"
            );
        }
        // The embed events' stream: this node's sessions ended and its held
        // calls forgotten, so a follower from before its restart has missed what it held.
        self.events
            .start(self.shutdown.clone())
            .await
            .context("marking this node's start in the embed events")?;
        if self.config.dev {
            let targets = self.config.targets.targets.clone();
            let names: Vec<String> = targets.iter().map(|t| t.name.clone()).collect();
            self.db
                .run(move |s| s.provision(&targets, salsa_control::store::now()))
                .await
                .context("provisioning the inventory from the config")?;
            tracing::info!(count = names.len(), names = ?names, "provisioned targets from the config");
        } else {
            purge(
                &self.db,
                "expired login sessions",
                Store::purge_expired_sessions,
            )
            .await?;
            // And the JSON sign-ins that ended, with their targets'
            // passwords.
            let gone = guacamole_json::purge(self).await?;
            if gone > 0 {
                tracing::info!(targets = gone, "ended expired guacamole json sign-ins");
            }
            // Used refresh tokens are kept until they expire, so a replay is known.
            purge(
                &self.db,
                "expired refresh tokens",
                Store::purge_refresh_tokens,
            )
            .await?;
            // Expired connector tokens are refused until now.
            purge(
                &self.db,
                "expired connector tokens",
                Store::purge_connector_tokens,
            )
            .await?;
        }
        // The jobs' purge is the instance's, once an hour whatever the nodes: at
        // this start when it is due.
        if duty::due(&self.db, JOB_PURGE, JOB_PURGE_EVERY).await {
            purge_jobs(&self.db).await?;
        }
        close_unclean_sessions(&self.db, adopted).await?;
        // The kills in force, before the edge serves.
        kills::start(self).await
    }
}

/// Deletes the store's rows that `delete` finds out of date now, and logs `deleted {what}` with
/// how many, if any.
async fn purge(
    db: &db::Db,
    what: &str,
    delete: fn(&mut Store, i64) -> Result<usize>,
) -> Result<()> {
    let purged = db
        .run(move |s| delete(s, salsa_control::store::now()))
        .await?;
    if purged > 0 {
        tracing::info!(count = purged, "deleted {what}");
    }
    Ok(())
}

/// Deletes jobs' records older than `JOB_RECORD_TTL_S`: hourly for the
/// whole instance, in both modes, the first time at a start when it is due ([`duty`]).
async fn purge_jobs(db: &db::Db) -> Result<()> {
    purge(db, "old jobs' records", Store::purge_jobs).await
}

/// Drops the conversations that an older salsa left with its ended runs
/// ([`Store::drop_conversations`]), [`RUN_TIDY_ONCE`] at a time with a pause between, until none
/// is left or `stop`.
async fn tidy_runs(db: &db::Db, stop: &CancellationToken) -> Result<()> {
    let mut dropped = 0;
    loop {
        let n = db.run(|s| s.drop_conversations(RUN_TIDY_ONCE)).await?;
        dropped += n;
        if n < RUN_TIDY_ONCE {
            break;
        }
        tokio::select! {
            () = stop.cancelled() => break,
            () = tokio::time::sleep(RUN_TIDY_PAUSE) => {}
        }
    }
    if dropped > 0 {
        tracing::info!(count = dropped, "dropped ended runs' conversations");
    }
    Ok(())
}

/// Closes the sessions an unclean shutdown left open, before the edge serves:
/// each gets `session.closed` with `unclean_shutdown`.
async fn close_unclean_sessions(db: &db::Db, adopted: &[String]) -> Result<()> {
    let adopted = adopted.to_vec();
    let closed = db
        .run(move |s| s.close_unclean_sessions_but(salsa_control::store::now(), &adopted))
        .await
        .context("closing the sessions an unclean shutdown left open")?;
    if !closed.is_empty() {
        let n = closed.len();
        tracing::info!(
            count = n,
            "audit: closed {n} sessions an unclean shutdown left open"
        );
    }
    Ok(())
}

/// Takes on the sessions a dead edge kept, which the supervisor offers an edge started in its
/// place: people's terminals and desktops and tty jobs' watch sessions (`hub::kept`), and agents' ssh sessions
/// (`agent::kept`); those it
/// can't are ended. The ids of those it took on. The runs' runners it kept are held for
/// `runs::restore`.
async fn adopt_kept(state: &AppState) -> Vec<String> {
    let supervisor::Adoptions {
        sessions: mut adoptions,
        runners,
    } = match state.supervisor.adoptions().await {
        Ok(adoptions) => adoptions,
        Err(e) => {
            tracing::warn!("no kept sessions to adopt: {e}");
            return Vec::new();
        }
    };
    // Runs' runners (an agent run's runner survives an edge restart): their runs, read from the
    // store once the edge is ready (`runs::restore`), go on on them.
    for (run, runner) in runners {
        match salsa_ipc::IpcSocket::from_owned(runner.ipc) {
            Ok(socket) => state.runs.adopt(run, socket),
            Err(e) => {
                tracing::warn!(run, "a kept runner isn't adopted ({e}); ending it");
                state.supervisor.kill(&run);
            }
        }
    }
    let offered = adoptions.len();
    // A session the audit log says ended was closed by the node that gave this
    // one up while its edge lived on; it ends here too, with no second entry.
    let open: Option<std::collections::HashSet<String>> =
        match state.db.run(|s| s.open_sessions()).await {
            Ok(open) => Some(open.into_iter().map(|s| s.session).collect()),
            Err(e) => {
                tracing::warn!("reading the sessions open, to adopt the kept ones: {e:#}");
                None
            }
        };
    let adopting = hub::kept::Adopting {
        supervisor: state.supervisor.clone(),
        keys: state.keys.clone(),
        linger: state.config.session_linger,
        registry: state.sessions.clone(),
        audit: state.audit.clone(),
        files: state.files_setup(),
        cert_ttl_s: state.config.targets.cert_ttl_s,
        index: Some(recording::index_of(state)),
        agents: state.agents.clone(),
        budget: state.budget.clone(),
    };
    // The agents' sessions first: a tty job's watch session follows one of them.
    adoptions.sort_by_key(|a| !agent::kept::is_agent(&a.record));
    let mut adopted = Vec::new();
    for adoption in adoptions {
        let session = adoption.session.clone();
        if open.as_ref().is_some_and(|open| !open.contains(&session)) {
            tracing::warn!(
                session,
                "a kept session the audit log says ended (another node gave this one up): ending it"
            );
            state.supervisor.kill(&session);
            continue;
        }
        let taken = if agent::kept::is_agent(&adoption.record) {
            state.agents.adopt(adoption).await
        } else {
            hub::kept::adopt(&adopting, adoption).await
        };
        match taken {
            Ok(id) => adopted.push(id),
            Err(why) => {
                tracing::warn!(session, %why, "a kept session isn't adopted; ending it");
                state.supervisor.kill(&session);
            }
        }
    }
    tracing::info!(
        offered,
        adopted = adopted.len(),
        "adopted the sessions a dead edge kept"
    );
    adopted
}

/// How often jobs' old records are purged, for the whole instance ([`duty`]).
const JOB_PURGE_EVERY: Duration = Duration::from_secs(3600);
/// The jobs' purge's duty, and how often each node looks whether it is due.
const JOB_PURGE: &str = "jobs.purge";
const JOB_PURGE_LOOK: Duration = Duration::from_secs(60);

/// How often ended runs are looked through for a conversation an older salsa left, as the job
/// records are; how many go in one write, and the pause between two.
const RUN_TIDY: &str = "runs.tidy";
const RUN_TIDY_ONCE: usize = 20;
const RUN_TIDY_PAUSE: Duration = Duration::from_millis(200);

/// How often login mode ends the login sessions that expired, each audited:
/// an expired session no browser presents again is in the audit log
/// within this of its expiry. Once for the instance ([`duty`]): due this less a look after the
/// last, which a node finds at its next look.
const LOGIN_SWEEP_EVERY: Duration = Duration::from_secs(60);
/// The login sweep's duty, and how often each node looks whether it is due.
const LOGIN_SWEEP: &str = "login.sweep";
const LOGIN_SWEEP_LOOK: Duration = Duration::from_secs(5);

/// An app state for in-process tests, with its store prepared as [`Edge::start`] prepares it, and a
/// keys service in this process.
#[cfg(test)]
pub(crate) async fn test_state(config: EdgeConfig, supervisor: Supervisor) -> AppState {
    test_state_with(config, supervisor, keys::in_process().await).await
}

/// [`test_state`], with this keys service.
#[cfg(test)]
pub(crate) async fn test_state_with(
    config: EdgeConfig,
    supervisor: Supervisor,
    keys: Keys,
) -> AppState {
    let state = AppState::new(Arc::new(config), supervisor, keys, None).unwrap();
    // As the edge's start does: the instance's sealing key (the tests' keys share one).
    if let Ok(key) = state.keys.edge_key().await {
        assert!(state.sealer.set_key(key.expose()));
    }
    state.prepare_store().await.unwrap();
    kills::enforce_undone(&state).await;
    state
}

/// An edge whose files are made and read, ready for its sandbox ([`Edge::prepare`]).
pub struct Prepared {
    files: Files,
    front: Front,
    listener: std::net::TcpListener,
    /// The UDP socket for WebTransport: `salsa edge`'s fd 7.
    udp: Option<std::net::UdpSocket>,
}

impl Prepared {
    /// The edge's settings.
    pub fn config(&self) -> &EdgeConfig {
        &self.files.config
    }

    /// The store's SQLite file (`[store] path`, or `salsa.db` in the state directory), which the
    /// sandbox lets the edge write: `None` on Postgres (`[store] url`), reached by a socket.
    pub fn store_file(&self) -> Option<PathBuf> {
        self.files.identity.store.file().map(Path::to_path_buf)
    }
}

/// The edge's certificate and the dev principal, made before its sandbox.
struct Front {
    /// `None` on plain HTTP: login mode with `--public-url http://localhost…`, on loopback alone.
    tls: Option<TlsAcceptor>,
    dev_principal: Option<salsa_control::ticket::Jwk>,
    /// `--dev`'s listening URL.
    public: Option<String>,
    /// The certificate `tls` serves.
    served: Option<Arc<tls::Served>>,
    /// Plain HTTP beyond loopback, in a container: the peers it is served to.
    host_peers: Option<Arc<container::HostPeers>>,
    /// `--acme`: the client that gets and renews the certificate `tls` serves.
    acme: Option<Arc<acme::Acme>>,
}

impl Front {
    /// Loads `[tls]`'s certificate (or loads or creates the dev certificate), and with `dev`
    /// writes the dev principal's files.
    fn prepare(
        config: &EdgeConfig,
        login: Option<&auth::Login>,
        listener: &std::net::TcpListener,
    ) -> Result<Self> {
        let mut host_peers = None;
        let mut acme = None;
        let tls = match login {
            Some(login) if login.plain_http => {
                let listen = listener.local_addr()?;
                anyhow::ensure!(
                    listen.ip().is_loopback() || config.container,
                    "the public URL {} is plain HTTP, which the edge serves only on a loopback \
                     address, and it listens on {listen}",
                    login.public_url
                );
                anyhow::ensure!(
                    config.targets.tls.is_none(),
                    "[tls] is for an https public URL, and {} is plain HTTP: remove [tls] from \
                     the config, or give an https --public-url",
                    login.public_url
                );
                anyhow::ensure!(
                    config.acme.is_none(),
                    "--acme gets a certificate for an https public URL, and {} is plain HTTP",
                    login.public_url
                );
                if listen.ip().is_loopback() {
                    tracing::info!(public_url = %login.public_url, "serving plain HTTP on loopback");
                } else {
                    let peers = container::HostPeers::read();
                    let gateways = peers.gateways().iter().map(ToString::to_string);
                    tracing::info!(
                        public_url = %login.public_url,
                        %listen,
                        gateway = %gateways.collect::<Vec<_>>().join(", "),
                        "serving plain HTTP to the container's host alone (from loopback, the \
                         container's gateway, or its own address)"
                    );
                    host_peers = Some(Arc::new(peers));
                }
                None
            }
            Some(login) if config.acme.is_some() => {
                anyhow::ensure!(
                    config.targets.tls.is_none(),
                    "--acme and [tls] each give the certificate: remove one of them"
                );
                let settings = config.acme.clone().expect("matched as some");
                let (client, certs) = acme::Acme::prepare(
                    &config.state_dir,
                    settings,
                    login.host(),
                    &config.server_version,
                )?;
                acme = Some(Arc::new(client));
                // No pin: a certificate that changes every few weeks is checked by the web PKI.
                Some((TlsAcceptor::from(tls::acme_server_config(certs)?), None))
            }
            None if config.acme.is_some() => {
                anyhow::bail!("--acme is for login mode's https public URL, not --dev")
            }
            _ => {
                let (acceptor, served) = Self::certificate(config, login, listener)?;
                Some((acceptor, Some(served)))
            }
        };
        let (tls, served) = match tls {
            Some((acceptor, served)) => (Some(acceptor), served),
            None => (None, None),
        };
        match &config.web_root {
            Some(web_root) if !web_root.join("app").join("index.html").is_file() => tracing::warn!(
                web_root = %web_root.display(),
                "the web root has no index.html of the app (app/index.html); build the web client with `just web-build`"
            ),
            None if config.web_files.is_empty() => tracing::warn!(
                hint = "build it with just release",
                "this binary has no web client built in"
            ),
            _ => {}
        }
        let (dev_principal, public) = if config.dev {
            let url = format!("https://{}", listener.local_addr()?);
            let dev_cert = config.targets.tls.is_none();
            let principal = oauth::write_dev_principal(&config.state_dir, &url, dev_cert)?;
            (Some(principal), Some(url))
        } else {
            (None, None)
        };
        Ok(Self {
            tls,
            dev_principal,
            public,
            served,
            host_peers,
            acme,
        })
    }

    /// `[tls]`'s certificate, or the dev certificate, loaded or made, as served.
    fn certificate(
        config: &EdgeConfig,
        login: Option<&auth::Login>,
        listener: &std::net::TcpListener,
    ) -> Result<(TlsAcceptor, Arc<tls::Served>)> {
        let kind = match &config.targets.tls {
            Some(_) => tls::Kind::Configured,
            None => tls::Kind::SelfSigned,
        };
        let now = salsa_control::store::now();
        let served_from;
        let (certs, key, source) = match &config.targets.tls {
            Some(files) => {
                let host = login.map(|l| l.host());
                let (configured, files) = tls::configured_now(files, host, now)?;
                tracing::info!(
                    cert_file = %files.cert_file.display(),
                    sha256 = %configured.sha256,
                    "serving the configured certificate"
                );
                let public = host.is_some_and(|h| tls::publicly_trusted(&configured.certs, h, now));
                served_from = files;
                let source = if public {
                    kept::Source::Public
                } else {
                    kept::Source::Files(&served_from.cert_file, &served_from.key_file)
                };
                (configured.certs, configured.key, source)
            }
            None => {
                let listen = listener.local_addr()?;
                if !config.dev && !listen.ip().is_loopback() {
                    tracing::warn!(
                        listen = %listen,
                        hint = "set [tls] cert_file and key_file",
                        "serving beyond loopback with the self-signed certificate"
                    );
                }
                let (certs, key) = tls::load_or_create_dev_cert(&config.state_dir)?;
                (certs, key, kept::Source::Own)
            }
        };
        let served = tls::Served::new(kind, certs, &key)?;
        // For the Salsa clients that pinned the certificate before; people are served without.
        let kept = kept::keep(&config.state_dir, &served.info(), source, now).unwrap_or_else(|e| {
            tracing::warn!(
                error = %format!("{e:#}"),
                "keeping certificates for Salsa clients: one replaced may cut them off"
            );
            Vec::new()
        });
        let served = Arc::new(served.with_kept(kept));
        let config = tls::served_config(served.clone())?;
        Ok((TlsAcceptor::from(config), served))
    }
}

/// A bound edge, ready to serve.
pub struct Edge {
    listener: TcpListener,
    /// `None`: plain HTTP ([`Front::tls`]).
    tls: Option<TlsAcceptor>,
    /// Plain HTTP in a container: the peers served ([`Front::host_peers`]).
    host_peers: Option<Arc<container::HostPeers>>,
    state: AppState,
    /// The QUIC endpoint, or `blackhole`'s socket.
    quic: Option<quic::Front>,
    /// `--acme`'s client, which renews the certificate while the edge serves.
    acme: Option<Arc<acme::Acme>>,
}

/// The HTTP an edge serves a connection with: HTTP/1.1 with upgrades, or HTTP/2 when the TLS
/// handshake chose it by ALPN (`h2`, so that a browser's tabs share one connection: many tabs'
/// streams and long polls held the 6 connections a browser opens to a host over HTTP/1.1).
#[derive(Clone)]
struct Http {
    one: hyper::server::conn::http1::Builder,
    two: hyper::server::conn::http2::Builder<hyper_util::rt::TokioExecutor>,
}

/// How many requests one HTTP/2 connection may have open at once: a browser's tabs share it, each
/// with its streams and long polls, and one past it waits at the browser for another to end.
const H2_STREAMS: u32 = 1024;
/// How often an HTTP/2 connection with nothing to say is pinged, and how long its answer may take
/// before the connection ends: what `HEADER_READ_TIMEOUT` is to an idle HTTP/1.1 connection.
const H2_PING: Duration = Duration::from_secs(20);
/// How much of one request's body may be on its way or unread: 30 MiB/s at a round trip of
/// 200 ms.
const H2_STREAM_WINDOW: u32 = 6 * 1024 * 1024;
/// The same for all of a connection's requests together, which is also the most memory one
/// connection's unread bodies take; a body waits unread only in a handler that holds it: a
/// signed-in person's, or the holder's of a file address (`/f/CODE`). Far above one request's: a
/// file's parts sent side by side share it, and the four that may wait for the one before them
/// would otherwise fill it and keep that one's bytes from coming. So both are fixed: hyper's
/// adaptive window makes them one size.
const H2_CONNECTION_WINDOW: u32 = 32 * 1024 * 1024;

impl Http {
    fn new() -> Self {
        let mut one = hyper::server::conn::http1::Builder::new();
        one.timer(TokioTimer::new())
            .header_read_timeout(HEADER_READ_TIMEOUT);
        let mut two =
            hyper::server::conn::http2::Builder::new(hyper_util::rt::TokioExecutor::new());
        // No extended CONNECT (RFC 8441): a browser opens an HTTP/1.1 connection of its own for a
        // WebSocket, whose socket's unsent bytes are the WSS desktop's backpressure,
        // and which the relay carries as an upgrade.
        two.timer(TokioTimer::new())
            .max_concurrent_streams(H2_STREAMS)
            .keep_alive_interval(H2_PING)
            .keep_alive_timeout(H2_PING)
            .initial_stream_window_size(H2_STREAM_WINDOW)
            .initial_connection_window_size(H2_CONNECTION_WINDOW);
        Self { one, two }
    }
}

/// Serves HTTP on one connection's `stream` (TLS, or plain on loopback) until it ends or
/// `finishing`, which finishes the requests in flight first ([`until_finished`]; `shutdown` is
/// the edge's): HTTP/2 when `h2` (the TLS handshake's ALPN), else HTTP/1.1 with upgrades. `link` is the connection's for the relay:
/// a relayed request is admitted only on one a node's hello marked, and is then
/// served as from the client's address it names. `tcp` is the handle to its socket that its own
/// requests carry, for a WSS connection's writer ([`wss::Tcp`]); a relayed request carries none.
/// `slot` is the connection's among its address's unproven ones ([`pre_auth`]), given back as its
/// first request begins; one that hasn't within [`pre_auth::FIRST_REQUEST`] is closed.
async fn serve_http<S>(
    stream: S,
    (peer, slot): (SocketAddr, pre_auth::Slot),
    (link, tcp): (relay::Link, Option<wss::Tcp>),
    (http, h2): (Http, bool),
    router: axum::Router,
    (finishing, shutdown): (CancellationToken, CancellationToken),
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let begun = CancellationToken::new();
    let first = begun.clone();
    let slot = Arc::new(std::sync::Mutex::new(Some(slot)));
    let unproven = slot.clone();
    let service = TowerToHyperService::new(tower::service_fn(
        move |mut request: axum::http::Request<hyper::body::Incoming>| {
            first.cancel();
            unproven.lock().unwrap_or_else(|e| e.into_inner()).take();
            let (router, link, tcp) = (router.clone(), link.clone(), tcp.clone());
            async move {
                let (peer, tcp) = match relay::admit(&link, &request) {
                    // A request carried from another node: the socket is the nodes' link.
                    Ok(Some(client)) => (client, None),
                    Ok(None) => (peer, tcp),
                    Err(refused) => return Ok(*refused),
                };
                if let Some(tcp) = tcp {
                    request.extensions_mut().insert(tcp);
                }
                if h2 {
                    as_http1(&mut request);
                }
                request.extensions_mut().insert(Peer(peer));
                request.extensions_mut().insert(link);
                PEER.scope(Peer(peer), tower::ServiceExt::oneshot(router, request))
                    .await
            }
        },
    ));
    let io = TokioIo::new(stream);
    let late = first_request_late(begun.clone());
    let stop = (finishing, begun, shutdown);
    let served = async {
        if h2 {
            let conn = http.two.serve_connection(io, service);
            until_finished(conn, stop, |c| c.graceful_shutdown()).await
        } else {
            let conn = http.one.serve_connection(io, service).with_upgrades();
            // An upgraded connection has already left hyper; its SWP task closes itself.
            until_finished(conn, stop, |c| c.graceful_shutdown()).await
        }
    };
    let result = tokio::select! {
        result = served => result,
        () = late => {
            tracing::debug!(%peer, "no request before the first-request deadline");
            if let Some(slot) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
                slot.expired();
            }
            return;
        }
    };
    if let Err(e) = result {
        tracing::debug!(%peer, h2, error = %e, "HTTP connection ended with an error");
    }
}

/// Ends once [`pre_auth::FIRST_REQUEST`] has passed with no request `begun`; never once one has.
async fn first_request_late(begun: CancellationToken) {
    tokio::select! {
        () = begun.cancelled() => std::future::pending().await,
        () = tokio::time::sleep(pre_auth::FIRST_REQUEST) => {}
    }
}

/// Drives a connection until it ends, or until `finishing`: then `finish` asks it to finish the
/// requests in flight and close, and it is driven until it has. A connection that hasn't `begun` a
/// request is first given its first, unless the edge is shutting down: at a hand-over, its client
/// has sent it, or is about to, on this connection alone, and wouldn't send it again were the
/// connection closed unanswered (one closed once idle is, and reaches the next edge).
async fn until_finished<C>(
    conn: C,
    (finishing, begun, shutdown): (CancellationToken, CancellationToken, CancellationToken),
    finish: impl FnOnce(std::pin::Pin<&mut C>),
) -> C::Output
where
    C: Future,
{
    tokio::pin!(conn);
    tokio::select! {
        result = conn.as_mut() => return result,
        () = finishing.cancelled() => {}
    }
    tokio::select! {
        result = conn.as_mut() => return result,
        () = begun.cancelled() => {}
        () = shutdown.cancelled() => {}
    }
    finish(conn.as_mut());
    conn.await
}

/// An HTTP/2 request as it would have come over HTTP/1.1: HTTP/2 names the host as the URI's
/// authority (`:authority`), not as a `Host` header, and hyper gives the URI in absolute form
/// (`https://HOST/PATH`). The `Host` it stands for is set (one it sent is kept), and the URI is
/// the path and query alone, so that what reads either (the origin check, the login's host, a
/// handler's `Uri`, a request the relay carries) reads them as it does over HTTP/1.1.
fn as_http1<B>(request: &mut axum::http::Request<B>) {
    use axum::http::header::HOST;
    let uri = request.uri();
    let Some(authority) = uri.authority() else {
        return;
    };
    let host = axum::http::HeaderValue::from_str(authority.as_str()).ok();
    let path = uri
        .path_and_query()
        .map_or("/", |p| p.as_str())
        .parse::<axum::http::Uri>();
    if let Some(host) = host
        && !request.headers().contains_key(HOST)
    {
        request.headers_mut().insert(HOST, host);
    }
    if let Ok(path) = path {
        *request.uri_mut() = path;
    }
}

/// How often an edge that binds its own sockets picks another port when the UDP port of the TCP
/// port's number is taken, as the supervisor does.
const PORT_TRIES: u32 = 16;

/// A TLS handshake on `tcp`, and the link's round trip as it shows: from the `ClientHello`'s
/// arrival to the handshake's end, which is the server's flight out, the client's `Finished`
/// back, and each side's signature work between (a millisecond or two). The WSS connections on
/// it tell a LAN from a link that is none by it ([`hub::LAN_HANDSHAKE`]): nothing later in a
/// connection is a round trip the edge can time, since a client may send its `Hello`, its
/// `Proof` and its `Open` in one flight.
pub(crate) async fn accept_tls(
    tls: &TlsAcceptor,
    tcp: tokio::net::TcpStream,
) -> std::io::Result<(
    tokio_rustls::server::TlsStream<tokio::net::TcpStream>,
    Duration,
)> {
    // The handshake's clock starts when the client's first bytes are here, not at the accept:
    // a client may wait before it speaks. (A peek, which waits for them: a new socket reads as
    // ready until a read finds it isn't.)
    tcp.peek(&mut [0; 1]).await?;
    let at = std::time::Instant::now();
    let stream = tls.accept(tcp).await?;
    Ok((stream, at.elapsed()))
}

/// The accept loop's next TCP connection, with `TCP_NODELAY`, and `TCP_NOTSENT_LOWAT` at an
/// unknown link's ([`wss::notsent_lowat`]): a write waits beyond it, so what a slow link can't take
/// queues where the edge orders and counts it. A WSS connection on it sets
/// it again as its rate moves, through the handle to its socket that comes with it. Either option
/// failing to set is logged and the connection still served.
pub(crate) async fn accept(
    listener: &tokio::net::TcpListener,
) -> std::io::Result<(tokio::net::TcpStream, SocketAddr, Option<wss::Tcp>)> {
    let (tcp, peer) = listener.accept().await?;
    let _ = tcp.set_nodelay(true);
    // Borrowed, not converted: the stream stays in the runtime.
    let lowat = wss::notsent_lowat(0);
    if let Err(e) = socket2::SockRef::from(&tcp).set_tcp_notsent_lowat(lowat) {
        tracing::debug!(%peer, error = %e, "setting TCP_NOTSENT_LOWAT failed");
    }
    let handle = wss::Tcp::of(&tcp);
    Ok((tcp, peer, handle))
}

impl Edge {
    /// Binds `config.listen` itself, then [`Edge::prepare`] and [`Edge::start`]: for an edge that
    /// runs in-process, as tests run it.
    ///
    /// It serves WebTransport only when `config.webtransport` asks for it, on a UDP socket it
    /// binds itself, on the listener's port number.
    pub async fn bind(config: EdgeConfig, supervisor: Supervisor, keys: Keys) -> Result<Self> {
        let (listener, udp) = bind_both(config.listen, config.webtransport)
            .with_context(|| format!("listening on {}", config.listen))?;
        Self::start(
            Self::prepare(config, listener, udp)?,
            supervisor,
            keys,
            None,
        )
        .await
    }

    /// What the edge does before its sandbox, on one thread and with no runtime:
    /// it opens the store, creating `salsa.db`; makes `spool/`, `anchors/` and each
    /// missing file witness's file, and sets up the witnesses; with `dev` makes the dev
    /// principal: a new key in `<state>/dev-agent-key.pem`, and `<state>/dev-agent.json` with the API's URL; and loads
    /// `[tls]`'s certificate, or loads or creates the dev certificate; and writes down the URL and
    /// the certificate served ([`tls::ServedAt`]). `listener` is `salsa edge`'s
    /// fd 3, and `udp` its fd 7: the UDP socket for WebTransport, unless `config.webtransport` is
    /// off.
    pub fn prepare(
        config: EdgeConfig,
        listener: std::net::TcpListener,
        udp: Option<std::net::UdpSocket>,
    ) -> Result<Prepared> {
        anyhow::ensure!(
            udp.is_some() == (config.webtransport != WebTransport::Off),
            "WebTransport needs a UDP socket, and only WebTransport does"
        );
        let files = Files::open(Arc::new(config))?;
        let front = Front::prepare(&files.config, files.login.as_deref(), &listener)?;
        let url = files.login.as_ref().map(|login| login.public_url.clone());
        if let Some(url) = url.or_else(|| front.public.clone()) {
            let pin = front.served.as_ref().map(|served| served.info().sha256);
            let configured = files.config.targets.tls.as_ref();
            let cert_file = pin
                .as_ref()
                .and_then(|_| configured.map(|tls| tls.cert_file.clone()));
            tls::ServedAt {
                url,
                pin,
                cert_file,
            }
            .write(&files.config.state_dir)
            .context("writing down the server's address")?;
        }
        Ok(Prepared {
            files,
            front,
            listener,
            udp,
        })
    }

    /// The edge's start after its sandbox: it provisions the inventory from the config's targets
    /// with `dev`, or deletes expired login sessions without; tells the supervisor it is ready;
    /// and has the kills it found undone in the store enforced. `keys` has already given
    /// the user CA ([`Keys::connect`]).
    ///
    /// `egress` is the edge's end of the dialer's egress (its fd 6): login mode fetches
    /// Client ID Metadata Documents through it.
    pub async fn start(
        prepared: Prepared,
        supervisor: Supervisor,
        keys: Keys,
        egress: Option<salsa_ipc::IpcSocket>,
    ) -> Result<Self> {
        let Prepared {
            files,
            front,
            listener,
            udp,
        } = prepared;
        let egress = egress.map(|egress| Arc::new(oauth::cimd::EgressChannel::new(egress)));
        let state = AppState::from_files(
            files,
            supervisor,
            keys,
            Arc::new(salsa_control::oidc::SystemClock),
            egress
                .clone()
                .map(|egress| egress as Arc<dyn oauth::cimd::Egress>),
        )?;
        // Edge-restart survival: the sessions a dead edge kept run on here, and their audit
        // entries stay open.
        let adopted = if state.config.restarted {
            let adopted = adopt_kept(&state).await;
            // The edge before is gone: the node's files are this one's now.
            let taking = state.clone();
            tokio::task::spawn_blocking(move || {
                let state = &taking;
                take_up(
                    &state.config.state_dir,
                    &state.anchors,
                    &state.witnesses,
                    state.siem.as_deref(),
                    state.storage.as_deref(),
                )
            })
            .await??;
            adopted
        } else {
            Vec::new()
        };
        // The instance's vault, the same on every node: a node whose keys are
        // another instance's is refused before it writes its row or tidies anything; the vault is
        // taken before the edge serves, then kept the same.
        let vault_seq = cluster::vault_start(&state).await?;
        // The edge's sealing key, the instance's: what one node's edge seals,
        // every node's opens.
        match state.keys.edge_key().await {
            Ok(key) if state.sealer.set_key(key.expose()) => {}
            Ok(_) => anyhow::bail!("the keys process gave a sealing key that isn't 32 bytes"),
            Err(e) => anyhow::bail!("the keys process gave no sealing key: {e}"),
        }
        state.prepare_store_adopting(&adopted).await?;
        // The node's start forgot the agent sessions it held: those adopted are placed again.
        state.agents.place_adopted().await;
        cluster::vault_sync(&state, vault_seq);
        // The outage model, once the kill log is read: the node's view starts fresh.
        node::start(&state).await;
        // The node's row, written every beat from here.
        cluster::beat(&state);
        // What the spool holds that the index doesn't (a state directory from
        // before it; a recording a crash cut short). The node beats meanwhile, and a spool too big
        // to index in CATCH_UP_WAIT goes on being indexed while the edge serves.
        recording::catch_up_at_start(&state, recording::CATCH_UP_WAIT).await;
        // The dialer asks for Salsa clients' streams on a channel of its own.
        // The supervisor starts the dialer once the edge is ready, so this waits in a task.
        if let Some(egress) = egress {
            let state = state.clone();
            tokio::spawn(async move {
                if let Err(e) = salsa_client::start(state, &egress).await {
                    tracing::warn!(error = %format!("{e:#}"), "the client streams' channel");
                }
            });
        }
        Self::finish(state, listener, udp, front).await
    }

    /// [`Edge::start`] after its state is made and its store prepared, on sockets the test
    /// bound: `udp` is [`test_sockets`]'s for an edge that serves WebTransport, else `None`.
    #[cfg(test)]
    pub(crate) async fn with_state(
        state: AppState,
        listener: std::net::TcpListener,
        udp: Option<std::net::UdpSocket>,
    ) -> Result<Self> {
        let front = Front::prepare(&state.config, state.login.as_deref(), &listener)?;
        Self::finish(state, listener, udp, front).await
    }

    /// Serves `listener` with `front`'s certificate, and QUIC on `udp` with the edge's own; then
    /// tells the supervisor it is ready.
    async fn finish(
        mut state: AppState,
        listener: std::net::TcpListener,
        udp: Option<std::net::UdpSocket>,
        front: Front,
    ) -> Result<Self> {
        if let Some(url) = front.public {
            let _ = state.public.set(url);
        }
        if let Some(served) = front.served {
            let _ = state.serving_cert.set(served);
        }
        if let Some(acme) = &front.acme {
            let _ = state.acme.set(acme.clone());
        }
        state.dev_principal = front.dev_principal;
        listener.set_nonblocking(true)?;
        let listener = TcpListener::from_std(listener)?;
        let quic = quic::Front::new(
            state.config.webtransport,
            state.webtransport.as_deref(),
            udp,
        )?;
        // First run's line, before the supervisor's `listening`.
        first_run::announce(&state).await?;
        state.supervisor.ready();
        if let Some(served) = state.serving_cert.get() {
            // An admin's operations page: renewed while serving, or warned of before its end. Its
            // first look may ask the supervisor for a renewal, which takes nothing before `Ready`.
            tokio::spawn(tls::watch(state.clone(), served.clone()));
        }
        tokio::spawn(disk::watch(state.clone()));
        kills::enforce_undone(&state).await;
        // The runs a restart left going go on, once the supervisor spawns
        // their runners and the kills in force are known.
        runs::restore(&state).await;
        Ok(Self {
            listener,
            tls: front.tls,
            host_peers: front.host_peers,
            state,
            quic,
            acme: front.acme,
        })
    }

    /// The address WebTransport is served on (or, with `blackhole`, offered on), if it is.
    pub fn webtransport_addr(&self) -> Option<SocketAddr> {
        self.quic.as_ref().and_then(quic::Front::local_addr)
    }

    pub fn local_addr(&self) -> Result<SocketAddr> {
        Ok(self.listener.local_addr()?)
    }

    /// Serves until `shutdown` completes, the supervisor's control channel ends or an admin
    /// removes this node, then closes every connection (SWP connections with code 1001) and
    /// returns within [`SHUTDOWN_GRACE`]: after a removal, with [`cluster::Removed`].
    pub async fn serve(self, shutdown: impl Future<Output = ()>) -> Result<()> {
        let Self {
            listener,
            tls,
            host_peers,
            state,
            quic,
            acme,
        } = self;
        let supervisor_gone = state.supervisor.closed().clone();
        let removed = state.trust.removed.clone();
        let given_up = state.trust.given_up.clone();
        let shutdown = async move {
            tokio::select! {
                _ = shutdown => {}
                _ = supervisor_gone.cancelled() => {}
                _ = removed.cancelled() => {}
                _ = given_up.cancelled() => {}
            }
        };
        let router = http::router(state.clone());
        // The ticket and access keys rotate on the hour even when nothing is minted or checked,
        // and the spent `jti`s, assertions, proofs and codes are forgotten once they expire.
        let (tickets, oauth, authz, approvals, limits, stop) = (
            state.tickets.clone(),
            state.oauth.clone(),
            state.authz.clone(),
            state.approvals.clone(),
            state.limits.clone(),
            state.shutdown.clone(),
        );
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(TICKET_TIDY);
            loop {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    _ = tick.tick() => {
                        tickets.tidy();
                        oauth.tidy();
                        if let Some(authz) = &authz {
                            authz.tidy();
                        }
                        approvals.tidy();
                        limits.tidy();
                    }
                }
            }
        });
        // Decisions another node makes on the calls parked here.
        tokio::spawn(state.approvals.clone().watch(state.shutdown.clone()));
        // The certificate from the ACME server, and its renewals.
        if let Some(acme) = acme {
            tokio::spawn(acme.run(state.shutdown.clone()));
        }
        // WebTransport sessions, and the certificate's rotation.
        if let Some(quic) = quic {
            tokio::spawn(quic.serve(state.clone()));
        }
        // The CLI's kills and lifts, from the kill log.
        tokio::spawn(kills::poll(state.clone()));
        tokio::spawn(pre_auth::report(
            state.pre_auth.clone(),
            state.shutdown.clone(),
        ));
        // Held sandbox values whose rows an admin removed.
        tokio::spawn(sandboxes::sweep(state.clone()));
        // Running sessions whose opener may no longer use their target end.
        tokio::spawn(access::sweep(state.clone()));
        // What ends a Salsa client's link here, from the clients' events.
        tokio::spawn(salsa_client::watch(state.clone()));
        // Which build each Salsa client is offered.
        tokio::spawn(client_updates::run(state.clone()));
        // An audit log from before its keys, made ready for the filters.
        tokio::spawn(audit_api::fill_keys(
            state.db.clone(),
            state.shutdown.clone(),
        ));
        // Jobs' old records go hourly, once for the instance whatever the nodes.
        let (db, stop) = (state.db.clone(), state.shutdown.clone());
        tokio::spawn(duty::every(
            db.clone(),
            JOB_PURGE,
            JOB_PURGE_EVERY,
            JOB_PURGE_LOOK,
            stop,
            move || {
                let db = db.clone();
                async move {
                    if let Err(e) = purge_jobs(&db).await {
                        tracing::warn!(error = %format!("{e:#}"), "purging old jobs' records failed");
                    }
                }
            },
        ));
        // What an older salsa left with its ended runs.
        let (db, stop) = (state.db.clone(), state.shutdown.clone());
        tokio::spawn(duty::every(
            db.clone(),
            RUN_TIDY,
            JOB_PURGE_EVERY,
            JOB_PURGE_LOOK,
            stop.clone(),
            move || {
                let (db, stop) = (db.clone(), stop.clone());
                async move {
                    if let Err(e) = tidy_runs(&db, &stop).await {
                        tracing::warn!(error = %format!("{e:#}"), "tidying ended runs failed");
                    }
                }
            },
        ));
        // Login sessions that expired end, audited, each minute, once for the instance; the first
        // sweep was at start.
        if state.login.is_some() {
            let (db, stop) = (state.db.clone(), state.shutdown.clone());
            let swept_state = state.clone();
            tokio::spawn(duty::every(
                db.clone(),
                LOGIN_SWEEP,
                LOGIN_SWEEP_EVERY - LOGIN_SWEEP_LOOK,
                LOGIN_SWEEP_LOOK,
                stop,
                move || {
                    let (db, state) = (db.clone(), swept_state.clone());
                    async move {
                        let swept = db
                            .run(|s| s.purge_expired_sessions(salsa_control::store::now()))
                            .await;
                        match swept {
                            Ok(0) => {}
                            Ok(count) => tracing::info!(count, "expired login sessions ended"),
                            Err(e) => {
                                tracing::warn!(error = %format!("{e:#}"), "ending expired login sessions failed")
                            }
                        }
                        match guacamole_json::purge(&state).await {
                            Ok(0) => {}
                            Ok(targets) => {
                                tracing::info!(targets, "expired guacamole json sign-ins ended")
                            }
                            Err(e) => {
                                tracing::warn!(error = %format!("{e:#}"), "ending expired guacamole json sign-ins failed")
                            }
                        }
                    }
                },
            ));
        }
        // Anchoring starts in the background, once the edge listens, and so
        // do the witnesses.
        state.witnesses.start(&state.shutdown);
        // And the audit log's export to a SIEM.
        if let Some(siem) = &state.siem {
            siem.start(state.db.clone(), state.shutdown.clone());
        }
        // What each principal's own program is told of its runs.
        for webhook in &state.webhooks {
            webhook.start(state.db.clone(), state.public_url(), state.shutdown.clone());
        }
        // The metrics, and the flight records an operator asks for.
        if let Some(telemetry) = &state.telemetry {
            telemetry.start(state.clone(), state.shutdown.clone());
        }
        // And the recordings' upload to the bucket.
        if let Some(storage) = &state.storage {
            storage.start(state.shutdown.clone());
        }
        tokio::spawn(flight::watch(state.shutdown.clone()));
        let witnesses = state.witnesses.count();
        let (anchors, keys, db, stop) = (
            state.anchors.clone(),
            state.keys.clone(),
            state.db.clone(),
            state.shutdown.clone(),
        );
        let state_dir = state.config.state_dir.clone();
        tokio::spawn(async move {
            let made = tokio::task::spawn_blocking(move || {
                anchor::Anchorer::new(anchors, &state_dir, keys, db)
            })
            .await;
            match made {
                Ok(Ok(anchorer)) => anchor::run(anchorer, witnesses, stop).await,
                Ok(Err(e)) => tracing::error!(error = %format!("{e:#}"), "anchoring failed"),
                Err(e) => tracing::error!(error = %e, "anchoring failed"),
            }
        });
        let http = Http::new();
        // Planned maintenance: what the supervisor asks this edge to hand over to another.
        let hand_over = state.supervisor.hand_over().clone();
        // The HTTP connections, which a hand-over waits for (they finish what they carry and close
        // at `state.finishing`).
        let conns = TaskTracker::new();
        tokio::pin!(shutdown);
        loop {
            let (tcp, peer, handle) = tokio::select! {
                _ = &mut shutdown => break,
                _ = hand_over.cancelled() => break,
                accepted = accept(&listener) => match accepted {
                    Ok(accepted) => accepted,
                    Err(e) => {
                        // Usually EMFILE: back off instead of spinning.
                        tracing::warn!(error = %e, "accept failed");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                },
            };
            // Plain HTTP in a container: the host's connections alone (container::HostPeers).
            if let Some(peers) = &host_peers
                && !tcp
                    .local_addr()
                    .is_ok_and(|local| peers.admits(peer.ip(), local.ip()))
            {
                peers.refused(peer);
                continue;
            }
            // Pre-auth hardening: an address with its share of connections unproven gets no more.
            let Some(slot) = state.pre_auth.admit(pre_auth::Transport::Tcp, peer.ip()) else {
                continue;
            };
            let (tls, http, router) = (tls.clone(), http.clone(), router.clone());
            let stop = (state.finishing.clone(), state.shutdown.clone());
            state.tracker.spawn(conns.track_future(async move {
                let mut handle = handle;
                // Plain HTTP (a loopback listener, or the container's host's connections alone,
                // Front::tls) serves the TCP stream as is.
                let Some(tls) = tls else {
                    let link = relay::Link::default();
                    let ends = (http, false);
                    return serve_http(tcp, (peer, slot), (link, handle), ends, router, stop).await;
                };
                // A handshake under way at a hand-over goes on: its client's first request
                // follows it (until_finished).
                let stream = tokio::select! {
                    _ = stop.1.cancelled() => return,
                    accepted = tokio::time::timeout(pre_auth::TLS_HANDSHAKE, accept_tls(&tls, tcp)) => {
                        match accepted {
                            Ok(Ok((stream, trip))) => {
                                handle = handle.map(|tcp| wss::Tcp(tcp.0, Some(trip)));
                                stream
                            }
                            Ok(Err(e)) => {
                                tracing::debug!(%peer, error = %e, "TLS handshake failed");
                                return;
                            }
                            Err(_) => {
                                tracing::debug!(%peer, "TLS handshake timed out");
                                slot.expired();
                                return;
                            }
                        }
                    }
                };
                let alpn = stream.get_ref().1.alpn_protocol();
                // An ACME server's TLS-ALPN-01 check ends with the handshake.
                if alpn == Some(acme::ACME_TLS_ALPN) {
                    return;
                }
                let link = relay::Link::of(stream.get_ref().1);
                let h2 = alpn == Some(tls::H2);
                serve_http(
                    stream,
                    (peer, slot),
                    (link, handle),
                    (http, h2),
                    router,
                    stop,
                )
                .await;
            }));
        }
        drop(listener);
        if hand_over.is_cancelled() {
            return hand_over_and_leave(&state, &conns).await;
        }
        tracing::info!("shutting down");
        let deadline = tokio::time::Instant::now() + SHUTDOWN_GRACE;
        state.shutdown.cancel();
        hub::stop_people(&state.sessions, &state.tracker);
        state.tracker.close();
        // Every session still open is audited closed, and the queue written, within the grace.
        let (drained, ()) = tokio::join!(
            tokio::time::timeout_at(deadline, state.tracker.wait()),
            state.audit.shutdown(deadline),
        );
        if drained.is_err() {
            tracing::warn!("connections were still open at the end of the shutdown grace period");
        }
        state.audit.flush(deadline).await;
        // The sleeping runs' checks since their last write.
        runs::flush(&state, deadline).await;
        // The sessions' ends the audit put on the events stream, for followers at other nodes.
        state.events.flush(deadline).await;
        // And the calls' spans that wait for the collector, once more.
        if let Some(telemetry) = &state.telemetry {
            telemetry.flush(deadline).await;
        }
        if state.trust.removed.is_cancelled() {
            return Err(cluster::Removed(format!(
                "this node, {}, was removed from the instance (salsa node remove)",
                state.identity.name
            ))
            .into());
        }
        // Given up, its row is the others' to say, and the supervisor starts
        // another edge in its place.
        if state.trust.given_up.is_cancelled() {
            anyhow::bail!(
                "the other nodes gave this node, {}, up: another edge starts in its place",
                state.identity.name
            );
        }
        // A clean stop, which the other nodes see at once.
        cluster::stopped(&state).await;
        Ok(())
    }
}

/// How long a hand-over waits for the HTTP connections to finish what they carry: an agent's call
/// or a page's request still running after it is cut, as at a crash.
const FINISH_GRACE: Duration = Duration::from_secs(1);

/// How long a hand-over waits for the SWP connections to have told their viewers to move.
const MOVE_GRACE: Duration = Duration::from_millis(500);

/// This edge handed what it holds over to another (planned maintenance): [`Edge::serve`]'s error,
/// on which `salsa edge` exits at once, as a dead edge would, so that nothing of a shutdown ends
/// what the other edge adopts.
#[derive(Debug)]
pub struct HandedOver;

impl std::fmt::Display for HandedOver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("this edge handed its sessions over to another")
    }
}

impl std::error::Error for HandedOver {}

/// The supervisor's `HandOver`, once the accept loop has stopped (the connections not yet taken
/// wait in the listener's backlog for the other edge). First the HTTP connections (`http`) finish
/// what they carry and close, within [`FINISH_GRACE`], while the SWP connections serve on: a
/// handshake under way goes on and its connection's first request is answered, a long-poll answers
/// at once (`finishing`), and a page's or an agent's next request reaches the other edge. Then each
/// SWP connection tells its viewer to move (`MOVED`, which the page resumes on at once), within
/// [`MOVE_GRACE`]; and once the supervisor has every `Keep` sent before (`Sync`), the edge leaves
/// without ending a session: those it kept go on at the other edge, and the rest end there as a
/// dead edge's do.
async fn hand_over_and_leave(state: &AppState, http: &TaskTracker) -> Result<()> {
    state.finishing.cancel();
    http.close();
    if tokio::time::timeout(FINISH_GRACE, http.wait())
        .await
        .is_err()
    {
        tracing::warn!(
            open = http.len(),
            "HTTP connections still carried requests at the end of the hand-over's grace: they end"
        );
    }
    // The listener is closed: a page told to move reaches the other edge.
    state.moving.cancel();
    state.swp.close();
    let moved = tokio::time::timeout(MOVE_GRACE, state.swp.wait()).await;
    if moved.is_err() {
        tracing::warn!(
            open = state.swp.len(),
            "SWP connections were still closing at the end of the hand-over's grace"
        );
    }
    let (synced, answer) = tokio::sync::oneshot::channel();
    state.supervisor.synced(synced);
    if tokio::time::timeout(MOVE_GRACE, answer).await.is_err() {
        tracing::warn!("the supervisor didn't answer Sync: the other edge adopts what it had");
    }
    tracing::info!("handed over to another edge; leaving");
    Err(HandedOver.into())
}

/// A loopback listener on a port the kernel picks, and a UDP socket on that port's number: for a
/// test's edge that serves WebTransport ([`Edge::with_state`]).
#[cfg(test)]
pub(crate) fn test_sockets() -> (std::net::TcpListener, Option<std::net::UdpSocket>) {
    bind_both(SocketAddr::from(([127, 0, 0, 1], 0)), WebTransport::On).unwrap()
}

/// A listener on `addr`, and with `webtransport` a UDP socket on its address and port number:
/// for an edge that runs in-process, as tests run it. With port 0 the UDP port of the number the
/// kernel picked may be taken: then both are bound again, up to [`PORT_TRIES`] times.
fn bind_both(
    addr: SocketAddr,
    webtransport: WebTransport,
) -> Result<(std::net::TcpListener, Option<std::net::UdpSocket>)> {
    let mut tries = 0;
    loop {
        tries += 1;
        let listener = std::net::TcpListener::bind(addr)?;
        if webtransport == WebTransport::Off {
            return Ok((listener, None));
        }
        let bound = listener.local_addr()?;
        match std::net::UdpSocket::bind(bound) {
            Ok(udp) => return Ok((listener, Some(udp))),
            Err(_) if addr.port() == 0 && tries < PORT_TRIES => {}
            Err(e) => {
                return Err(e).with_context(|| format!("binding UDP {bound} for WebTransport"));
            }
        }
    }
}
