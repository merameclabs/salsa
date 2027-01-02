//! `salsa dialer`: the only process that opens connections to targets.
//!
//! The supervisor sends it a `Bind` for each adapter: the session's dial socket, bound to one
//! target name. The adapter asks `Dial` and names no address. The dialer resolves the target,
//! checks every address against the destination policy ([`policy`]), and connects only to
//! addresses it checked; the binding's first successful resolution is pinned, so a DNS change
//! can't redirect a later dial. The connected socket travels to the adapter over `SCM_RIGHTS`.
//!
//! Its targets come from the inventory: each `Dial` opens `salsa.db`
//! read-only, reads the binding's target's host and port from `targets`, and closes it (on
//! Postgres, `[store] url`, it keeps one read-only connection for its reads: [`Inventory`]). It reads
//! no other table but `clients`' and `client_shells`' marks, never creates the file, and holds no
//! secret. A later `Dial` whose row's host or port differs from the pinned one is denied. From
//! `--config` it reads `[dialer]`, `[sandboxes]` and `[guacamole_json]`'s lists.
//!
//! An agent's sandbox target is a row with an `owner`: its addresses must
//! also pass `[sandboxes]`' allow-list ([`allow`]), checked at the binding's first resolution (each
//! resume of a session makes a new binding, which resolves and checks again), and once its
//! `expires_at` has passed it is denied. Each `Bind` names the owner the edge read for the target
//! (empty for any other target): a row whose owner differs, because another principal registered
//! the name after the edge read it, is denied, so no session carries one principal's credentials
//! to another's address. A JSON sign-in's target is such a row too, whose
//! owner is the sign-in (`gj-…`): its addresses pass `[guacamole_json]`'s `domains` and `cidrs`
//! instead, by the same rules, and it is denied once the sign-in has ended.
//!
//! A vnc target reached through the Salsa client has no address: the same read
//! of `targets` says so (a row of `clients` names it), and the dialer asks the edge for the
//! client's stream on the client streams' channel, which the edge sent it on its egress socket
//! ([`dial_client`]). The edge holds the client's link; the adapter gets the stream's socket as it
//! gets a connected one. Its empty host and port 0 are pinned as an address is: a session that
//! began on an address is denied once the target is a client's, and the other way round. An ssh
//! target reached through a client target's client reads as a client row too
//! (a row of `client_shells`), whose host names that client target: the dialer asks the edge for
//! a stream to its computer's sshd on that target's link, and pins the name as a host. For a
//! client target's files the adapter asks `Files`, and the dialer asks the edge for a stream to
//! that client's own file server, under the same pin; any other target has none.
//!
//! An rdp target's adapter may also ask `Kdc`: the dialer reads the target's
//! `rdp_kdc` from the inventory the same way, and dials its host and port under the same policy,
//! with a pin of its own beside the target's.
//!
//! It is also the edge's egress proxy ([`egress`]): the supervisor sends it the egress socket in
//! `ToDialer::Egress`, and the edge asks it there for connections to what Salsa itself reaches:
//! the hosts of Client ID Metadata Documents, LLM providers, push services, chat platforms, the
//! mail server and the instance's other nodes, each under rules of its own.

use std::net::{IpAddr, SocketAddr};
use std::os::fd::{AsFd, OwnedFd};
use std::path::PathBuf;
use std::pin::Pin;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use salsa_ipc::clients::{ClientReply, ClientRequest};
use salsa_ipc::dial::{DialError, DialReply, DialRequest, FromDialer, ToDialer};
use salsa_ipc::{Channel, IpcSocket};

use salsa_control::Store;
use salsa_control::inventory::Address;
use salsa_control::store::Location;

use salsa_config::config::Config;

pub mod egress;
pub mod sandbox;

pub use salsa_config::dial::{allow, policy};

use policy::Policy;

/// How long a whole dial may take, every address included, a pause of the whole VM not counted.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// `salsa dialer`'s command line.
#[derive(Debug, Clone)]
pub struct Options {
    /// The supervisor's pid.
    pub parent: u32,
    /// The listener's address: the `salsa` rule's.
    pub own: SocketAddr,
    pub config: Option<PathBuf>,
    /// Where `salsa.db` is.
    pub state_dir: PathBuf,
    /// Allows loopback destinations, as `[dialer] allow_loopback` does.
    pub dev: bool,
}

/// Runs the dialer: fd 3 is its channel to the supervisor. `init_logging` sets up logging once
/// the process has taken its fds.
pub fn main(options: Options, init_logging: impl FnOnce()) -> ExitCode {
    use salsa_ipc::inherit;
    if let Err(e) = inherit::start(options.parent, &[3]) {
        eprintln!("salsa dialer: {e}");
        return ExitCode::FAILURE;
    }
    let channel = match inherit::claim(&[3]) {
        Ok(mut fds) => fds.remove(0),
        Err(e) => {
            eprintln!("salsa dialer: taking the inherited fd: {e}");
            return ExitCode::FAILURE;
        }
    };
    init_logging();
    match run(options, channel) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("the dialer: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(options: Options, channel: OwnedFd) -> Result<()> {
    let mut store = None;
    let (allow_loopback, sandboxes, guacamole_json, push_services, chat_services, mail_server) =
        match &options.config {
            Some(path) => {
                let config = Config::load_targets(path)?;
                store = config.store.location.clone();
                let push = config
                    .push_services
                    .iter()
                    .map(|s| (s.host.clone(), s.port))
                    .collect();
                // The chats' stand-ins.
                let chat = config
                    .teams
                    .iter()
                    .filter_map(|t| t.bot_framework.as_ref())
                    .chain(config.slack.iter().filter_map(|s| s.api.as_ref()))
                    .chain(config.discord.iter().filter_map(|d| d.api.as_ref()))
                    .map(|s| (s.host.clone(), s.port))
                    .collect();
                let mail = config.smtp.as_ref().map(|m| (m.host.clone(), m.port));
                let json = config
                    .guacamole_json
                    .map(|j| j.destinations)
                    .unwrap_or_default();
                (
                    config.allow_loopback,
                    config.sandboxes,
                    json,
                    push,
                    chat,
                    mail,
                )
            }
            None => (
                false,
                allow::Sandboxes::default(),
                allow::Sandboxes::default(),
                Vec::new(),
                Vec::new(),
                None,
            ),
        };
    let loopback = options.dev || allow_loopback;
    tracing::info!(
        "dialer policy loopback={} sandbox_domains={} sandbox_cidrs={} guacamole_json_domains={} \
         guacamole_json_cidrs={}",
        if loopback { "allowed" } else { "denied" },
        sandboxes.domains.len(),
        sandboxes.cidrs.len(),
        guacamole_json.domains.len(),
        guacamole_json.cidrs.len()
    );
    // The store: `[store] path`'s or `url`'s, or the state directory's.
    let store = salsa_config::store::store_location(&options.state_dir, store.as_ref())?;
    let dialer = Arc::new(Dialer {
        store: Arc::new(Inventory::new(store)),
        policy: Policy::new(vec![options.own], loopback)
            .with_sandboxes(sandboxes)
            .with_guacamole_json(guacamole_json),
        resolver: Box::new(System),
        push_services,
        push_egress: egress::Egress::new(vec![options.own], Box::new(System)),
        chat_services,
        chat_egress: egress::Egress::new(vec![options.own], Box::new(System)),
        mail_server,
        clients: std::sync::Mutex::new(None),
    });
    let egress = Arc::new(egress::Egress::new(vec![options.own], Box::new(System)));
    // While this is the only thread, before anything a peer sends is read.
    match sandbox::profile(dialer.store.location.file()).and_then(|p| p.apply()) {
        Ok(applied) => applied.log(None),
        Err(e) => anyhow::bail!("the sandbox: {e}"),
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let channel = IpcSocket::from_owned(channel)?;
        channel
            .hello(Channel::Dialer)
            .await
            .context("the dialer channel")?;
        channel.send(&FromDialer::Ready).await?;
        // Until the supervisor closes the channel: then it is stopping.
        while let Some((message, fds)) = channel.recv_fds::<ToDialer>().await? {
            let Some(socket) = fds.into_iter().next() else {
                continue;
            };
            match message {
                ToDialer::Bind {
                    session,
                    target,
                    owner,
                } => {
                    let bound = Binding::new(&target).with_owner(&owner);
                    tokio::spawn(binding(dialer.clone(), session, target, bound, socket));
                }
                ToDialer::BindAddress {
                    session,
                    host,
                    port,
                } => {
                    let label = format!("{host}:{port}");
                    let bound = Binding::address(&host, port);
                    tokio::spawn(binding(dialer.clone(), session, label, bound, socket));
                }
                ToDialer::Egress => {
                    tokio::spawn(egress::serve(egress.clone(), dialer.clone(), socket));
                }
            }
        }
        anyhow::Ok(())
    })?;
    runtime.shutdown_timeout(Duration::from_millis(100));
    Ok(())
}

/// Resolves a host name to addresses: the system resolver, or a test's stub.
pub trait Resolve: Send + Sync {
    fn resolve<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> Pin<Box<dyn Future<Output = std::io::Result<Vec<SocketAddr>>> + Send + 'a>>;
}

/// `getaddrinfo`, in tokio's blocking pool.
struct System;

impl Resolve for System {
    fn resolve<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> Pin<Box<dyn Future<Output = std::io::Result<Vec<SocketAddr>>> + Send + 'a>> {
        Box::pin(async move { Ok(tokio::net::lookup_host((host, port)).await?.collect()) })
    }
}

/// Dials the LLM provider `name` for the edge's egress (Agents in the app): its base URL read from the
/// inventory now, resolved, every address checked by the targets' destination policy (one denied
/// address denies the dial), and the first that connects within [`CONNECT_TIMEOUT`].
pub async fn dial_provider(
    dialer: &Dialer,
    name: &str,
) -> Result<(OwnedFd, SocketAddr), egress::Refusal> {
    use salsa_ipc::egress::EgressError;
    let refuse = |code, message: String| egress::Refusal {
        code,
        message,
        address: None,
    };
    let (inventory, n) = (dialer.store.clone(), name.to_owned());
    let row = tokio::task::spawn_blocking(move || -> Result<Option<String>> {
        Ok(inventory
            .read(|store| store.provider_base_url(&n))?
            .flatten())
    })
    .await
    .unwrap_or_else(|e| Err(e.into()))
    .map_err(|e| refuse(EgressError::Denied, format!("reading the inventory: {e:#}")))?;
    let Some(base_url) = row else {
        return Err(refuse(
            EgressError::Denied,
            format!("the dialer has no provider named {name}"),
        ));
    };
    let url = salsa_control::providers::parse_base_url(&base_url)
        .map_err(|e| refuse(EgressError::InvalidHost, e))?;
    dial_named(dialer, &url.host, url.port).await
}

/// Dials a host the operator named (an LLM provider's, a listed push service's): resolved, every
/// address checked by the targets' destination policy (one denied address denies the dial), and
/// the first that connects within [`CONNECT_TIMEOUT`].
pub async fn dial_named(
    dialer: &Dialer,
    host: &str,
    port: u16,
) -> Result<(OwnedFd, SocketAddr), egress::Refusal> {
    use salsa_ipc::egress::EgressError;
    let refuse = |code, message: String| egress::Refusal {
        code,
        message,
        address: None,
    };
    let addrs = dialer
        .resolver
        .resolve(host, port)
        .await
        .map_err(|e| refuse(EgressError::Unresolvable, format!("{host}: {e}")))?;
    if addrs.is_empty() {
        return Err(refuse(
            EgressError::Unresolvable,
            format!("{host} has no address"),
        ));
    }
    let interfaces = dialer
        .policy
        .host_addresses()
        .map_err(|e| refuse(EgressError::Denied, e))?;
    let mut checked = Vec::with_capacity(addrs.len());
    for addr in addrs {
        match dialer.policy.check_with(addr, &interfaces) {
            Ok(addr) => checked.push(addr),
            Err(rule) => {
                return Err(egress::Refusal {
                    code: EgressError::Denied,
                    message: format!(
                        "{host}:{port}: the destination policy denies {} ({})",
                        addr.ip(),
                        rule.as_str()
                    ),
                    address: Some(addr.ip()),
                });
            }
        }
    }
    first_connected(checked, CONNECT_TIMEOUT, connect_nodelay)
        .await
        .map_err(|missed| {
            refuse(
                EgressError::Unreachable,
                format!("{host}:{port}: {}", missed.text("timed out")),
            )
        })
}

/// Why no address connected.
#[derive(Debug, PartialEq, Eq)]
pub enum Missed {
    /// There was none to try.
    NoAddress,
    /// Each failed: the last one's failure.
    Failed(String),
    /// The limit ran out.
    TimedOut,
}

impl Missed {
    /// What a refusal says, with `timed_out` for the limit's end.
    pub fn text(self, timed_out: &str) -> String {
        match self {
            Missed::NoAddress => "no address".into(),
            Missed::Failed(failure) => failure,
            Missed::TimedOut => timed_out.into(),
        }
    }
}

/// Tries each of `addrs` in turn until one connects (`attempt`'s `Ok`), all within `limit` of the
/// time the dialer ran: a pause of the whole VM isn't the address's silence (`salsa_ipc::pause`),
/// so a connect under way when the VM stops connects when it runs again.
pub async fn first_connected<T, F>(
    addrs: impl IntoIterator<Item = SocketAddr>,
    limit: Duration,
    mut attempt: impl FnMut(SocketAddr) -> F,
) -> Result<(T, SocketAddr), Missed>
where
    F: Future<Output = Result<T, String>>,
{
    let mut deadline = salsa_ipc::pause::Deadline::after(limit);
    let mut missed = Missed::NoAddress;
    for addr in addrs {
        match deadline.within(attempt(addr)).await {
            Ok(Ok(connected)) => return Ok((connected, addr)),
            Ok(Err(failure)) => missed = Missed::Failed(failure),
            Err(salsa_ipc::pause::Elapsed) => return Err(Missed::TimedOut),
        }
    }
    Err(missed)
}

/// Connects to `addr`: the socket with `TCP_NODELAY`, or what failed.
pub async fn connect_nodelay(addr: SocketAddr) -> Result<OwnedFd, String> {
    let tcp = tokio::net::TcpStream::connect(addr)
        .await
        .map_err(|e| format!("{addr}: {e}"))?;
    tcp.set_nodelay(true)
        .and_then(|()| tcp.into_std())
        .map(OwnedFd::from)
        .map_err(|e| e.to_string())
}

/// Dials a push subscription's endpoint: a push service the config lists as
/// [`dial_named`] does (the operator named it), and any other host by the egress's rules, as a
/// CIMD host (a person named it: public addresses alone), counted against a rate limit of the
/// pushes' own.
pub async fn dial_push(
    dialer: &Dialer,
    host: &str,
    port: u16,
) -> Result<(OwnedFd, SocketAddr), egress::Refusal> {
    if dialer.listed_push_service(host, port) {
        dial_named(dialer, host, port).await
    } else {
        dialer.push_egress.dial(host, port).await
    }
}

/// Dials a chat platform's host: the stand-in `[teams] bot_framework` names as
/// [`dial_named`] does (the operator named it), and any other host by the egress's rules (public
/// addresses alone: the Bot Framework's service URL comes in a request), counted against a rate
/// limit of the chats' own.
pub async fn dial_chat(
    dialer: &Dialer,
    host: &str,
    port: u16,
) -> Result<(OwnedFd, SocketAddr), egress::Refusal> {
    if dialer.listed_chat_service(host, port) {
        dial_named(dialer, host, port).await
    } else {
        dialer.chat_egress.dial(host, port).await
    }
}

/// Dials the mail server: `[smtp]`'s host and port, or when the config names
/// none, those of the mail server an admin set in the app, read from the inventory now,
/// as a provider's base URL is; as [`dial_named`]
/// does (the operator named it). With neither, refused: the edge names no other.
pub async fn dial_mail(dialer: &Dialer) -> Result<(OwnedFd, SocketAddr), egress::Refusal> {
    use salsa_ipc::egress::EgressError;
    let refuse = |message: String| egress::Refusal {
        code: EgressError::Denied,
        message,
        address: None,
    };
    if let Some((host, port)) = &dialer.mail_server {
        return dial_named(dialer, host, *port).await;
    }
    let inventory = dialer.store.clone();
    let row = tokio::task::spawn_blocking(move || -> Result<Option<(String, u16)>> {
        Ok(inventory
            .read(|store| {
                Ok(store
                    .mail_server()?
                    .map(|m| (m.settings.host, m.settings.port)))
            })?
            .flatten())
    })
    .await
    .unwrap_or_else(|e| Err(e.into()))
    .map_err(|e| refuse(format!("reading the inventory: {e:#}")))?;
    match row {
        Some((host, port)) => dial_named(dialer, &host, port).await,
        None => Err(refuse(
            "no mail server is set: neither the config's [smtp] nor the app's".into(),
        )),
    }
}

/// Dials the node `name` of this instance for the edge's relay: its address read
/// from the store's `nodes` now, resolved, and the first that connects within
/// [`egress::EGRESS_CONNECT_TIMEOUT`]. No policy applies: a node's row is the store's, as a target's is, and the
/// relay checks the node it reached by its key before it sends anything. A node the store doesn't
/// have, or that is gone, is refused `unreachable`.
pub async fn dial_node(
    dialer: &Dialer,
    name: &str,
) -> Result<(OwnedFd, SocketAddr), egress::Refusal> {
    use salsa_ipc::egress::EgressError;
    let refuse = |code, message: String| egress::Refusal {
        code,
        message,
        address: None,
    };
    let (inventory, n) = (dialer.store.clone(), name.to_owned());
    let row = tokio::task::spawn_blocking(move || -> Result<Option<(String, bool)>> {
        Ok(inventory
            .read(|store| Ok(store.node(&n)?.map(|node| (node.address, node.gone))))?
            .flatten())
    })
    .await
    .unwrap_or_else(|e| Err(e.into()))
    .map_err(|e| {
        refuse(
            EgressError::Unreachable,
            format!("reading the store: {e:#}"),
        )
    })?;
    let address = match row {
        Some((address, false)) => address,
        Some((_, true)) => {
            return Err(refuse(
                EgressError::Unreachable,
                format!("the node {name} is gone"),
            ));
        }
        None => {
            return Err(refuse(
                EgressError::Unreachable,
                format!("the instance has no node named {name}"),
            ));
        }
    };
    let (host, port) = address
        .rsplit_once(':')
        .and_then(|(host, port)| Some((host.trim_matches(['[', ']']), port.parse::<u16>().ok()?)))
        .ok_or_else(|| {
            refuse(
                EgressError::InvalidHost,
                format!("the node {name}'s address {address:?} isn't HOST:PORT"),
            )
        })?;
    let addrs = dialer
        .resolver
        .resolve(host, port)
        .await
        .map_err(|e| refuse(EgressError::Unresolvable, format!("{host}: {e}")))?;
    first_connected(addrs, egress::EGRESS_CONNECT_TIMEOUT, connect_nodelay)
        .await
        .map_err(|missed| {
            refuse(
                EgressError::Unreachable,
                format!("the node {name} at {address}: {}", missed.text("timed out")),
            )
        })
}

/// The dialer's reads of the inventory. On SQLite each opens the file read-only and closes it
/// (a file's handle costs nothing, and the dialer keeps no lock); on Postgres one read-only
/// connection is kept for them all, so that a dial costs no login and a node holds one connection
/// for its dialer, whatever it dials. A lost one (it failed, or Postgres closed it while it sat
/// idle) is dropped: the next read connects anew.
pub struct Inventory {
    location: Location,
    kept: std::sync::Mutex<Option<Store>>,
}

impl Inventory {
    pub fn new(location: Location) -> Self {
        Self {
            location,
            kept: std::sync::Mutex::new(None),
        }
    }

    /// `f` on the store, read-only: `None` when it holds no store yet. It blocks.
    pub fn read<T>(&self, f: impl FnOnce(&Store) -> Result<T>) -> Result<Option<T>> {
        let Location::Postgres(_) = &self.location else {
            return match Store::open_at_read_only(&self.location)? {
                Some(store) => f(&store).map(Some),
                None => Ok(None),
            };
        };
        let mut kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
        let store = match kept.take().filter(|store| !store.is_lost()) {
            Some(store) => store,
            None => match Store::open_at_read_only(&self.location)? {
                Some(store) => store,
                None => return Ok(None),
            },
        };
        let result = f(&store);
        if !store.is_lost() {
            *kept = Some(store);
        }
        result.map(Some)
    }
}

/// What every binding shares.
pub struct Dialer {
    /// The inventory's store: `salsa.db` in the state directory, or `[store] path` or `url`.
    store: Arc<Inventory>,
    policy: Policy,
    resolver: Box<dyn Resolve>,
    /// `[notify] push_services`' hosts and ports: an `EgressRequest::Push` to one
    /// is dialed by the destination policy, as a provider is.
    push_services: Vec<(String, u16)>,
    /// The egress's rules for a push subscription's endpoint the config doesn't list, with a rate
    /// limit apart from the CIMD fetches' ([`dial_push`]).
    push_egress: egress::Egress,
    /// `[teams] bot_framework`'s, `[slack] api`'s and `[discord] api`'s hosts and ports:
    /// an `EgressRequest::Chat` to one is dialed by the
    /// destination policy.
    chat_services: Vec<(String, u16)>,
    /// The egress's rules for every other chat host, with a rate limit of their own
    /// ([`dial_chat`]).
    chat_egress: egress::Egress,
    /// `[smtp]`'s host and port: what an `EgressRequest::Mail` dials, by the
    /// destination policy ([`dial_mail`]); with none, the app's mail server's, from the inventory.
    mail_server: Option<(String, u16)>,
    /// The client streams' channel, once the edge has sent it: where a client
    /// target's dial asks the edge for its stream ([`dial_client`]).
    clients: std::sync::Mutex<Option<Arc<IpcSocket>>>,
}

impl Dialer {
    /// Takes the client streams' channel, and says hello on it.
    pub fn take_clients(self: &Arc<Self>, channel: OwnedFd) {
        let dialer = self.clone();
        tokio::spawn(async move {
            let socket = match IpcSocket::from_owned(channel) {
                Ok(socket) => socket,
                Err(e) => {
                    tracing::warn!("the client streams' socket: {e}");
                    return;
                }
            };
            if let Err(e) = socket.hello(Channel::Clients).await {
                tracing::warn!("the client streams' hello: {e}");
                return;
            }
            *dialer.clients.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(socket));
        });
    }

    /// Whether `host:port` is the chat stand-in the config names.
    pub fn listed_chat_service(&self, host: &str, port: u16) -> bool {
        self.chat_services
            .iter()
            .any(|(h, p)| *p == port && h.eq_ignore_ascii_case(host))
    }

    /// Whether `host:port` is a push service the config lists.
    pub fn listed_push_service(&self, host: &str, port: u16) -> bool {
        self.push_services
            .iter()
            .any(|(h, p)| *p == port && h.eq_ignore_ascii_case(host))
    }
}

/// A failed dial: the reply's code and message, and what the log says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub code: DialError,
    pub message: String,
    /// For `Denied` by the policy: the address and the rule.
    pub denied: Option<(IpAddr, policy::Rule)>,
}

/// One adapter's binding: its target, and the addresses pinned by its first resolution, with
/// the host and port they resolved.
pub struct Binding {
    target: String,
    /// The owner the edge read for the target: a sandbox target's, or
    /// empty. A row with another owner isn't the target the session opened, and is denied.
    owner: String,
    pinned: Option<Pinned>,
    /// The target's KDC's pin: independent of the target's, with the same rule.
    kdc_pinned: Option<Pinned>,
    /// The session host a `SessionHost` dial asked for, by the name its
    /// broker gave, and its pin: one host a binding, with the same rule as the target's.
    session_host: Option<String>,
    host_pinned: Option<Pinned>,
    /// The host and port an admin named for a fetch, dialed instead of a
    /// target's (`target` is empty). It has no KDC.
    address: Option<(String, u16)>,
}

/// What a dial reaches: the binding's target, its KDC, or one of its session hosts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dest {
    Target,
    Kdc,
    /// The session host behind the target's broker that [`Binding::session_host`] names.
    SessionHost,
}

impl Dest {
    /// A KDC's messages name it, and a session host's.
    fn label(self) -> &'static str {
        match self {
            Dest::Target => "",
            Dest::Kdc => "the KDC ",
            Dest::SessionHost => "the session host ",
        }
    }
}

struct Pinned {
    host: String,
    port: u16,
    addrs: Vec<SocketAddr>,
}

impl Binding {
    pub fn new(target: &str) -> Self {
        Self {
            target: target.to_owned(),
            owner: String::new(),
            pinned: None,
            kdc_pinned: None,
            session_host: None,
            host_pinned: None,
            address: None,
        }
    }

    /// A fetch's binding: `host` and `port`, under the destination policy as a
    /// target's address is.
    pub fn address(host: &str, port: u16) -> Self {
        Self {
            address: Some((host.to_owned(), port)),
            ..Self::new("")
        }
    }

    /// The binding of a target whose owner the edge read as `owner`.
    pub fn with_owner(mut self, owner: &str) -> Self {
        owner.clone_into(&mut self.owner);
        self
    }

    /// The checked addresses to connect to, in the resolver's order: the pinned ones, or a new
    /// resolution, checked and then pinned.
    #[cfg(test)]
    pub async fn addresses(&mut self, dialer: &Dialer) -> Result<Vec<SocketAddr>, Failure> {
        let (host, port, sandbox) = self.host_port(dialer, Dest::Target).await?;
        self.addresses_of(dialer, Dest::Target, &host, port, sandbox)
            .await
    }

    /// The KDC's checked addresses, as [`Binding::addresses`] the target's.
    #[cfg(test)]
    pub async fn kdc_addresses(&mut self, dialer: &Dialer) -> Result<Vec<SocketAddr>, Failure> {
        let (host, port, _) = self.host_port(dialer, Dest::Kdc).await?;
        self.addresses_of(dialer, Dest::Kdc, &host, port, false)
            .await
    }

    /// `sandbox`: the target is an agent's sandbox target, so the allow-list applies too.
    async fn addresses_of(
        &mut self,
        dialer: &Dialer,
        dest: Dest,
        host: &str,
        port: u16,
        sandbox: bool,
    ) -> Result<Vec<SocketAddr>, Failure> {
        let label = dest.label();
        let slot = match dest {
            Dest::Target => &mut self.pinned,
            Dest::Kdc => &mut self.kdc_pinned,
            Dest::SessionHost => &mut self.host_pinned,
        };
        if let Some(pinned) = &*slot {
            if pinned.host != host || pinned.port != port {
                return Err(changed(&self.target, dest));
            }
            return Ok(pinned.addrs.clone());
        }
        let resolved = match host.parse::<IpAddr>() {
            Ok(ip) => vec![SocketAddr::new(ip, port)],
            Err(_) => match dialer.resolver.resolve(host, port).await {
                Ok(addrs) if !addrs.is_empty() => addrs,
                Ok(_) => return Err(unresolvable(label, host, port, "no addresses")),
                Err(e) => return Err(unresolvable(label, host, port, &e.to_string())),
            },
        };
        let host_addresses = dialer.policy.host_addresses().map_err(|e| Failure {
            code: DialError::Denied,
            message: format!("the dialer can't read the host's addresses: {e}"),
            denied: None,
        })?;
        let checked = if sandbox {
            dialer
                .policy
                .check_owned_all_with(&self.owner, host, &resolved, &host_addresses)
        } else {
            dialer.policy.check_all_with(&resolved, &host_addresses)
        };
        match checked {
            Ok(checked) => {
                *slot = Some(Pinned {
                    host: host.to_owned(),
                    port,
                    addrs: checked.clone(),
                });
                Ok(checked)
            }
            Err((ip, rule)) => Err(Failure {
                code: DialError::Denied,
                message: format!(
                    "{label}{host}:{port}: the destination policy denies {ip} ({})",
                    rule.as_str()
                ),
                denied: Some((ip, rule)),
            }),
        }
    }

    /// [`Binding::row`] without whether the target is a client's.
    #[cfg(test)]
    async fn host_port(&self, dialer: &Dialer, dest: Dest) -> Result<(String, u16, bool), Failure> {
        self.row(dialer, dest)
            .await
            .map(|(host, port, sandbox, _)| (host, port, sandbox))
    }

    /// The host and port of the target, or of its KDC (tcp's default port
    /// 88, https's 443), read from the inventory now: a read-only open of `salsa.db`, one query of
    /// `targets`, and a close, in the blocking pool. With whether the target is a sandbox target,
    /// which is denied once it has expired, and whether it is reached through the Salsa
    /// client, which has no address to dial.
    async fn row(&self, dialer: &Dialer, dest: Dest) -> Result<(String, u16, bool, bool), Failure> {
        if let Some((host, port)) = &self.address {
            return match dest {
                Dest::Target => Ok((host.clone(), *port, false, false)),
                Dest::Kdc | Dest::SessionHost => Err(Failure {
                    code: DialError::Denied,
                    message: format!(
                        "a fetch from {host}:{port} has no {}",
                        if dest == Dest::Kdc {
                            "KDC"
                        } else {
                            "session host"
                        }
                    ),
                    denied: None,
                }),
            };
        }
        if dest == Dest::SessionHost {
            return self.session_host_row(dialer).await;
        }
        let (inventory, name) = (dialer.store.clone(), self.target.clone());
        // `Some(None)`: the target names no KDC.
        let row = tokio::task::spawn_blocking(move || -> Result<Option<Option<Address>>> {
            Ok(inventory.read(|store| Ok(match dest {
                Dest::Target | Dest::SessionHost => store.target_address(&name)?.map(Some),
                Dest::Kdc => store.target_kdc(&name)?.map(|kdc| {
                    salsa_control::rdp_login::parse_kdc(&kdc).map(|url| Address {
                        host: url.host,
                        port: url.port,
                        sandbox: None,
                        client: false,
                    })
                }),
            }))?
            .flatten())
        })
        .await
        .unwrap_or_else(|e| Err(e.into()))
        .unwrap_or_else(|e| {
            tracing::warn!(target = %self.target, error = %format!("{e:#}"), "reading the inventory failed");
            None
        });
        let denied = |message| Failure {
            code: DialError::Denied,
            message,
            denied: None,
        };
        let owner = |a: &Address| {
            a.sandbox
                .as_ref()
                .map_or("", |s| s.owner.as_str())
                .to_owned()
        };
        match row {
            // Another principal registered the name since the edge read it: not this session's
            // target, whose credentials and held values the adapter carries.
            Some(Some(address)) if dest == Dest::Target && owner(&address) != self.owner => {
                Err(denied(format!(
                    "the target {} isn't the one this session opened: it was registered again",
                    self.target
                )))
            }
            Some(Some(Address {
                sandbox: Some(sandbox),
                ..
            })) if sandbox.expires_at <= salsa_control::store::now() => Err(denied(format!(
                "the sandbox target {} has expired",
                self.target
            ))),
            Some(Some(address)) => Ok((
                address.host,
                address.port,
                address.sandbox.is_some(),
                address.client,
            )),
            Some(None) => Err(denied(format!("the target {} names no KDC", self.target))),
            None => Err(denied(format!(
                "the dialer has no target named {}",
                self.target
            ))),
        }
    }

    /// The session host's host and port: the target's row lists a host by
    /// the name the adapter asked for, which its broker gave, else the dial is denied. The name
    /// is matched without case; the row's own spelling is what is resolved.
    async fn session_host_row(
        &self,
        dialer: &Dialer,
    ) -> Result<(String, u16, bool, bool), Failure> {
        let denied = |message| Failure {
            code: DialError::Denied,
            message,
            denied: None,
        };
        let asked = self.session_host.clone().unwrap_or_default();
        let (inventory, name) = (dialer.store.clone(), self.target.clone());
        let hosts = tokio::task::spawn_blocking(move || {
            inventory
                .read(|store| store.target_session_hosts(&name))
                .map(Option::flatten)
        })
        .await
        .unwrap_or_else(|e| Err(e.into()))
        .unwrap_or_else(|e| {
            tracing::warn!(target = %self.target, error = %format!("{e:#}"), "reading the inventory failed");
            None
        });
        let Some(hosts) = hosts else {
            return Err(denied(format!(
                "the dialer has no target named {}",
                self.target
            )));
        };
        match salsa_control::rdp_session_hosts::find(&hosts, &asked) {
            Some(h) => Ok((h.host.clone(), h.port, false, false)),
            None => Err(denied(format!(
                "the target {} lists no session host {}: a broker's redirect is followed only to \
                 its session hosts",
                self.target,
                asked.escape_default()
            ))),
        }
    }

    /// Pins a client's row: its empty host and port 0, or an ssh target's computer and port 0. A
    /// session that began on an address isn't carried to a client, nor one that began on a client
    /// to an address or another computer.
    fn pin_client(&mut self, host: &str, port: u16) -> Result<(), Failure> {
        match &self.pinned {
            Some(pinned) if pinned.host != host || pinned.port != port => {
                Err(changed(&self.target, Dest::Target))
            }
            Some(_) => Ok(()),
            None => {
                self.pinned = Some(Pinned {
                    host: host.to_owned(),
                    port,
                    addrs: Vec::new(),
                });
                Ok(())
            }
        }
    }

    /// A stream to the file server of the Salsa client of the binding's target: denied for a
    /// target that isn't a client's own, an ssh target through one too.
    async fn dial_files(
        &mut self,
        dialer: &Dialer,
        session: &str,
    ) -> Result<(OwnedFd, SocketAddr), Failure> {
        let (host, port, _, client) = self.row(dialer, Dest::Target).await?;
        if !client || !host.is_empty() {
            return Err(Failure {
                code: DialError::Denied,
                message: format!(
                    "{} isn't a Salsa client's: it has no file server",
                    self.target
                ),
                denied: None,
            });
        }
        self.pin_client(&host, port)?;
        let request = ClientRequest::OpenFiles {
            target: self.target.clone(),
            session: session.to_owned(),
        };
        dial_client(dialer, &self.target, request).await
    }

    /// Dials the binding's target, its KDC or its session host: the connected socket and its
    /// peer.
    async fn dial(
        &mut self,
        dialer: &Dialer,
        dest: Dest,
        session: &str,
    ) -> Result<(OwnedFd, SocketAddr), Failure> {
        let (host, port, sandbox, client) = self.row(dialer, dest).await?;
        if client {
            self.pin_client(&host, port)?;
            let (target, session) = (self.target.clone(), session.to_owned());
            let request = if host.is_empty() {
                ClientRequest::Open { target, session }
            } else {
                ClientRequest::OpenShell {
                    computer: host,
                    target,
                    session,
                }
            };
            return dial_client(dialer, &self.target, request).await;
        }
        let addrs = self
            .addresses_of(dialer, dest, &host, port, sandbox)
            .await?;
        let label = dest.label();
        let unreachable =
            |host: &str, port: u16, error: &str| unreachable(label, host, port, error);
        let (host, port) = (host.as_str(), port);
        // The checked addresses, never the name: a DNS change can't redirect this.
        let connected = first_connected(addrs, CONNECT_TIMEOUT, |addr| async move {
            let tcp = tokio::net::TcpStream::connect(addr)
                .await
                .map_err(|e| e.to_string())?;
            // `into_std` keeps O_NONBLOCK, which travels with the socket. A socket that connected
            // and can't be readied ends the dial.
            Ok(tcp.set_nodelay(true).and_then(|()| tcp.into_std()))
        })
        .await;
        match connected {
            Ok((Ok(std), addr)) => Ok((OwnedFd::from(std), addr)),
            Ok((Err(e), _)) => Err(unreachable(host, port, &e.to_string())),
            Err(missed) => Err(unreachable(host, port, &missed.text("timed out"))),
        }
    }
}

/// How long a client target's dial waits for the edge's answer: the edge's own wait for the
/// client's stream, and a margin.
pub const CLIENT_TIMEOUT: Duration = Duration::from_secs(15);

/// Dials a Salsa client for `target`'s session: asks the edge, on the client streams' channel, for
/// the stream `request` says, with a socket of the request's own for the answer.
async fn dial_client(
    dialer: &Dialer,
    target: &str,
    request: ClientRequest,
) -> Result<(OwnedFd, SocketAddr), Failure> {
    let failed = |message: String| Failure {
        code: DialError::Unreachable,
        message,
        denied: None,
    };
    let channel = dialer
        .clients
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or_else(|| {
            failed(format!(
                "{target}: the edge's Salsa clients aren't reachable"
            ))
        })?;
    let (ours, theirs) =
        salsa_ipc::raw_pair().map_err(|e| failed(format!("{target}: a socket: {e}")))?;
    channel
        .send_fds(&request, &[theirs.as_fd()])
        .await
        .map_err(|e| failed(format!("{target}: asking the edge: {e}")))?;
    drop(theirs);
    let reply =
        IpcSocket::from_owned(ours).map_err(|e| failed(format!("{target}: a socket: {e}")))?;
    match tokio::time::timeout(CLIENT_TIMEOUT, reply.recv_fds::<ClientReply>()).await {
        Ok(Ok(Some((ClientReply::Opened { peer }, fds)))) => fds
            .into_iter()
            .next()
            .map(|fd| (fd, peer))
            .ok_or_else(|| failed(format!("{target}: the edge sent no stream"))),
        Ok(Ok(Some((ClientReply::Refused { message }, _)))) => Err(failed(message)),
        Ok(Ok(None)) => Err(failed(format!("{target}: the edge didn't answer"))),
        Ok(Err(e)) => Err(failed(format!("{target}: the edge's answer: {e}"))),
        Err(_) => Err(failed(format!(
            "{target}: the Salsa client didn't answer in time"
        ))),
    }
}

/// The refusal of a dial whose target, or KDC, isn't the one its session's first dial pinned.
fn changed(target: &str, dest: Dest) -> Failure {
    let what = match dest {
        Dest::Target => format!("the target {target}"),
        Dest::Kdc => format!("the target {target}'s KDC"),
        Dest::SessionHost => format!("the target {target}'s session host"),
    };
    Failure {
        code: DialError::Denied,
        message: format!("{what} changed since its session started"),
        denied: None,
    }
}

fn unresolvable(label: &str, host: &str, port: u16, error: &str) -> Failure {
    Failure {
        code: DialError::Unresolvable,
        message: format!("{label}{host}:{port}: can't resolve {host}: {error}"),
        denied: None,
    }
}

fn unreachable(label: &str, host: &str, port: u16, error: &str) -> Failure {
    Failure {
        code: DialError::Unreachable,
        message: format!("{label}{host}:{port}: {error}"),
        denied: None,
    }
}

/// Serves one adapter's dial socket until it closes: one `Dial` at a time. `target` names the
/// binding in the logs: its target's name, or a fetch's `HOST:PORT`.
async fn binding(
    dialer: Arc<Dialer>,
    session: String,
    target: String,
    mut binding: Binding,
    socket: OwnedFd,
) {
    let socket = match IpcSocket::from_owned(socket) {
        Ok(socket) => socket,
        Err(e) => {
            tracing::warn!(session, "the dial socket: {e}");
            return;
        }
    };
    if let Err(e) = socket.hello(Channel::Dial).await {
        tracing::debug!(session, "the dial socket's hello: {e}");
        return;
    }
    loop {
        // Whether the client's file server is asked for, rather than its desktop.
        let mut files = false;
        let dest = match socket.recv::<DialRequest>().await {
            Ok(Some(DialRequest::Dial)) => Dest::Target,
            Ok(Some(DialRequest::Kdc)) => Dest::Kdc,
            Ok(Some(DialRequest::SessionHost { host })) => {
                binding.session_host = Some(host);
                Dest::SessionHost
            }
            Ok(Some(DialRequest::Files)) => {
                files = true;
                Dest::Target
            }
            Ok(None) => return,
            Err(e) => {
                tracing::warn!(session, "the dial socket: {e}");
                return;
            }
        };
        let started = Instant::now();
        let kdc = dest == Dest::Kdc;
        let dialed = if files {
            binding.dial_files(&dialer, &session).await
        } else {
            binding.dial(&dialer, dest, &session).await
        };
        let sent = match dialed {
            Ok((tcp, peer)) => {
                // `kdc=true` on a KDC's dial only: a `None` field isn't recorded.
                tracing::info!(
                    session,
                    target,
                    addr = %peer,
                    ms = started.elapsed().as_millis() as u64,
                    kdc = kdc.then_some(true),
                    session_host = (dest == Dest::SessionHost)
                        .then(|| binding.session_host.clone())
                        .flatten(),
                    files = files.then_some(true),
                    "dialed"
                );
                let sent = socket
                    .send_fds(&DialReply::Dialed { peer }, &[tcp.as_fd()])
                    .await;
                // Our copy closes here: the adapter holds the connection now.
                drop(tcp);
                sent
            }
            Err(failure) => {
                match failure.denied {
                    Some((ip, rule)) => tracing::warn!(
                        session,
                        target,
                        addr = %ip,
                        rule = rule.as_str(),
                        kdc,
                        // The decision's own time: a denial never tries a connection first.
                        ms = started.elapsed().as_millis() as u64,
                        "dial denied"
                    ),
                    None => {
                        tracing::info!(session, target, error = %failure.message, "dial failed")
                    }
                }
                socket
                    .send(&DialReply::Failed {
                        code: failure.code,
                        message: failure.message,
                    })
                    .await
            }
        };
        if let Err(e) = sent {
            tracing::debug!(session, "the dial reply: {e}");
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// A resolver whose answers come from a list, one per call.
    struct Stub(Mutex<Vec<std::io::Result<Vec<SocketAddr>>>>);

    impl Resolve for Stub {
        fn resolve<'a>(
            &'a self,
            _host: &'a str,
            _port: u16,
        ) -> Pin<Box<dyn Future<Output = std::io::Result<Vec<SocketAddr>>> + Send + 'a>> {
            let answer = self.0.lock().unwrap().remove(0);
            Box::pin(async move { answer })
        }
    }

    /// A connect under way when the whole VM stops connects when it runs again: on a paused
    /// clock, where `advance` jumps 15 s at once as the VM's pause does, the address answers
    /// after 2 s, the pause and 2 s more, 19 s after the dial began, and the dial has it.
    #[tokio::test(start_paused = true)]
    async fn a_connect_across_a_pause_connects() {
        let addr: SocketAddr = "192.0.2.1:3389".parse().unwrap();
        let (answer, answered) = tokio::sync::oneshot::channel::<()>();
        let mut answered = Some(answered);
        let dialing = tokio::spawn(first_connected([addr], CONNECT_TIMEOUT, move |_| {
            let answered = answered.take().unwrap();
            async move { answered.await.map_err(|e| e.to_string()) }
        }));
        tokio::time::sleep(Duration::from_secs(2)).await;
        tokio::time::advance(Duration::from_secs(15)).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(!dialing.is_finished());
        answer.send(()).unwrap();
        assert_eq!(dialing.await.unwrap(), Ok(((), addr)));
    }

    /// Addresses that don't answer still end the dial at [`CONNECT_TIMEOUT`], every address
    /// included: the second has what the first left.
    #[tokio::test(start_paused = true)]
    async fn silent_addresses_end_the_dial_at_the_limit() {
        let (first, second): (SocketAddr, SocketAddr) = (
            "192.0.2.1:3389".parse().unwrap(),
            "192.0.2.2:3389".parse().unwrap(),
        );
        let started = tokio::time::Instant::now();
        let missed = first_connected([first, second], CONNECT_TIMEOUT, |addr| async move {
            if addr == first {
                tokio::time::sleep(Duration::from_secs(4)).await;
                return Err(format!("{addr}: refused"));
            }
            std::future::pending::<Result<(), String>>().await
        })
        .await;
        assert_eq!(missed, Err(Missed::TimedOut));
        assert_eq!(started.elapsed(), CONNECT_TIMEOUT);
        // Each refused: the last one's failure; none to try: no address.
        let refused = first_connected([first, second], CONNECT_TIMEOUT, |addr| async move {
            Err::<(), _>(format!("{addr}: refused"))
        })
        .await;
        assert_eq!(
            refused,
            Err(Missed::Failed("192.0.2.2:3389: refused".into()))
        );
        let none = first_connected([], CONNECT_TIMEOUT, |_| async { Ok(()) }).await;
        assert_eq!(none, Err(Missed::NoAddress));
    }

    /// A resolver that answers for `.0` alone.
    struct Named(&'static str, Stub);

    impl Resolve for Named {
        fn resolve<'a>(
            &'a self,
            host: &'a str,
            port: u16,
        ) -> Pin<Box<dyn Future<Output = std::io::Result<Vec<SocketAddr>>> + Send + 'a>> {
            assert_eq!(host, self.0, "the host resolved");
            self.1.resolve(host, port)
        }
    }

    /// A target `t` on `host`, in a store of its own.
    fn store_with(host: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        set_target(dir.path(), "t", host, 22);
        dir
    }

    fn set_target(state: &std::path::Path, name: &str, host: &str, port: i64) {
        let entry = salsa_control::inventory::TargetInput {
            group: None,
            client: false,
            client_of: None,
            cert_sha256: None,
            cert_ca: None,
            clipboard: None,
            clipboard_max_bytes: None,
            clipboard_formats: None,
            clipboard_max_image_bytes: None,
            files: None,
            files_via: None,
            class: None,
            audio: None,
            session_hosts: Vec::new(),
            rdp_login: Default::default(),
            name: name.into(),
            kind: salsa_control::inventory::TargetKind::Ssh,
            host: Some(host.into()),
            port: Some(port),
            url: None,
            headers: Vec::new(),
            user: "u".into(),
            host_key_sha256: Some("SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into()),
            host_ca: None,
            max_sessions: None,
            sudo_path: None,
            password_ref: None,
            osc52: None,
            osc8_schemes: None,
            roles: Vec::new(),
            tags: Vec::new(),
        }
        .check()
        .unwrap();
        Store::open(state)
            .unwrap()
            .add_target(&entry, true, 1)
            .unwrap();
    }

    /// A client target's dial asks the edge, on the channel the edge handed
    /// over on its egress socket, and gets the stream's socket, or the edge's reason; a target
    /// with an address is never asked about.
    #[tokio::test]
    async fn a_client_target_is_dialed_through_the_edge() {
        use salsa_ipc::egress::{EgressReply, EgressRequest};
        use std::io::{Read, Write};
        let dir = store_with("127.0.0.1");
        let mut input = salsa_control::inventory::TargetInput {
            group: None,
            client: true,
            client_of: None,
            cert_sha256: None,
            cert_ca: None,
            clipboard: None,
            clipboard_max_bytes: None,
            clipboard_formats: None,
            clipboard_max_image_bytes: None,
            files: None,
            files_via: None,
            class: None,
            audio: None,
            session_hosts: Vec::new(),
            rdp_login: Default::default(),
            name: "box".into(),
            kind: salsa_control::inventory::TargetKind::Vnc,
            host: None,
            port: None,
            url: None,
            headers: Vec::new(),
            user: String::new(),
            host_key_sha256: None,
            host_ca: None,
            max_sessions: None,
            sudo_path: None,
            password_ref: None,
            osc52: None,
            osc8_schemes: None,
            roles: Vec::new(),
            tags: Vec::new(),
        };
        let entry = input.clone().check().unwrap();
        Store::open(dir.path())
            .unwrap()
            .add_target(&entry, true, 1)
            .unwrap();
        let d = Arc::new(dialer_in(dir.path(), false, Vec::new()));
        // Before the edge has handed the channel over: refused, with the reason.
        let e = Binding::new("box")
            .dial(&d, Dest::Target, "s")
            .await
            .unwrap_err();
        assert_eq!(e.code, DialError::Unreachable);
        assert!(e.message.contains("aren't reachable"), "{}", e.message);

        // The edge hands it over on its egress socket.
        let (egress_edge, egress_theirs) = IpcSocket::pair().unwrap();
        let cimd = Arc::new(egress_with(Vec::new()));
        let served = tokio::spawn(egress::serve(cimd, d.clone(), egress_theirs));
        egress_edge.hello(Channel::Egress).await.unwrap();
        let (edge, clients_theirs) = IpcSocket::pair().unwrap();
        egress_edge
            .send_fds(&EgressRequest::Clients, &[clients_theirs.as_fd()])
            .await
            .unwrap();
        drop(clients_theirs);
        let (reply, _) = egress_edge
            .recv_fds::<EgressReply>()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reply, EgressReply::Clients);
        edge.hello(Channel::Clients).await.unwrap();
        while d.clients.lock().unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }

        // The edge answers the first ask with a stream, the second with its reason.
        let peer: SocketAddr = "192.0.2.7:4000".parse().unwrap();
        let fake = tokio::spawn(async move {
            let mut ours = Vec::new();
            for answer in 0..2 {
                let (request, fds) = edge.recv_fds::<ClientRequest>().await.unwrap().unwrap();
                assert_eq!(
                    request,
                    ClientRequest::Open {
                        target: "box".into(),
                        session: "s".into()
                    }
                );
                let reply = IpcSocket::from_owned(fds.into_iter().next().unwrap()).unwrap();
                if answer == 0 {
                    let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
                    reply
                        .send_fds(&ClientReply::Opened { peer }, &[b.as_fd()])
                        .await
                        .unwrap();
                    ours.push(a);
                } else {
                    let message = "the Salsa client of box isn't connected".to_owned();
                    reply.send(&ClientReply::Refused { message }).await.unwrap();
                }
            }
            (ours, edge)
        });
        let mut on_client = Binding::new("box");
        let (fd, got) = on_client.dial(&d, Dest::Target, "s").await.unwrap();
        assert_eq!(got, peer);
        let e = Binding::new("box")
            .dial(&d, Dest::Target, "s")
            .await
            .unwrap_err();
        assert_eq!(e.code, DialError::Unreachable);
        assert!(e.message.contains("isn't connected"), "{}", e.message);
        let (mut ours, edge) = fake.await.unwrap();
        let mut edge_end = ours.remove(0);
        let mut stream = std::os::unix::net::UnixStream::from(fd);
        stream.write_all(b"RFB").unwrap();
        let mut got = [0u8; 3];
        edge_end.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"RFB");

        // The same name given an address is dialed at it, and the edge isn't asked.
        input.client = false;
        input.host = Some("127.0.0.1".into());
        input.port = Some(1);
        let entry = input.clone().check().unwrap();
        Store::open(dir.path())
            .unwrap()
            .add_target(&entry, true, 2)
            .unwrap();
        let e = Binding::new("box")
            .dial(&d, Dest::Target, "s")
            .await
            .unwrap_err();
        assert_eq!(e.code, DialError::Denied, "{}", e.message);
        // A session that began on the client isn't carried to the address.
        let e = on_client.dial(&d, Dest::Target, "s").await.unwrap_err();
        assert_eq!(
            (e.code, e.message.as_str()),
            (
                DialError::Denied,
                "the target box changed since its session started"
            )
        );

        // Nor one that began on an address to a client: the edge isn't asked.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        input.port = Some(i64::from(listener.local_addr().unwrap().port()));
        let entry = input.clone().check().unwrap();
        Store::open(dir.path())
            .unwrap()
            .add_target(&entry, true, 3)
            .unwrap();
        let allowed = dialer_in(dir.path(), true, Vec::new());
        let mut on_address = Binding::new("box");
        assert!(on_address.dial(&allowed, Dest::Target, "s").await.is_ok());
        input.client = true;
        input.host = None;
        input.port = None;
        let entry = input.clone().check().unwrap();
        Store::open(dir.path())
            .unwrap()
            .add_target(&entry, true, 4)
            .unwrap();
        let e = on_address
            .dial(&allowed, Dest::Target, "s")
            .await
            .unwrap_err();
        assert_eq!(
            (e.code, e.message.as_str()),
            (
                DialError::Denied,
                "the target box changed since its session started"
            )
        );

        // An ssh target through box's client asks for a shell on box's link,
        // and a computer that is no client target is refused when it is written.
        let mut shell = salsa_control::inventory::TargetInput {
            kind: salsa_control::inventory::TargetKind::Ssh,
            name: "box-sh".into(),
            client: false,
            client_of: Some("box".into()),
            user: "u".into(),
            host_key_sha256: Some("SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into()),
            ..input
        };
        let entry = shell.clone().check().unwrap();
        Store::open(dir.path())
            .unwrap()
            .add_target(&entry, true, 5)
            .unwrap();
        let fake = tokio::spawn(async move {
            let (request, fds) = edge.recv_fds::<ClientRequest>().await.unwrap().unwrap();
            assert_eq!(
                request,
                ClientRequest::OpenShell {
                    computer: "box".into(),
                    target: "box-sh".into(),
                    session: "s2".into()
                }
            );
            let reply = IpcSocket::from_owned(fds.into_iter().next().unwrap()).unwrap();
            let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
            reply
                .send_fds(&ClientReply::Opened { peer }, &[b.as_fd()])
                .await
                .unwrap();
            (a, edge)
        });
        let (fd, got) = Binding::new("box-sh")
            .dial(&d, Dest::Target, "s2")
            .await
            .unwrap();
        assert_eq!(got, peer);
        let (mut edge_end, edge) = fake.await.unwrap();
        std::os::unix::net::UnixStream::from(fd)
            .write_all(b"SSH-2.0")
            .unwrap();
        let mut got = [0u8; 7];
        edge_end.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"SSH-2.0");
        // Its files: asked of box's own link. The ssh target through it, and a target with an
        // address, have no file server, and the edge isn't asked.
        let fake = tokio::spawn(async move {
            let (request, fds) = edge.recv_fds::<ClientRequest>().await.unwrap().unwrap();
            assert_eq!(
                request,
                ClientRequest::OpenFiles {
                    target: "box".into(),
                    session: "s3".into()
                }
            );
            let reply = IpcSocket::from_owned(fds.into_iter().next().unwrap()).unwrap();
            let message = "the computer's screen is locked".to_owned();
            reply.send(&ClientReply::Refused { message }).await.unwrap();
            edge
        });
        for other in ["box-sh", "t"] {
            let e = Binding::new(other).dial_files(&d, "s3").await.unwrap_err();
            assert_eq!(e.code, DialError::Denied, "{other}: {}", e.message);
        }
        let mut files = Binding::new("box");
        let e = files.dial_files(&d, "s3").await.unwrap_err();
        assert_eq!(
            (e.code, e.message.as_str()),
            (DialError::Unreachable, "the computer's screen is locked")
        );
        let edge = fake.await.unwrap();
        // A session that began on an address isn't carried to the client's files.
        let e = on_address.dial_files(&d, "s").await.unwrap_err();
        assert!(e.message.contains("changed since"), "{}", e.message);
        drop(edge);
        shell.client_of = Some("t".into());
        let e = Store::open(dir.path())
            .unwrap()
            .add_target(&shell.check().unwrap(), true, 6)
            .unwrap_err();
        assert!(
            e.to_string().contains("t isn't a Salsa client target"),
            "{e}"
        );

        drop(egress_edge);
        served.await.unwrap();
    }

    fn dialer_in(
        state: &std::path::Path,
        loopback: bool,
        answers: Vec<std::io::Result<Vec<SocketAddr>>>,
    ) -> Dialer {
        Dialer {
            store: Arc::new(Inventory::new(Location::File(
                state.join(salsa_control::store::DB_FILE),
            ))),
            policy: Policy::new(vec!["127.0.0.1:8443".parse().unwrap()], loopback),
            resolver: Box::new(Stub(Mutex::new(answers))),
            push_services: Vec::new(),
            push_egress: egress_with(Vec::new()),
            chat_services: Vec::new(),
            chat_egress: egress_with(Vec::new()),
            mail_server: None,
            clients: std::sync::Mutex::new(None),
        }
    }

    /// The egress's rules, with a resolver of its own.
    fn egress_with(answers: Vec<std::io::Result<Vec<SocketAddr>>>) -> egress::Egress {
        egress::Egress::new(
            vec!["127.0.0.1:8443".parse().unwrap()],
            Box::new(Stub(Mutex::new(answers))),
        )
    }

    fn dialer(
        host: &str,
        answers: Vec<std::io::Result<Vec<SocketAddr>>>,
    ) -> (Dialer, tempfile::TempDir) {
        let dir = store_with(host);
        (dialer_in(dir.path(), false, answers), dir)
    }

    fn addrs(list: &[&str]) -> Vec<SocketAddr> {
        list.iter().map(|a| a.parse().unwrap()).collect()
    }

    /// `Node` dials the address in the node's row of `nodes`, whatever the policy
    /// says of loopback; a node that is gone, or that the store doesn't have, is refused.
    #[tokio::test]
    async fn dialer_dials_a_node_at_its_row_s_address_and_no_gone_or_unknown_one() {
        use salsa_ipc::egress::{EgressError, EgressReply, EgressRequest};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = server.local_addr().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let ask = async |name: &str| {
            let d = dialer_in(dir.path(), false, vec![Ok(vec![at])]);
            let cimd = Arc::new(egress_with(Vec::new()));
            let (edge, theirs) = IpcSocket::pair().unwrap();
            let served = tokio::spawn(egress::serve(cimd, Arc::new(d), theirs));
            edge.hello(Channel::Egress).await.unwrap();
            edge.send(&EgressRequest::Node { name: name.into() })
                .await
                .unwrap();
            let got = match edge.recv_fds::<EgressReply>().await.unwrap().unwrap() {
                (EgressReply::Dialed { peer }, fds) => Ok((peer, fds.len())),
                (EgressReply::Refused { code, .. }, _) => Err(code),
                (EgressReply::Clients, _) => panic!("a dial answered Clients"),
            };
            drop(edge);
            served.await.unwrap();
            got
        };
        let mut store = salsa_control::store::Store::open(dir.path()).unwrap();
        let key = salsa_control::nodes::PublicKey {
            kid: "nk-0000000000000000".into(),
            public_key: vec![7; 32],
        };
        let now = salsa_control::store::now_ms() as i64;
        for (name, id) in [("n2", "id-2"), ("n3", "id-3")] {
            store
                .node_start(
                    &salsa_control::nodes::Starting {
                        name: name.into(),
                        id: id.into(),
                        machine: "m".into(),
                        address: at.to_string(),
                        version: "0".into(),
                        key: salsa_control::nodes::PublicKey {
                            kid: format!("nk-{id}"),
                            ..key.clone()
                        },
                    },
                    now,
                )
                .unwrap();
        }
        assert!(store.node_stopped("n3", "id-3").unwrap());
        assert_eq!(ask("n2").await, Ok((at, 1)));
        server.accept().unwrap();
        assert_eq!(ask("n3").await, Err(EgressError::Unreachable));
        assert_eq!(ask("n9").await, Err(EgressError::Unreachable));
    }

    /// `Mail` dials `[smtp]`'s host and port by the destination policy
    /// (loopback with `--dev` or `allow_loopback`, as a provider), and with no `[smtp]` nothing.
    #[tokio::test]
    async fn dialer_dials_the_mail_server_the_config_names_and_no_other() {
        use salsa_ipc::egress::{EgressError, EgressReply, EgressRequest};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = server.local_addr().unwrap();
        let ask = async |d: Dialer| {
            let cimd = Arc::new(egress_with(Vec::new()));
            let (edge, theirs) = IpcSocket::pair().unwrap();
            let served = tokio::spawn(egress::serve(cimd, Arc::new(d), theirs));
            edge.hello(Channel::Egress).await.unwrap();
            edge.send(&EgressRequest::Mail).await.unwrap();
            let got = match edge.recv_fds::<EgressReply>().await.unwrap().unwrap() {
                (EgressReply::Dialed { peer }, fds) => Ok((peer, fds.len())),
                (EgressReply::Refused { code, .. }, _) => Err(code),
                (EgressReply::Clients, _) => panic!("a dial answered Clients"),
            };
            drop(edge);
            served.await.unwrap();
            got
        };
        let dir = tempfile::tempdir().unwrap();
        let named = |loopback| {
            let mut d = dialer_in(dir.path(), loopback, vec![Ok(addrs(&[&at.to_string()]))]);
            d.mail_server = Some(("smtp.test".into(), at.port()));
            d
        };
        assert_eq!(ask(named(true)).await, Ok((at, 1)));
        server.accept().unwrap();
        assert_eq!(ask(named(false)).await, Err(EgressError::Denied));
        assert_eq!(
            ask(dialer_in(dir.path(), true, Vec::new())).await,
            Err(EgressError::Denied)
        );

        // With no [smtp], the app's mail server, read
        // from the inventory at the dial; [smtp] wins when both are there.
        let mut store = salsa_control::store::Store::open(dir.path()).unwrap();
        let settings = salsa_control::mail::Settings {
            host: "app-smtp.test".into(),
            port: at.port(),
            security: "none".into(),
            user: None,
            from: "salsa@example.com".into(),
        };
        store
            .put_mail_server(
                &settings,
                false,
                &salsa_ipc::keys::Precondition::Absent,
                "u-a",
                1,
            )
            .unwrap()
            .unwrap();
        let resolves = |host: &'static str| -> Box<dyn Resolve> {
            Box::new(Named(
                host,
                Stub(Mutex::new(vec![Ok(addrs(&[&at.to_string()]))])),
            ))
        };
        let mut from_app = dialer_in(dir.path(), true, Vec::new());
        from_app.resolver = resolves("app-smtp.test");
        assert_eq!(ask(from_app).await, Ok((at, 1)));
        server.accept().unwrap();
        assert_eq!(
            ask(dialer_in(
                dir.path(),
                false,
                vec![Ok(addrs(&[&at.to_string()]))]
            ))
            .await,
            Err(EgressError::Denied),
            "the destination policy holds for the app's mail server too"
        );
        let mut config_wins = named(true);
        config_wins.resolver = resolves("smtp.test");
        assert_eq!(ask(config_wins).await, Ok((at, 1)));
        server.accept().unwrap();
    }

    /// The egress dials a push subscription's endpoint (and a chat host) by who named it. A push
    /// service the config lists is the operator's, dialed by the destination policy (loopback
    /// with `--dev`); any other is a person's, dialed by the egress's rules (never loopback, on a
    /// listed host's other port either), and counted against a rate limit of the pushes' own:
    /// a person's subscriptions don't spend a host's CIMD fetches, nor those the pushes'.
    #[tokio::test]
    async fn dialer_dials_a_push_endpoint_by_who_named_it() {
        use salsa_ipc::egress::{EgressError, EgressReply, EgressRequest};
        let listed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let unlisted = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        unlisted.set_nonblocking(true).unwrap();
        let listed_port = listed.local_addr().unwrap().port();
        let unlisted_port = unlisted.local_addr().unwrap().port();
        let dir = tempfile::tempdir().unwrap();
        let private = |n: usize| (0..n).map(|_| Ok(addrs(&["10.0.0.1:443"]))).collect();
        let mut d = dialer_in(
            dir.path(),
            true,
            vec![
                Ok(addrs(&[&format!("127.0.0.1:{listed_port}")])),
                Ok(addrs(&[&format!("127.0.0.1:{listed_port}")])),
            ],
        );
        d.push_services = vec![("127.0.0.1".into(), listed_port)];
        d.push_egress = egress_with(private(egress::EGRESS_HOST_LIMIT));
        d.chat_services = vec![("127.0.0.1".into(), listed_port)];
        d.chat_egress = egress_with(private(egress::EGRESS_HOST_LIMIT));
        let cimd = Arc::new(egress_with(private(egress::EGRESS_HOST_LIMIT)));
        let (edge, theirs) = IpcSocket::pair().unwrap();
        let served = tokio::spawn(egress::serve(cimd, Arc::new(d), theirs));
        edge.hello(Channel::Egress).await.unwrap();
        let ask = async |request: EgressRequest| {
            edge.send(&request).await.unwrap();
            match edge.recv_fds::<EgressReply>().await.unwrap().unwrap() {
                (EgressReply::Dialed { peer }, fds) => Ok((peer, fds.len())),
                (EgressReply::Refused { code, .. }, _) => Err(code),
                (EgressReply::Clients, _) => panic!("a dial answered Clients"),
            }
        };
        let push = |host: &str, port| EgressRequest::Push {
            host: host.into(),
            port,
        };

        // The listed service, on loopback: connected, and its socket sent.
        let dialed = ask(push("127.0.0.1", listed_port)).await;
        assert_eq!(dialed, Ok((listed.local_addr().unwrap(), 1)));
        listed.accept().unwrap();
        // The same host's other port isn't listed: the egress's rules, and no connection.
        assert_eq!(
            ask(push("127.0.0.1", unlisted_port)).await,
            Err(EgressError::SpecialUse)
        );
        assert_eq!(
            unlisted.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );

        // A host's CIMD fetches, all spent (each refused for its private address)…
        let fetch = || EgressRequest::Dial {
            host: "rate.test".into(),
            port: 443,
        };
        for _ in 0..egress::EGRESS_HOST_LIMIT {
            assert_eq!(ask(fetch()).await, Err(EgressError::SpecialUse));
        }
        assert_eq!(ask(fetch()).await, Err(EgressError::RateLimited));
        // …leave its pushes their own, which have their limit too.
        for _ in 0..egress::EGRESS_HOST_LIMIT {
            assert_eq!(
                ask(push("rate.test", 443)).await,
                Err(EgressError::SpecialUse)
            );
        }
        assert_eq!(
            ask(push("rate.test", 443)).await,
            Err(EgressError::RateLimited)
        );

        // The Teams stand-in the config names is dialed as the listed push
        // service is; any other chat host by the egress's rules, with a limit of the chats' own.
        let chat = |host: &str, port| EgressRequest::Chat {
            host: host.into(),
            port,
        };
        assert_eq!(
            ask(chat("127.0.0.1", listed_port)).await,
            Ok((listed.local_addr().unwrap(), 1))
        );
        listed.accept().unwrap();
        assert_eq!(
            ask(chat("127.0.0.1", unlisted_port)).await,
            Err(EgressError::SpecialUse)
        );
        for _ in 0..egress::EGRESS_HOST_LIMIT {
            assert_eq!(
                ask(chat("rate.test", 443)).await,
                Err(EgressError::SpecialUse)
            );
        }
        assert_eq!(
            ask(chat("rate.test", 443)).await,
            Err(EgressError::RateLimited)
        );
        drop(edge);
        served.await.unwrap();
    }

    /// A fetch's binding dials the address it names, under the destination
    /// policy, with no inventory row; and it has no KDC.
    #[tokio::test]
    async fn dialer_checks_a_fetch_address() {
        let dir = tempfile::tempdir().unwrap();
        let d = dialer_in(
            dir.path(),
            false,
            vec![
                Ok(addrs(&["10.0.0.7:3389"])),
                Ok(addrs(&["169.254.169.254:22"])),
            ],
        );
        let mut b = Binding::address("rdp.example", 3389);
        assert_eq!(b.addresses(&d).await.unwrap(), addrs(&["10.0.0.7:3389"]));
        let kdc = b.kdc_addresses(&d).await.unwrap_err();
        assert_eq!(kdc.code, DialError::Denied);
        assert_eq!(kdc.message, "a fetch from rdp.example:3389 has no KDC");
        let mut denied = Binding::address("meta.example", 22);
        let failure = denied.addresses(&d).await.unwrap_err();
        assert_eq!(failure.code, DialError::Denied);
        assert_eq!(
            failure.message,
            "meta.example:22: the destination policy denies 169.254.169.254 (metadata)"
        );
        // Loopback, as for a target, only where the policy allows it.
        let mut local = Binding::address("127.0.0.1", 2222);
        let failure = local.addresses(&d).await.unwrap_err();
        assert_eq!(failure.code, DialError::Denied);
        let dev = dialer_in(dir.path(), true, vec![]);
        let mut local = Binding::address("127.0.0.1", 2222);
        assert_eq!(
            local.addresses(&dev).await.unwrap(),
            addrs(&["127.0.0.1:2222"])
        );
    }

    #[tokio::test]
    async fn dialer_pins_resolved_addresses() {
        // The second dial uses the first dial's checked addresses, though the name now resolves
        // elsewhere.
        let (d, _dir) = dialer(
            "db.example",
            vec![
                Ok(addrs(&["10.0.0.1:22", "[::ffff:10.0.0.2]:22"])),
                Ok(addrs(&["169.254.169.254:22"])),
            ],
        );
        let mut b = Binding::new("t");
        let first = b.addresses(&d).await.unwrap();
        assert_eq!(first, addrs(&["10.0.0.1:22", "10.0.0.2:22"]));
        assert_eq!(b.addresses(&d).await.unwrap(), first);
        assert_eq!(b.addresses(&d).await.unwrap(), first, "and again");
        // A new binding resolves afresh, and its answer is checked.
        let mut other = Binding::new("t");
        let denied = other.addresses(&d).await.unwrap_err();
        assert_eq!(denied.code, DialError::Denied);
        assert_eq!(
            denied.message,
            "db.example:22: the destination policy denies 169.254.169.254 (metadata)"
        );

        // A failed resolution pins nothing: the next dial resolves again.
        let (d, _dir) = dialer(
            "db.example",
            vec![
                Err(std::io::Error::other("no such host")),
                Ok(Vec::new()),
                Ok(addrs(&["10.0.0.3:22"])),
                Ok(addrs(&["10.0.0.4:22"])),
            ],
        );
        let mut b = Binding::new("t");
        let e = b.addresses(&d).await.unwrap_err();
        assert_eq!(e.code, DialError::Unresolvable);
        assert_eq!(
            e.message,
            "db.example:22: can't resolve db.example: no such host"
        );
        assert_eq!(
            b.addresses(&d).await.unwrap_err().code,
            DialError::Unresolvable
        );
        assert_eq!(b.addresses(&d).await.unwrap(), addrs(&["10.0.0.3:22"]));
        assert_eq!(b.addresses(&d).await.unwrap(), addrs(&["10.0.0.3:22"]));

        // A denied resolution pins nothing either.
        let (d, _dir) = dialer(
            "db.example",
            vec![
                Ok(addrs(&["10.0.0.5:22", "[fe80::1]:22"])),
                Ok(addrs(&["10.0.0.6:22"])),
            ],
        );
        let mut b = Binding::new("t");
        let e = b.addresses(&d).await.unwrap_err();
        assert_eq!(
            e.denied,
            Some(("fe80::1".parse().unwrap(), policy::Rule::LinkLocal))
        );
        assert_eq!(b.addresses(&d).await.unwrap(), addrs(&["10.0.0.6:22"]));

        // Behind an unspecified listener, an interface address on its port is Salsa's; a failed
        // read of the host's addresses denies, with no rule, and pins nothing.
        let (mut d, _dir) = dialer("10.200.0.1", Vec::new());
        d.policy = Policy::with_interfaces(
            vec!["0.0.0.0:22".parse().unwrap()],
            false,
            std::sync::Arc::new(|| Ok(vec!["10.200.0.1".parse().unwrap()])),
        );
        let e = Binding::new("t").addresses(&d).await.unwrap_err();
        assert_eq!(
            e.denied,
            Some(("10.200.0.1".parse().unwrap(), policy::Rule::Salsa))
        );
        d.policy = Policy::with_interfaces(
            vec!["0.0.0.0:22".parse().unwrap()],
            false,
            std::sync::Arc::new(|| Err("EPERM".into())),
        );
        let mut b = Binding::new("t");
        let e = b.addresses(&d).await.unwrap_err();
        assert_eq!(
            (e.code, e.message.as_str(), e.denied),
            (
                DialError::Denied,
                "the dialer can't read the host's addresses: EPERM",
                None
            )
        );
        assert!(b.pinned.is_none());

        // A literal address is itself: the resolver isn't asked.
        let (d, _dir) = dialer("10.9.9.9", Vec::new());
        assert_eq!(
            Binding::new("t").addresses(&d).await.unwrap(),
            addrs(&["10.9.9.9:22"])
        );
        // A target the config lacks is denied.
        let e = Binding::new("nope").addresses(&d).await.unwrap_err();
        assert_eq!(
            (e.code, e.message.as_str()),
            (DialError::Denied, "the dialer has no target named nope")
        );
    }

    /// A sandbox target at `host`, owned by `dev`, ending at `expires_at`.
    fn set_sandbox(state: &std::path::Path, name: &str, host: &str, expires_at: i64) {
        let mut target =
            salsa_control::inventory::Target::vnc(name.into(), host.into(), 443, None, Vec::new());
        target.sandbox = Some(salsa_control::inventory::Sandbox {
            owner: "dev".into(),
            expires_at,
        });
        Store::open(state)
            .unwrap()
            .register_sandbox_target(&target, 1)
            .unwrap();
    }

    /// Sandbox rows, and only they, pass the allow-list after the six rules,
    /// at a binding's first resolution; an expired one is denied before anything resolves; the
    /// pin holds, and a new binding resolves and checks again.
    #[tokio::test]
    async fn the_dialer_confines_sandbox_targets_alone() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        let later = salsa_control::store::now() + 3600;
        set_sandbox(state, "sbx-p", "p.sbx.test", later);
        set_sandbox(state, "sbx-a", "a.sbx.test", later);
        set_sandbox(state, "sbx-u", "other.test", later);
        set_sandbox(state, "sbx-l", "11.0.1.5", later);
        set_sandbox(
            state,
            "sbx-old",
            "a.sbx.test",
            salsa_control::store::now() - 1,
        );
        // A CLI target at the private address a sandbox may not reach.
        set_target(state, "cli", "p.sbx.test", 443);
        let sandboxes = allow::Sandboxes::parse(Some(
            toml::from_str("domains = [\"*.sbx.test\"]\ncidrs = [\"11.0.1.0/24\"]\n").unwrap(),
        ))
        .unwrap();
        let d = Dialer {
            store: Arc::new(Inventory::new(Location::File(
                state.join(salsa_control::store::DB_FILE),
            ))),
            policy: Policy::new(vec!["127.0.0.1:8443".parse().unwrap()], false)
                .with_sandboxes(sandboxes),
            push_services: Vec::new(),
            push_egress: egress_with(Vec::new()),
            chat_services: Vec::new(),
            chat_egress: egress_with(Vec::new()),
            mail_server: None,
            clients: std::sync::Mutex::new(None),
            resolver: Box::new(Stub(Mutex::new(vec![
                // sbx-p: a listed domain's private address.
                Ok(addrs(&["10.0.0.7:443"])),
                // cli: the same address, under today's rules alone.
                Ok(addrs(&["10.0.0.7:443"])),
                // sbx-a: a listed domain's public address, then a new binding's answer.
                Ok(addrs(&["11.0.0.5:443", "[::ffff:11.0.0.8]:443"])),
                Ok(addrs(&["11.0.0.5:443", "10.0.0.9:443"])),
                // sbx-u: an unlisted name's public address.
                Ok(addrs(&["11.0.0.6:443"])),
                // sbx-a's third binding: a metadata address, which the six deny first.
                Ok(addrs(&["169.254.169.254:443"])),
            ]))),
        };
        let denied = |f: Failure| (f.code, f.message, f.denied);
        // A sandbox row's binding names the owner the edge read.
        let sbx = |name: &str| Binding::new(name).with_owner("dev");
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();

        let e = sbx("sbx-p").addresses(&d).await.unwrap_err();
        assert_eq!(
            denied(e),
            (
                DialError::Denied,
                "p.sbx.test:443: the destination policy denies 10.0.0.7 (private)".into(),
                Some((ip("10.0.0.7"), policy::Rule::Private))
            )
        );
        assert_eq!(
            Binding::new("cli").addresses(&d).await.unwrap(),
            addrs(&["10.0.0.7:443"]),
            "a CLI target at the same address keeps today's rules"
        );
        let mut a = sbx("sbx-a");
        let first = a.addresses(&d).await.unwrap();
        assert_eq!(first, addrs(&["11.0.0.5:443", "11.0.0.8:443"]));
        assert_eq!(a.addresses(&d).await.unwrap(), first, "pinned");
        // A new binding (a resume's) resolves again, and one private address denies them all.
        let e = sbx("sbx-a").addresses(&d).await.unwrap_err();
        assert_eq!(e.denied, Some((ip("10.0.0.9"), policy::Rule::Private)));
        let e = sbx("sbx-u").addresses(&d).await.unwrap_err();
        assert_eq!(
            denied(e),
            (
                DialError::Denied,
                "other.test:443: the destination policy denies 11.0.0.6 (unlisted)".into(),
                Some((ip("11.0.0.6"), policy::Rule::Unlisted))
            )
        );
        // A listed CIDR's literal resolves nothing.
        assert_eq!(
            sbx("sbx-l").addresses(&d).await.unwrap(),
            addrs(&["11.0.1.5:443"])
        );
        let e = sbx("sbx-a").addresses(&d).await.unwrap_err();
        assert_eq!(
            e.denied,
            Some((ip("169.254.169.254"), policy::Rule::Metadata))
        );
        // An expired sandbox target is denied before anything resolves (the stub has no answer
        // left, and would panic).
        let e = sbx("sbx-old").addresses(&d).await.unwrap_err();
        assert_eq!(
            denied(e),
            (
                DialError::Denied,
                "the sandbox target sbx-old has expired".into(),
                None
            )
        );
        // ...and so is a pinned binding once its target expires.
        let store = Store::open(state).unwrap();
        store_set_expiry(&store, "sbx-a", 1);
        let e = a.addresses(&d).await.unwrap_err();
        assert_eq!(e.message, "the sandbox target sbx-a has expired");

        // A binding for another owner than the row's (another principal registered the name
        // after the edge read it) is denied before anything resolves, and so is a pinned
        // binding once the name changes hands.
        let e = Binding::new("sbx-l")
            .with_owner("sp-other")
            .addresses(&d)
            .await
            .unwrap_err();
        assert_eq!(
            denied(e),
            (
                DialError::Denied,
                "the target sbx-l isn't the one this session opened: it was registered again"
                    .into(),
                None
            )
        );
        let mut l = sbx("sbx-l");
        assert_eq!(l.addresses(&d).await.unwrap(), addrs(&["11.0.1.5:443"]));
        store
            .execute_batch("UPDATE targets SET owner = 'sp-other' WHERE name = 'sbx-l'")
            .unwrap();
        let e = l.addresses(&d).await.unwrap_err();
        assert_eq!(e.code, DialError::Denied);
        // A CLI row's binding names no owner: one that names one isn't its session's.
        assert!(sbx("cli").addresses(&d).await.is_err());
    }

    fn store_set_expiry(store: &Store, name: &str, at: i64) {
        store
            .execute_batch(&format!(
                "UPDATE targets SET expires_at = {at} WHERE name = '{name}'"
            ))
            .unwrap();
    }

    #[tokio::test]
    async fn dialer_reads_the_inventory() {
        // No file: denied, and the dialer creates nothing.
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let d = dialer_in(&state, false, Vec::new());
        let e = Binding::new("t")
            .dial(&d, Dest::Target, "s")
            .await
            .unwrap_err();
        assert_eq!(
            (e.code, e.message.as_str()),
            (DialError::Denied, "the dialer has no target named t")
        );
        assert!(!state.exists(), "a read-only open never creates the file");
        std::fs::create_dir(&state).unwrap();
        assert!(Binding::new("t").dial(&d, Dest::Target, "s").await.is_err());
        assert!(!state.join("salsa.db").exists());

        // No row: denied. A row added later is read at the next Dial, with no restart.
        Store::open(&state).unwrap();
        let e = Binding::new("t")
            .dial(&d, Dest::Target, "s")
            .await
            .unwrap_err();
        assert_eq!(e.message, "the dialer has no target named t");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = i64::from(listener.local_addr().unwrap().port());
        set_target(&state, "t", "127.0.0.1", port);
        // The loopback rule denies it, unless allow_loopback (or --dev) turns the rule off.
        let e = Binding::new("t")
            .dial(&d, Dest::Target, "s")
            .await
            .unwrap_err();
        assert_eq!(
            e.denied,
            Some(("127.0.0.1".parse().unwrap(), policy::Rule::Loopback))
        );
        let allowed = dialer_in(&state, true, Vec::new());
        let mut b = Binding::new("t");
        let (_tcp, peer) = b.dial(&allowed, Dest::Target, "s").await.unwrap();
        assert_eq!(i64::from(peer.port()), port);

        // A host or port change after the pin is denied; the same row dials again.
        assert!(b.dial(&allowed, Dest::Target, "s").await.is_ok());
        set_target(&state, "t", "127.0.0.2", port);
        let e = b.dial(&allowed, Dest::Target, "s").await.unwrap_err();
        assert_eq!(
            (e.code, e.message.as_str()),
            (
                DialError::Denied,
                "the target t changed since its session started"
            )
        );
        set_target(&state, "t", "127.0.0.1", port + 1);
        assert_eq!(
            b.dial(&allowed, Dest::Target, "s")
                .await
                .unwrap_err()
                .message,
            "the target t changed since its session started"
        );
        // Back to the pinned host and port, it dials again.
        set_target(&state, "t", "127.0.0.1", port);
        assert!(b.dial(&allowed, Dest::Target, "s").await.is_ok());
        // A removed target is denied for every binding.
        assert!(Store::open(&state).unwrap().remove_target("t").unwrap());
        assert_eq!(
            b.dial(&allowed, Dest::Target, "s")
                .await
                .unwrap_err()
                .message,
            "the dialer has no target named t"
        );
    }

    /// An rdp target `name` on `host`, logging in with Kerberos through `kdc` (or NTLM without
    /// one).
    fn set_rdp_target(state: &std::path::Path, name: &str, host: &str, kdc: Option<&str>) {
        set_broker(state, name, host, kdc, &[]);
    }

    /// [`set_rdp_target`] with session hosts behind it, each
    /// `HOST[:PORT]=SHA256`.
    fn set_broker(
        state: &std::path::Path,
        name: &str,
        host: &str,
        kdc: Option<&str>,
        session_hosts: &[String],
    ) {
        let https = kdc.is_some_and(|k| k.starts_with("https:"));
        let entry = salsa_control::inventory::TargetInput {
            group: None,
            client: false,
            client_of: None,
            cert_sha256: Some("ab".repeat(32)),
            cert_ca: None,
            clipboard: None,
            clipboard_max_bytes: None,
            clipboard_formats: None,
            clipboard_max_image_bytes: None,
            files: None,
            files_via: None,
            class: None,
            audio: None,
            session_hosts: session_hosts.to_vec(),
            rdp_login: salsa_control::inventory::RdpLoginInput {
                auth: Some(if kdc.is_some() { "kerberos" } else { "ntlm" }.into()),
                realm: kdc.map(|_| "CORP.EXAMPLE".into()),
                kdc: kdc.map(str::to_owned),
                kdc_cert_sha256: https.then(|| "cd".repeat(32)),
                spn_host: kdc.is_some().then(|| "rdp.corp.example".into()),
                credentials: None,
                logon: None,
            },
            name: name.into(),
            kind: salsa_control::inventory::TargetKind::Rdp,
            host: Some(host.into()),
            port: Some(3389),
            url: None,
            headers: Vec::new(),
            user: "alice".into(),
            host_key_sha256: None,
            host_ca: None,
            max_sessions: None,
            sudo_path: None,
            password_ref: Some("pw".into()),
            osc52: None,
            osc8_schemes: None,
            roles: Vec::new(),
            tags: Vec::new(),
        }
        .check()
        .unwrap();
        Store::open(state)
            .unwrap()
            .add_target(&entry, true, 1)
            .unwrap();
    }

    /// A `Kdc` dial reads the target's KDC from the inventory, resolves
    /// it, checks every address against the destination policy, and pins it apart from the
    /// target's address; a KDC changed after the pin is denied.
    #[tokio::test]
    async fn dialer_dials_a_targets_kdc_within_policy_and_pins_it() {
        // The KDC resolves through the resolver, and its checked addresses are pinned beside the
        // target's: the target's own resolution is a different answer.
        let dir = tempfile::tempdir().unwrap();
        set_rdp_target(
            dir.path(),
            "r",
            "rdp.corp.example",
            Some("tcp://kdc.corp.example"),
        );
        let d = dialer_in(
            dir.path(),
            false,
            vec![
                Ok(addrs(&["10.0.0.2:88"])),
                Ok(addrs(&["10.0.0.9:3389"])),
                Ok(addrs(&["169.254.169.254:88"])),
            ],
        );
        let mut b = Binding::new("r");
        assert_eq!(b.kdc_addresses(&d).await.unwrap(), addrs(&["10.0.0.2:88"]));
        assert_eq!(b.addresses(&d).await.unwrap(), addrs(&["10.0.0.9:3389"]));
        // Both pins hold: the third answer (metadata) is never asked for.
        assert_eq!(b.kdc_addresses(&d).await.unwrap(), addrs(&["10.0.0.2:88"]));
        assert_eq!(b.addresses(&d).await.unwrap(), addrs(&["10.0.0.9:3389"]));
        // A new binding resolves the KDC afresh, and the policy denies a metadata address,
        // naming the KDC and the rule.
        let e = Binding::new("r").kdc_addresses(&d).await.unwrap_err();
        assert_eq!(e.code, DialError::Denied);
        assert_eq!(
            e.message,
            "the KDC kdc.corp.example:88: the destination policy denies 169.254.169.254 (metadata)"
        );
        assert_eq!(
            e.denied,
            Some(("169.254.169.254".parse().unwrap(), policy::Rule::Metadata))
        );

        // A KDC proxy's port is 443 by default; a link-local answer is denied, and pins nothing.
        let dir = tempfile::tempdir().unwrap();
        set_rdp_target(
            dir.path(),
            "r",
            "rdp.corp.example",
            Some("https://kdc.corp.example/KdcProxy"),
        );
        let d = dialer_in(
            dir.path(),
            false,
            vec![
                Ok(addrs(&["[fe80::1]:443"])),
                Err(std::io::Error::other("no such host")),
                Ok(addrs(&["10.0.0.3:443"])),
            ],
        );
        let mut b = Binding::new("r");
        let e = b.kdc_addresses(&d).await.unwrap_err();
        assert_eq!(
            e.denied,
            Some(("fe80::1".parse().unwrap(), policy::Rule::LinkLocal))
        );
        assert!(b.kdc_pinned.is_none());
        let e = b.kdc_addresses(&d).await.unwrap_err();
        assert_eq!(
            (e.code, e.message.as_str()),
            (
                DialError::Unresolvable,
                "the KDC kdc.corp.example:443: can't resolve kdc.corp.example: no such host"
            )
        );
        assert_eq!(b.kdc_addresses(&d).await.unwrap(), addrs(&["10.0.0.3:443"]));
        assert!(b.pinned.is_none(), "the target's own pin is untouched");

        // Over a real socket: a KDC on loopback is denied without loopback, dialed with it; a
        // changed KDC is denied for the binding that pinned it; Salsa's own listener never.
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let kdc = format!("tcp://127.0.0.1:{port}");
        set_rdp_target(state, "r", "rdp.corp.example", Some(&kdc));
        let e = Binding::new("r")
            .dial(&dialer_in(state, false, Vec::new()), Dest::Kdc, "s")
            .await
            .unwrap_err();
        assert_eq!(
            e.denied,
            Some(("127.0.0.1".parse().unwrap(), policy::Rule::Loopback))
        );
        let allowed = dialer_in(state, true, Vec::new());
        let mut b = Binding::new("r");
        let (_tcp, peer) = b.dial(&allowed, Dest::Kdc, "s").await.unwrap();
        assert_eq!(peer, format!("127.0.0.1:{port}").parse().unwrap());
        assert!(b.dial(&allowed, Dest::Kdc, "s").await.is_ok());
        set_rdp_target(
            state,
            "r",
            "rdp.corp.example",
            Some(&format!("tcp://127.0.0.1:{}", port + 1)),
        );
        let e = b.dial(&allowed, Dest::Kdc, "s").await.unwrap_err();
        assert_eq!(
            (e.code, e.message.as_str()),
            (
                DialError::Denied,
                "the target r's KDC changed since its session started"
            )
        );
        // The listener's own address is Salsa's, with loopback allowed too.
        set_rdp_target(state, "s", "rdp.corp.example", Some("tcp://127.0.0.1:8443"));
        let e = Binding::new("s")
            .dial(&allowed, Dest::Kdc, "s")
            .await
            .unwrap_err();
        assert_eq!(
            e.denied,
            Some(("127.0.0.1".parse().unwrap(), policy::Rule::Salsa))
        );
        assert_eq!(
            e.message,
            "the KDC 127.0.0.1:8443: the destination policy denies 127.0.0.1 (salsa)"
        );
        // A closed port is unreachable, naming the KDC.
        drop(listener);
        set_rdp_target(state, "u", "rdp.corp.example", Some(&kdc));
        let e = Binding::new("u")
            .dial(&allowed, Dest::Kdc, "s")
            .await
            .unwrap_err();
        assert_eq!(e.code, DialError::Unreachable);
        assert!(
            e.message
                .starts_with(&format!("the KDC 127.0.0.1:{port}: ")),
            "{}",
            e.message
        );
    }

    /// A target with no KDC (an ntlm or ssh one) is denied a `Kdc` dial
    /// before any resolution, naming the target; a missing target as `Dial` is.
    #[tokio::test]
    async fn dialer_refuses_a_kdc_dial_for_a_target_that_names_none() {
        let dir = tempfile::tempdir().unwrap();
        set_rdp_target(dir.path(), "n", "rdp.corp.example", None);
        set_target(dir.path(), "s", "10.0.0.1", 22);
        // The resolver has no answers: asking it would panic.
        let d = dialer_in(dir.path(), true, Vec::new());
        for name in ["n", "s"] {
            let mut b = Binding::new(name);
            let e = b.dial(&d, Dest::Kdc, "s").await.unwrap_err();
            assert_eq!(
                (e.code, e.message.as_str(), e.denied),
                (
                    DialError::Denied,
                    format!("the target {name} names no KDC").as_str(),
                    None
                )
            );
            assert!(b.kdc_pinned.is_none() && b.pinned.is_none());
        }
        let e = Binding::new("nope")
            .dial(&d, Dest::Kdc, "s")
            .await
            .unwrap_err();
        assert_eq!(
            (e.code, e.message.as_str()),
            (DialError::Denied, "the dialer has no target named nope")
        );
    }

    /// A `SessionHost` dial reaches a session host the target's row lists,
    /// by the name asked without case, at its listed port and under the destination policy, and
    /// pins it beside the target's address; a name it doesn't list, a fetch's binding and a
    /// second host are denied before any resolution.
    #[tokio::test]
    async fn dialer_dials_only_a_session_host_its_target_lists() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let pin = "ef".repeat(32);
        set_broker(
            state,
            "farm",
            "broker.corp.example",
            None,
            &[
                format!("rdsh1.corp.example:{port}={pin}"),
                format!("metadata.corp.example={pin}"),
            ],
        );
        set_rdp_target(state, "plain", "rdp.corp.example", None);
        let d = dialer_in(
            state,
            true,
            vec![
                Ok(addrs(&[&format!("127.0.0.1:{port}")])),
                Ok(addrs(&["169.254.169.254:3389"])),
            ],
        );
        let ask = |name: &str| {
            let mut b = Binding::new("farm");
            b.session_host = Some(name.into());
            b
        };
        let mut b = ask("RDSH1.corp.example.");
        let (_tcp, peer) = b.dial(&d, Dest::SessionHost, "s").await.unwrap();
        assert_eq!(peer, format!("127.0.0.1:{port}").parse().unwrap());
        assert!(b.pinned.is_none(), "the target's own pin is untouched");
        // The pin holds: no second resolution.
        assert!(b.dial(&d, Dest::SessionHost, "s").await.is_ok());
        // Another host for the same binding isn't the one it pinned.
        b.session_host = Some("metadata.corp.example".into());
        let e = b.dial(&d, Dest::SessionHost, "s").await.unwrap_err();
        assert_eq!(
            (e.code, e.message.as_str()),
            (
                DialError::Denied,
                "the target farm's session host changed since its session started"
            )
        );
        // A listed host's addresses are checked by the destination policy as the target's are.
        let e = ask("metadata.corp.example")
            .dial(&d, Dest::SessionHost, "s")
            .await
            .unwrap_err();
        assert_eq!(
            e.denied,
            Some(("169.254.169.254".parse().unwrap(), policy::Rule::Metadata))
        );
        assert!(
            e.message
                .starts_with("the session host metadata.corp.example:")
        );
        // Denied before any resolution (the resolver has no answers left).
        for (binding, message) in [
            (
                ask("rdsh9.corp.example"),
                "the target farm lists no session host rdsh9.corp.example: a broker's redirect is \
                 followed only to its session hosts",
            ),
            (
                {
                    let mut b = Binding::new("plain");
                    b.session_host = Some("rdsh1.corp.example".into());
                    b
                },
                "the target plain lists no session host rdsh1.corp.example: a broker's redirect \
                 is followed only to its session hosts",
            ),
            (
                {
                    let mut b = Binding::new("nope");
                    b.session_host = Some("rdsh1.corp.example".into());
                    b
                },
                "the dialer has no target named nope",
            ),
            (
                Binding::address("broker.corp.example", 3389),
                "a fetch from broker.corp.example:3389 has no session host",
            ),
        ] {
            let mut binding = binding;
            let e = binding.dial(&d, Dest::SessionHost, "s").await.unwrap_err();
            assert_eq!((e.code, e.message.as_str()), (DialError::Denied, message));
        }
    }
}
